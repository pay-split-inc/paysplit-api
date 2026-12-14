//! What administrators read, across every user. Uses the system login, so call it only
//! after checking the caller is an administrator.

use application::{
    Unavailable,
    admin::{AdminStore, AuditEntry, Overview, PlatformPayment, UserSummary},
    identity::Caller,
};
use domain::{identity::UserId, shared::money::Money, splitting::RunId};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    identity::events::{Actor, Event},
    postgres::SystemPool,
};

/// How many rows a list shows.
const LIMIT: i64 = 200;

#[derive(Debug, Clone)]
pub struct PostgresAdmin(pub SystemPool);

/// `search` as a LIKE pattern that matches it anywhere, with its own `%`, `_` and `\` taken
/// literally.
fn contains(search: &str) -> String {
    let escaped = search
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

fn money(kobo: i64) -> Result<Money, Unavailable> {
    Money::from_kobo(kobo).map_err(Unavailable::new)
}

type UserRow = (
    Uuid,
    String,
    String,
    String,
    String,
    String,
    bool,
    OffsetDateTime,
);

const USERS: &str = "SELECT u.id, u.email::text, u.first_name, u.last_name, u.status,
                            coalesce(v.status, 'not_started'),
                            EXISTS (SELECT FROM salary_accounts s WHERE s.user_id = u.id),
                            u.created_at
                     FROM users u LEFT JOIN identity_verifications v ON v.user_id = u.id
                     WHERE u.role = 'user'";

fn summary(
    (id, email, first_name, last_name, status, kyc, has_salary_account, created_at): UserRow,
) -> UserSummary {
    UserSummary {
        id: UserId(id),
        email,
        first_name,
        last_name,
        status,
        kyc,
        has_salary_account,
        created_at,
    }
}

type PaymentRow = (
    Uuid,
    Uuid,
    String,
    String,
    i64,
    Option<i64>,
    Option<i64>,
    Option<String>,
    OffsetDateTime,
);

type AuditRow = (
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    OffsetDateTime,
);

impl AdminStore for PostgresAdmin {
    async fn is_admin(&self, user: UserId) -> Result<bool, Unavailable> {
        let admin: Option<bool> = sqlx::query_scalar(
            "SELECT role = 'admin' AND status = 'active' FROM users WHERE id = $1",
        )
        .bind(user.0)
        .fetch_optional(self.0.pool())
        .await
        .map_err(Unavailable::new)?;
        Ok(admin == Some(true))
    }

    async fn overview(&self) -> Result<Overview, Unavailable> {
        let (users, verified, salary): (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM users WHERE role = 'user'),
                    (SELECT count(*) FROM users u JOIN identity_verifications v ON v.user_id = u.id
                     WHERE u.role = 'user' AND v.status = 'approved'),
                    (SELECT coalesce(sum(amount_kobo), 0)::bigint FROM salary_payments
                     WHERE status = 'received')",
        )
        .fetch_one(self.0.pool())
        .await
        .map_err(Unavailable::new)?;
        let count = |n: i64| u64::try_from(n).unwrap_or(0);
        Ok(Overview {
            users: count(users),
            verified: count(verified),
            unverified: count(users - verified),
            salary_received: money(salary)?,
        })
    }

    async fn users(&self, search: Option<&str>) -> Result<Vec<UserSummary>, Unavailable> {
        let query = format!(
            "{USERS} AND ($1::text IS NULL OR u.email::text ILIKE $1
                                       OR (u.first_name || ' ' || u.last_name) ILIKE $1)
             ORDER BY u.created_at DESC, u.id LIMIT $2"
        );
        let rows: Vec<UserRow> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(search.map(contains))
            .bind(LIMIT)
            .fetch_all(self.0.pool())
            .await
            .map_err(Unavailable::new)?;
        Ok(rows.into_iter().map(summary).collect())
    }

    async fn user(&self, user: UserId) -> Result<Option<UserSummary>, Unavailable> {
        let query = format!("{USERS} AND u.id = $1");
        let row: Option<UserRow> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(user.0)
            .fetch_optional(self.0.pool())
            .await
            .map_err(Unavailable::new)?;
        Ok(row.map(summary))
    }

    async fn payments(&self, status: Option<&str>) -> Result<Vec<PlatformPayment>, Unavailable> {
        let rows: Vec<PaymentRow> = sqlx::query_as(
            "SELECT p.id, p.user_id, u.email::text, p.status, p.requested_kobo, p.amount_kobo,
                    p.fee_kobo, p.provider_id, p.created_at
             FROM salary_payments p JOIN users u ON u.id = p.user_id
             WHERE $1::text IS NULL OR p.status = $1
             ORDER BY p.created_at DESC, p.id LIMIT $2",
        )
        .bind(status)
        .bind(LIMIT)
        .fetch_all(self.0.pool())
        .await
        .map_err(Unavailable::new)?;
        rows.into_iter()
            .map(
                |(id, user, email, status, requested, amount, fee, reference, created_at)| {
                    Ok(PlatformPayment {
                        id,
                        user: UserId(user),
                        email,
                        status,
                        requested: money(requested)?,
                        amount: amount.map(money).transpose()?,
                        fee: fee.map(money).transpose()?,
                        provider_reference: reference,
                        created_at,
                    })
                },
            )
            .collect()
    }

    async fn audit(
        &self,
        event: Option<&str>,
        email: Option<&str>,
    ) -> Result<Vec<AuditEntry>, Unavailable> {
        // An event about an address with no account has only the masked address.
        let rows: Vec<AuditRow> = sqlx::query_as(
            "SELECT e.event_type, e.outcome, e.reason, e.actor_type, a.email::text,
                    coalesce(s.email::text, e.identifier_masked), host(e.ip), e.user_agent,
                    e.created_at
             FROM auth_events e
             LEFT JOIN users a ON a.id = e.actor_user_id
             LEFT JOIN users s ON s.id = e.subject_user_id
             WHERE ($1::text IS NULL OR e.event_type = $1)
               AND ($2::text IS NULL OR s.email::text ILIKE $2)
             ORDER BY e.created_at DESC, e.id LIMIT $3",
        )
        .bind(event)
        .bind(email.map(contains))
        .bind(LIMIT)
        .fetch_all(self.0.pool())
        .await
        .map_err(Unavailable::new)?;
        Ok(rows
            .into_iter()
            .map(
                |(event, outcome, reason, actor_type, actor_email, subject_email, ip, ua, at)| {
                    AuditEntry {
                        event,
                        outcome,
                        reason,
                        actor_type,
                        actor_email,
                        subject_email,
                        ip,
                        user_agent: ua,
                        at,
                    }
                },
            )
            .collect())
    }

    async fn run_owner(&self, run: RunId) -> Result<Option<UserId>, Unavailable> {
        sqlx::query_scalar("SELECT user_id FROM split_runs WHERE id = $1")
            .bind(run.0)
            .fetch_optional(self.0.pool())
            .await
            .map(|owner: Option<Uuid>| owner.map(UserId))
            .map_err(Unavailable::new)
    }

    async fn record(
        &self,
        admin: UserId,
        event: &'static str,
        subject: UserId,
        caller: &Caller,
    ) -> Result<(), Unavailable> {
        let mut db = self.0.pool().acquire().await.map_err(Unavailable::new)?;
        let event = Event {
            subject: Some(subject),
            caller: Some(caller),
            ..Event::success(event, Actor::Admin(admin))
        };
        event.record(&mut db).await.map_err(Unavailable::new)
    }
}

/// Give an active user the admin role. `false`: no active user has that email. Called by
/// the operator's command, never by a request.
pub async fn make_admin(owner: &sqlx::PgPool, email: &str) -> Result<bool, Unavailable> {
    let done = sqlx::query(
        "UPDATE users SET role = 'admin', updated_at = now()
         WHERE email = $1 AND status = 'active'",
    )
    .bind(email)
    .execute(owner)
    .await
    .map_err(Unavailable::new)?;
    Ok(done.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use application::admin::AdminStore;
    use domain::identity::UserId;
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::{PostgresAdmin, contains, make_admin};
    use crate::postgres::SystemPool;

    #[sqlx::test(migrations = "../../migrations")]
    async fn only_an_active_user_can_be_made_an_administrator(pool: PgPool) {
        let add = |email: &'static str, status: &'static str| {
            let pool = pool.clone();
            async move {
                let verified = if status == "pending" {
                    None
                } else {
                    Some(time::OffsetDateTime::now_utc())
                };
                let id: Uuid = sqlx::query_scalar(
                    "INSERT INTO users (email, first_name, last_name, status, email_verified_at)
                     VALUES ($1, 'Ada', 'Obi', $2, $3) RETURNING id",
                )
                .bind(email)
                .bind(status)
                .bind(verified)
                .fetch_one(&pool)
                .await
                .expect("added");
                UserId(id)
            }
        };
        let ada = add("ada@x.com", "active").await;
        let obi = add("obi@x.com", "pending").await;
        let store = PostgresAdmin(SystemPool::for_tests(&pool).await);
        assert!(!store.is_admin(ada).await.expect("read"));

        assert!(make_admin(&pool, "ada@x.com").await.expect("ran"));
        assert!(!make_admin(&pool, "obi@x.com").await.expect("ran"));
        assert!(!make_admin(&pool, "nobody@x.com").await.expect("ran"));
        assert!(store.is_admin(ada).await.expect("read"));
        assert!(!store.is_admin(obi).await.expect("read"));
    }

    #[test]
    fn a_search_is_taken_literally() {
        assert_eq!(contains("ada"), "%ada%");
        assert_eq!(contains("50%_off\\"), "%50\\%\\_off\\\\%");
    }
}
