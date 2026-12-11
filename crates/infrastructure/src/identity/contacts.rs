use application::{
    Unavailable,
    identity::emails::{Contact, Contacts},
};
use domain::identity::{Email, UserId, UserStatus};

use super::events::{Actor, Event};
use crate::postgres::SystemPool;

#[derive(Debug, Clone)]
pub struct PostgresContacts(pub SystemPool);

impl Contacts for PostgresContacts {
    async fn find(&self, user: UserId) -> Result<Option<Contact>, Unavailable> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT email::text, status FROM users WHERE id = $1")
                .bind(user.0)
                .fetch_optional(self.0.pool())
                .await
                .map_err(Unavailable::new)?;

        row.map(|(email, status)| {
            Ok(Contact {
                email: Email::parse(&email).map_err(Unavailable::new)?,
                status: UserStatus::parse(&status).map_err(Unavailable::new)?,
            })
        })
        .transpose()
    }

    async fn code_sent(&self, user: UserId, email: &Email) -> Result<(), Unavailable> {
        let mut db = self.0.pool().acquire().await.map_err(Unavailable::new)?;
        let event = Event {
            subject: Some(user),
            email: Some(email),
            ..Event::success("verification_sent", Actor::System)
        };
        event.record(&mut db).await.map_err(Unavailable::new)
    }
}
