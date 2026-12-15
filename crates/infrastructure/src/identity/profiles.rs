use application::{
    Unavailable,
    identity::{
        activity::{AccountEvent, Activity},
        profile::{Profile, Profiles},
    },
};
use domain::identity::{Country, Phone, UserId};

use crate::postgres::AppPool;

#[derive(Debug, Clone)]
pub struct PostgresProfiles(pub AppPool);

type Row = (String, String, String, Option<String>, Option<String>);

impl Profiles for PostgresProfiles {
    async fn own(&self, user: UserId) -> Result<Option<Profile>, Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        let row: Option<Row> = sqlx::query_as(
            "SELECT email::text, first_name, last_name, country, phone FROM users WHERE id = $1",
        )
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        Ok(
            row.map(|(email, first_name, last_name, country, phone)| Profile {
                id: user,
                email,
                first_name,
                last_name,
                country,
                phone,
            }),
        )
    }

    async fn set_contact(
        &self,
        user: UserId,
        country: &Country,
        phone: &Phone,
    ) -> Result<(), Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        sqlx::query("UPDATE users SET country = $2, phone = $3, updated_at = now() WHERE id = $1")
            .bind(user.0)
            .bind(country.as_str())
            .bind(phone.as_str())
            .execute(&mut *tx)
            .await
            .map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)
    }
}
/// How many events a user sees.
const RECENT: i64 = 50;

type EventRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    time::OffsetDateTime,
);

impl Activity for PostgresProfiles {
    async fn recent(&self, user: UserId) -> Result<Vec<AccountEvent>, Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        // Row-level security already limits this login to the user's own events; the
        // filter says so too.
        let rows: Vec<EventRow> = sqlx::query_as(
            "SELECT event_type, outcome, reason, host(ip), user_agent, created_at
             FROM auth_events WHERE subject_user_id = $1
             ORDER BY created_at DESC, id LIMIT $2",
        )
        .bind(user.0)
        .bind(RECENT)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        Ok(rows
            .into_iter()
            .map(|(kind, outcome, reason, ip, user_agent, at)| AccountEvent {
                kind,
                outcome,
                reason,
                ip,
                user_agent,
                at,
            })
            .collect())
    }
}
