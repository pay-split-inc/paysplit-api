use application::{
    Unavailable,
    destinations::{
        banks::VerifiedAccount,
        beneficiaries::{Beneficiaries, Beneficiary, BeneficiaryDetails, BeneficiaryError},
    },
};
use domain::{
    destinations::{
        AccountNumber, BankAccount, BankCode, BeneficiaryCategory, BeneficiaryId, BeneficiaryName,
        Narration,
    },
    identity::UserId,
    splitting::Destination,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    postgres::{AppPool, one_at_a_time},
    splitting::has_rule,
};

#[derive(Debug, Clone)]
pub struct PostgresBeneficiaries {
    app: AppPool,
    /// How many one user may have.
    max: u32,
}

impl PostgresBeneficiaries {
    #[must_use]
    pub fn new(app: AppPool, max: u32) -> Self {
        Self { app, max }
    }
}

impl Beneficiaries for PostgresBeneficiaries {
    async fn create(
        &self,
        user: UserId,
        details: &BeneficiaryDetails,
        account: &VerifiedAccount,
    ) -> Result<Beneficiary, BeneficiaryError> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        one_at_a_time(&mut tx, user).await?;
        let has: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM beneficiaries WHERE user_id = $1 AND removed_at IS NULL",
        )
        .bind(user.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        if has >= i64::from(self.max) {
            return Err(BeneficiaryError::TooMany);
        }

        let row: Row = sqlx::query_as(
            "INSERT INTO beneficiaries (user_id, name, category, narration, bank_code, bank_name,
                                        account_number, account_name)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *",
        )
        .bind(user.0)
        .bind(details.name.as_str())
        .bind(details.category.as_str())
        .bind(details.narration.as_ref().map(Narration::as_str))
        .bind(account.account.bank.as_str())
        .bind(&account.bank_name)
        .bind(account.account.number.expose())
        .bind(&account.account_name)
        .fetch_one(&mut *tx)
        .await
        .map_err(refused)?;
        tx.commit().await.map_err(Unavailable::new)?;

        Ok(row.beneficiary()?)
    }

    async fn list(&self, user: UserId) -> Result<Vec<Beneficiary>, Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT * FROM beneficiaries WHERE user_id = $1 AND removed_at IS NULL
             ORDER BY created_at, id",
        )
        .bind(user.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        rows.into_iter().map(Row::beneficiary).collect()
    }

    async fn find(
        &self,
        user: UserId,
        beneficiary: BeneficiaryId,
    ) -> Result<Beneficiary, BeneficiaryError> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        let row: Option<Row> = sqlx::query_as(
            "SELECT * FROM beneficiaries WHERE id = $1 AND user_id = $2 AND removed_at IS NULL",
        )
        .bind(beneficiary.0)
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        Ok(row.ok_or(BeneficiaryError::NotFound)?.beneficiary()?)
    }

    async fn update(
        &self,
        user: UserId,
        beneficiary: BeneficiaryId,
        details: &BeneficiaryDetails,
        account: Option<&VerifiedAccount>,
    ) -> Result<Beneficiary, BeneficiaryError> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        let row: Option<Row> = sqlx::query_as(
            "UPDATE beneficiaries SET name = $3, category = $4, narration = $5,
                    bank_code = coalesce($6, bank_code),
                    bank_name = coalesce($7, bank_name),
                    account_number = coalesce($8, account_number),
                    account_name = coalesce($9, account_name),
                    updated_at = now()
             WHERE id = $1 AND user_id = $2 AND removed_at IS NULL RETURNING *",
        )
        .bind(beneficiary.0)
        .bind(user.0)
        .bind(details.name.as_str())
        .bind(details.category.as_str())
        .bind(details.narration.as_ref().map(Narration::as_str))
        .bind(account.map(|new| new.account.bank.as_str()))
        .bind(account.map(|new| &new.bank_name))
        .bind(account.map(|new| new.account.number.expose()))
        .bind(account.map(|new| &new.account_name))
        .fetch_optional(&mut *tx)
        .await
        .map_err(refused)?;
        tx.commit().await.map_err(Unavailable::new)?;

        Ok(row.ok_or(BeneficiaryError::NotFound)?.beneficiary()?)
    }

    async fn remove(
        &self,
        user: UserId,
        beneficiary: BeneficiaryId,
    ) -> Result<(), BeneficiaryError> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        one_at_a_time(&mut tx, user).await?;
        let removed = sqlx::query(
            "UPDATE beneficiaries SET removed_at = now()
             WHERE id = $1 AND user_id = $2 AND removed_at IS NULL",
        )
        .bind(beneficiary.0)
        .bind(user.0)
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        if removed.rows_affected() == 0 {
            return Err(BeneficiaryError::NotFound);
        }
        if has_rule(&mut tx, Destination::Beneficiary(beneficiary)).await? {
            return Err(BeneficiaryError::HasRule);
        }
        tx.commit().await.map_err(Unavailable::new)?;
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    category: String,
    narration: Option<String>,
    bank_code: String,
    bank_name: String,
    account_number: String,
    account_name: String,
    created_at: OffsetDateTime,
}

impl Row {
    fn beneficiary(self) -> Result<Beneficiary, Unavailable> {
        let narration = self.narration.as_deref().map(Narration::parse).transpose();
        let account = BankAccount {
            bank: BankCode::parse(&self.bank_code).map_err(Unavailable::new)?,
            number: AccountNumber::parse(&self.account_number).map_err(Unavailable::new)?,
        };
        Ok(Beneficiary {
            id: BeneficiaryId(self.id),
            details: BeneficiaryDetails {
                name: BeneficiaryName::parse(&self.name).map_err(Unavailable::new)?,
                category: BeneficiaryCategory::parse(&self.category).map_err(Unavailable::new)?,
                narration: narration.map_err(Unavailable::new)?,
            },
            account: VerifiedAccount {
                account,
                bank_name: self.bank_name,
                account_name: self.account_name,
            },
            created_at: self.created_at,
        })
    }
}

/// Why Postgres wouldn't save it.
fn refused(err: sqlx::Error) -> BeneficiaryError {
    let constraint = err.as_database_error().and_then(|err| err.constraint());
    if constraint == Some("beneficiaries_one_account") {
        return BeneficiaryError::AccountTaken;
    }
    Unavailable::new(err).into()
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::{
        AccountNumber, AppPool, BankAccount, BankCode, Beneficiaries, BeneficiaryCategory,
        BeneficiaryDetails, BeneficiaryError, BeneficiaryId, BeneficiaryName,
        PostgresBeneficiaries, UserId, Uuid, VerifiedAccount,
    };
    use crate::postgres::log_in;

    async fn beneficiaries(pool: &PgPool) -> PostgresBeneficiaries {
        let app = AppPool::new(log_in(pool, "paysplit_app").await);
        PostgresBeneficiaries::new(app, 2)
    }

    async fn add_user(pool: &PgPool) -> UserId {
        let id = "INSERT INTO users (email, first_name, last_name)
                  VALUES (gen_random_uuid() || '@x.com', 'Ada', 'Obi') RETURNING id";
        UserId(sqlx::query_scalar(id).fetch_one(pool).await.expect("added"))
    }

    fn named(name: &str) -> BeneficiaryDetails {
        BeneficiaryDetails {
            name: BeneficiaryName::parse(name).expect("valid"),
            category: BeneficiaryCategory::Family,
            narration: None,
        }
    }

    fn account(number: &str) -> VerifiedAccount {
        VerifiedAccount {
            account: BankAccount {
                bank: BankCode::parse("044").expect("valid"),
                number: AccountNumber::parse(number).expect("valid"),
            },
            bank_name: "Access Bank".to_owned(),
            account_name: format!("Owner of {number}"),
        }
    }

    const ONE: &str = "0690000031";
    const TWO: &str = "0690000032";

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_beneficiary_is_private_to_its_owner(pool: PgPool) {
        let all = beneficiaries(&pool).await;
        let (ada, obi) = (add_user(&pool).await, add_user(&pool).await);
        let mum = all.create(ada, &named("Mum"), &account(ONE)).await;
        let id = mum.expect("made").id;

        assert_eq!(all.list(ada).await.expect("read").len(), 1);
        assert_eq!(all.list(obi).await.expect("read").len(), 0);
        for refused in [
            all.find(obi, id).await.err(),
            all.update(obi, id, &named("x"), Some(&account(TWO)))
                .await
                .err(),
            all.remove(obi, id).await.err(),
            all.find(ada, BeneficiaryId(Uuid::new_v4())).await.err(),
        ] {
            assert!(matches!(refused, Some(BeneficiaryError::NotFound)));
        }
        let still = all.find(ada, id).await.expect("found");
        assert_eq!(still.details.name.as_str(), "Mum");
        assert_eq!(still.account.account.number.expose(), ONE);

        // Postgres alone would also have stopped it.
        let mut tx = all.app.begin(obi).await.expect("begun");
        let stolen = sqlx::query("UPDATE beneficiaries SET account_number = '0000000000'");
        let stolen = stolen.execute(&mut *tx).await.expect("allowed");
        assert_eq!(stolen.rows_affected(), 0);
        let planted = "INSERT INTO beneficiaries (user_id, name, category, bank_code, bank_name,
                                                  account_number, account_name)
                       VALUES ($1, 'x', 'other', '044', 'x', '0000000000', 'x')";
        let planted = sqlx::query(planted).bind(ada.0).execute(&mut *tx).await;
        assert!(planted.is_err());
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn the_account_changes_only_when_asked(pool: PgPool) {
        let (all, ada) = (beneficiaries(&pool).await, add_user(&pool).await);
        let made = all.create(ada, &named("Mum"), &account(ONE)).await;
        let id = made.expect("made").id;

        let kept = all.update(ada, id, &named("Mother"), None).await;
        let kept = kept.expect("updated");
        assert_eq!(kept.details.name.as_str(), "Mother");
        assert_eq!(kept.account.account.number.expose(), ONE);

        let (name, two) = (named("Mother"), account(TWO));
        let moved = all.update(ada, id, &name, Some(&two)).await;
        let moved = moved.expect("updated");
        assert_eq!(moved.account.account.number.expose(), TWO);
        assert_eq!(moved.account.account_name, format!("Owner of {TWO}"));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn accounts_are_not_repeated(pool: PgPool) {
        let all = beneficiaries(&pool).await;
        let (ada, obi) = (add_user(&pool).await, add_user(&pool).await);
        let one = all.create(ada, &named("One"), &account(ONE)).await;
        let one = one.expect("made").id;
        let two = all.create(ada, &named("Two"), &account(TWO)).await;
        let two = two.expect("made").id;

        let taken = all
            .update(ada, two, &named("Two"), Some(&account(ONE)))
            .await;
        assert!(matches!(taken, Err(BeneficiaryError::AccountTaken)));

        // Someone else's is free, and so is a removed one's.
        let theirs = all.create(obi, &named("One"), &account(ONE)).await;
        theirs.expect("made");
        all.remove(ada, one).await.expect("removed");
        let again = all.remove(ada, one).await;
        assert!(matches!(again, Err(BeneficiaryError::NotFound)));
        let new = all.create(ada, &named("One"), &account(ONE)).await;
        new.expect("made");
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn nobody_has_too_many(pool: PgPool) {
        let (all, ada) = (beneficiaries(&pool).await, add_user(&pool).await);
        let (name, accounts) = (
            named("x"),
            [account(ONE), account(TWO), account("0690000033")],
        );
        let [a, b, c] = &accounts;
        let (a, b, c) = tokio::join!(
            all.create(ada, &name, a),
            all.create(ada, &name, b),
            all.create(ada, &name, c),
        );
        let refused: Vec<_> = [a, b, c].into_iter().filter_map(Result::err).collect();
        assert!(matches!(refused[..], [BeneficiaryError::TooMany]));
    }
}
