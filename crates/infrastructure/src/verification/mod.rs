//! Storage for KYC. Users can read their own progress; only this code changes it.

mod cipher;

use application::{
    Unavailable,
    verification::{Verification, Verifications},
};
pub use cipher::{IdCipher, InvalidIdKey};
use domain::{
    identity::UserId,
    verification::{IdNumber, IdType, KycStatus, SelfieProblem},
};

use crate::postgres::{AppPool, SystemPool};

#[derive(Debug, Clone)]
pub struct PostgresVerifications {
    app: AppPool,
    system: SystemPool,
    cipher: IdCipher,
}

impl PostgresVerifications {
    #[must_use]
    pub fn new(app: AppPool, system: SystemPool, cipher: IdCipher) -> Self {
        Self {
            app,
            system,
            cipher,
        }
    }
}

type Row = (String, String, String, i32, Option<String>);

impl Verifications for PostgresVerifications {
    async fn find(&self, user: UserId) -> Result<Verification, Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;

        let row: Option<Row> = sqlx::query_as(
            "SELECT status, id_type, id_last4, selfie_tries, reason
             FROM identity_verifications WHERE user_id = $1",
        )
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let Some((status, id_type, last4, tries, reason)) = row else {
            return Ok(Verification::not_started());
        };

        Ok(Verification {
            status: KycStatus::parse(&status).map_err(Unavailable::new)?,
            id_type: Some(IdType::parse(&id_type).map_err(Unavailable::new)?),
            id_last4: Some(last4),
            selfie_tries: u32::try_from(tries).unwrap_or_default(),
            problem: reason.as_deref().and_then(SelfieProblem::parse),
        })
    }

    async fn country(&self, user: UserId) -> Result<Option<String>, Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        
        let country: Option<Option<String>> =
            sqlx::query_scalar("SELECT country FROM users WHERE id = $1")
                .bind(user.0)
                .fetch_optional(&mut *tx)
                .await
                .map_err(Unavailable::new)?;
        Ok(country.flatten())
    }

    async fn save_number(
        &self,
        user: UserId,
        id_type: IdType,
        number: &IdNumber,
        provider_name: &str,
    ) -> Result<(), Unavailable> {
        // A new number doesn't reset the selfie tries, or changing it would undo the limit.
        sqlx::query(
            "INSERT INTO identity_verifications
                (user_id, status, id_type, id_number, id_last4, provider_name)
             VALUES ($1, 'in_progress', $2, $3, $4, $5)
             ON CONFLICT (user_id) DO UPDATE
                SET status = 'in_progress', id_type = excluded.id_type,
                    id_number = excluded.id_number, id_last4 = excluded.id_last4,
                    provider_name = excluded.provider_name, reason = NULL, updated_at = now()
                WHERE identity_verifications.status IN ('in_progress', 'action_required')",
        )
        .bind(user.0)
        .bind(id_type.as_str())
        .bind(self.cipher.encrypt(user, number))
        .bind(number.last4())
        .bind(provider_name.chars().take(300).collect::<String>())
        .execute(self.system.pool())
        .await
        .map(|_| ())
        .map_err(Unavailable::new)
    }

    async fn number(&self, user: UserId) -> Result<Option<(IdType, IdNumber)>, Unavailable> {
        let row: Option<(String, Vec<u8>)> = sqlx::query_as(
            "SELECT id_type, id_number FROM identity_verifications WHERE user_id = $1",
        )
        .bind(user.0)
        .fetch_optional(self.system.pool())
        .await
        .map_err(Unavailable::new)?;

        let Some((id_type, stored)) = row else {
            return Ok(None);
        };
        let id_type = IdType::parse(&id_type).map_err(Unavailable::new)?;
        let number = self.cipher.decrypt(user, &stored);
        Ok(Some((id_type, number.map_err(Unavailable::new)?)))
    }

    async fn record_selfie(
        &self,
        user: UserId,
        problem: Option<SelfieProblem>,
        max_tries: u32,
    ) -> Result<(), Unavailable> {
        sqlx::query(
            "UPDATE identity_verifications
             SET selfie_tries = selfie_tries + 1,
                 status = CASE WHEN $2::text IS NULL THEN 'approved'
                               WHEN selfie_tries + 1 >= $3 THEN 'rejected'
                               ELSE 'action_required' END,
                 reason = $2,
                 approved_at = CASE WHEN $2::text IS NULL THEN now() END,
                 updated_at = now()
             WHERE user_id = $1 AND status IN ('in_progress', 'action_required')",
        )
        .bind(user.0)
        .bind(problem.map(SelfieProblem::as_str))
        .bind(i32::try_from(max_tries).unwrap_or(i32::MAX))
        .execute(self.system.pool())
        .await
        .map(|_| ())
        .map_err(Unavailable::new)
    }
}

#[cfg(test)]
mod tests {
    use application::verification::Verifications;
    use domain::verification::{IdNumber, IdType, KycStatus, SelfieProblem};
    use sqlx::PgPool;

    use super::{IdCipher, PostgresVerifications, UserId};
    use crate::postgres::{AppPool, SystemPool, log_in};

    async fn store(pool: &PgPool) -> PostgresVerifications {
        let app = AppPool::new(log_in(pool, "paysplit_app").await);
        let system = SystemPool::for_tests(pool).await;
        let cipher = IdCipher::new(&"11".repeat(32).into()).expect("valid");
        PostgresVerifications::new(app, system, cipher)
    }

    async fn add_user(pool: &PgPool) -> UserId {
        let id = "INSERT INTO users (email, first_name, last_name, country, phone)
                  VALUES (gen_random_uuid() || '@x.com', 'Ada', 'Obi', 'NG', '+2348034567890')
                  RETURNING id";
        UserId(sqlx::query_scalar(id).fetch_one(pool).await.expect("added"))
    }

    fn bvn(number: &str) -> IdNumber {
        IdNumber::parse(number).expect("valid")
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn tries_are_limited_even_with_a_new_number(pool: PgPool) {
        let (store, ada) = (store(&pool).await, add_user(&pool).await);
        assert_eq!(
            store.find(ada).await.expect("read").status,
            KycStatus::NotStarted
        );

        store
            .save_number(ada, IdType::Bvn, &bvn("22222222222"), "Ada Obi")
            .await
            .expect("saved");
        let found = store.find(ada).await.expect("read");
        assert_eq!(
            (found.status, found.id_last4.as_deref()),
            (KycStatus::InProgress, Some("2222"))
        );
        let (kind, number) = store.number(ada).await.expect("read").expect("saved");
        assert_eq!((kind, number), (IdType::Bvn, bvn("22222222222")));

        store
            .record_selfie(ada, Some(SelfieProblem::NoMatch), 2)
            .await
            .expect("saved");
        let found = store.find(ada).await.expect("read");
        assert_eq!(found.status, KycStatus::ActionRequired);
        assert_eq!(found.problem, Some(SelfieProblem::NoMatch));

        store
            .save_number(ada, IdType::Nin, &bvn("70123456789"), "Ada Obi")
            .await
            .expect("saved");
        assert_eq!(store.find(ada).await.expect("read").selfie_tries, 1);
        store
            .record_selfie(ada, Some(SelfieProblem::NotLive), 2)
            .await
            .expect("saved");
        assert_eq!(
            store.find(ada).await.expect("read").status,
            KycStatus::Rejected
        );

        // Finished: nothing changes it.
        store
            .save_number(ada, IdType::Bvn, &bvn("22222222222"), "x")
            .await
            .expect("ignored");
        store.record_selfie(ada, None, 2).await.expect("ignored");
        assert_eq!(
            store.find(ada).await.expect("read").status,
            KycStatus::Rejected
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn users_see_their_progress_but_not_the_number(pool: PgPool) {
        let (store, ada, obi) = (
            store(&pool).await,
            add_user(&pool).await,
            add_user(&pool).await,
        );
        store
            .save_number(ada, IdType::Bvn, &bvn("22222222222"), "Ada Obi")
            .await
            .expect("saved");
        store.record_selfie(ada, None, 5).await.expect("saved");
        assert_eq!(
            store.find(ada).await.expect("read").status,
            KycStatus::Approved
        );
        assert_eq!(
            store.find(obi).await.expect("read").status,
            KycStatus::NotStarted
        );

        let stored: Vec<u8> = sqlx::query_scalar("SELECT id_number FROM identity_verifications")
            .fetch_one(&pool)
            .await
            .expect("read");
        assert!(!String::from_utf8_lossy(&stored).contains("22222222222"));

        for forbidden in [
            "SELECT id_number FROM identity_verifications",
            "SELECT provider_name FROM identity_verifications",
            "UPDATE identity_verifications SET status = 'approved'",
            "INSERT INTO identity_verifications (user_id, status, id_type, id_number, id_last4)
             VALUES (current_app_user(), 'approved', 'bvn', '\\x00', '0000')",
            "DELETE FROM identity_verifications",
        ] {
            let mut tx = store.app.begin(ada).await.expect("begun");
            let result = sqlx::query(forbidden).execute(&mut *tx).await;
            assert!(result.is_err(), "{forbidden}");
        }
    }
}
