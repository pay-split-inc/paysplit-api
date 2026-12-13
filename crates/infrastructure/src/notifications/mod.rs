//! Notifications in Postgres: written with the money movement they're about, and each
//! emailed once by a job.

use application::{
    Unavailable,
    notifications::{Inbox, Notification, NotificationEmail, NotificationEmails, Notifications},
};
use domain::{
    identity::{Email, UserId},
    notifications::{NotificationId, NotificationKind},
};
use sqlx::{Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    jobs::{Client, notifications::SendNotificationEmail},
    postgres::{AppPool, SystemPool},
};

/// How many a user sees.
const RECENT: i64 = 30;

/// A notification to write.
#[derive(Debug, Clone)]
pub(crate) struct Note {
    pub kind: NotificationKind,
    pub title: String,
    pub body: String,
    /// Our words and amounts only: it's emailed.
    pub email_body: String,
}

/// Save it, and set a job to email it, in the caller's transaction: both or neither.
pub(crate) async fn notify(
    tx: &mut Transaction<'static, Postgres>,
    jobs: &Client,
    user: UserId,
    note: Note,
) -> Result<(), Unavailable> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO notifications (user_id, kind, title, body, email_body, link)
         VALUES ($1, $2, $3, $4, $5, '/transactions') RETURNING id",
    )
    .bind(user.0)
    .bind(note.kind.as_str())
    .bind(&note.title)
    .bind(&note.body)
    .bind(&note.email_body)
    .fetch_one(&mut **tx)
    .await
    .map_err(Unavailable::new)?;
    let job = SendNotificationEmail {
        notification_id: id,
    };
    jobs.insert(job)
        .tx(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
    Ok(())
}

/// 250000 kobo is "₦2,500.00".
pub(crate) fn naira(kobo: i64) -> String {
    let whole = (kobo / 100).to_string();
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("₦{grouped}.{:02}", kobo % 100)
}

#[derive(Debug, Clone)]
pub struct PostgresNotifications {
    app: AppPool,
    system: SystemPool,
}

impl PostgresNotifications {
    #[must_use]
    pub fn new(app: AppPool, system: SystemPool) -> Self {
        Self { app, system }
    }
}

type Row = (
    Uuid,
    String,
    String,
    String,
    String,
    Option<OffsetDateTime>,
    OffsetDateTime,
);

impl Notifications for PostgresNotifications {
    async fn inbox(&self, user: UserId) -> Result<Inbox, Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        
        let unread: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM notifications WHERE user_id = $1 AND read_at IS NULL",
        )
        .bind(user.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, kind, title, body, link, read_at, created_at FROM notifications
             WHERE user_id = $1 ORDER BY created_at DESC, id LIMIT $2",
        )
        .bind(user.0)
        .bind(RECENT)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let latest = rows
            .into_iter()
            .map(|(id, kind, title, body, link, read_at, created_at)| {
                Ok(Notification {
                    id: NotificationId(id),
                    kind: NotificationKind::parse(&kind).map_err(Unavailable::new)?,
                    title,
                    body,
                    link,
                    read_at,
                    created_at,
                })
            });
        Ok(Inbox {
            unread: u32::try_from(unread).unwrap_or(u32::MAX),
            latest: latest.collect::<Result<_, Unavailable>>()?,
        })
    }

    async fn read_all(&self, user: UserId) -> Result<(), Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        sqlx::query(
            "UPDATE notifications SET read_at = now() WHERE user_id = $1 AND read_at IS NULL",
        )
        .bind(user.0)
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)
    }
}

impl NotificationEmails for PostgresNotifications {
    async fn unsent(&self, id: NotificationId) -> Result<Option<NotificationEmail>, Unavailable> {
        let row: Option<(String, String, String)> = sqlx::query_as(
            "SELECT u.email::text, n.kind, n.email_body
             FROM notifications n JOIN users u ON u.id = n.user_id
             WHERE n.id = $1 AND n.emailed_at IS NULL AND u.status = 'active'",
        )
        .bind(id.0)
        .fetch_optional(self.system.pool())
        .await
        .map_err(Unavailable::new)?;
        row.map(|(to, kind, body)| {
            Ok(NotificationEmail {
                to: Email::parse(&to).map_err(Unavailable::new)?,
                kind: NotificationKind::parse(&kind).map_err(Unavailable::new)?,
                body,
            })
        })
        .transpose()
    }

    async fn sent(&self, id: NotificationId) -> Result<(), Unavailable> {
        sqlx::query("UPDATE notifications SET emailed_at = now() WHERE id = $1")
            .bind(id.0)
            .execute(self.system.pool())
            .await
            .map(|_| ())
            .map_err(Unavailable::new)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use application::{
        Unavailable,
        notifications::{EmailMessage, Mailer, send_notification_email},
    };
    use domain::{identity::UserId, notifications::NotificationKind};
    use secrecy::ExposeSecret;
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::{Note, PostgresNotifications, naira, notify};
    use crate::{
        jobs::insert_only,
        postgres::{self, AppPool, SystemPool, log_in},
    };

    /// Keeps what it was asked to send.
    #[derive(Default)]
    struct Outbox(Mutex<Vec<(String, &'static str, String)>>);

    impl Mailer for Outbox {
        fn send(
            &self,
            message: &EmailMessage,
        ) -> impl Future<Output = Result<(), Unavailable>> + Send {
            let sent = (
                message.to.as_str().to_owned(),
                message.subject,
                message.html.expose_secret().to_owned(),
            );
            self.0.lock().expect("unpoisoned").push(sent);
            std::future::ready(Ok(()))
        }
    }

    #[sqlx::test(migrations = false)]
    async fn a_notification_is_emailed_once_without_what_the_user_typed(pool: PgPool) {
        postgres::migrate(&pool).await.expect("migrations");
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, first_name, last_name, status, email_verified_at)
             VALUES ('ada@x.com', 'Ada', 'Obi', 'active', now()) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("added");
        let system = SystemPool::for_tests(&pool).await;
        let jobs = insert_only(&system).expect("valid");
        let mut tx = riverqueue::database::begin_postgres(system.pool())
            .await
            .expect("begun");
        let note = Note {
            kind: NotificationKind::TransferSent,
            title: "Transfer arrived".to_owned(),
            body: "₦500.00 reached <b>Mum</b>'s bank.".to_owned(),
            email_body: "₦500.00 reached your beneficiary's bank.".to_owned(),
        };
        notify(&mut tx, &jobs, UserId(id), note)
            .await
            .expect("saved");
        tx.commit().await.expect("committed");

        let app = AppPool::new(log_in(&pool, "paysplit_app").await);
        let store = PostgresNotifications::new(app, system);
        let note: Uuid = sqlx::query_scalar("SELECT id FROM notifications")
            .fetch_one(&pool)
            .await
            .expect("one");
        let outbox = Outbox::default();
        for _ in 0..2 {
            let id = domain::notifications::NotificationId(note);
            send_notification_email(&store, &outbox, id)
                .await
                .expect("sent");
        }
        let sent = outbox.0.lock().expect("unpoisoned").clone();
        assert_eq!(sent.len(), 1);
        let (to, subject, html) = &sent[0];
        assert_eq!((to.as_str(), *subject), ("ada@x.com", "A transfer arrived"));
        assert!(
            html.contains("your beneficiary") && !html.contains("Mum"),
            "{html}"
        );
    }

    #[test]
    fn amounts_read_as_naira() {
        assert_eq!(naira(250_000), "₦2,500.00");
        assert_eq!(naira(5), "₦0.05");
        assert_eq!(naira(12_345_678_900), "₦123,456,789.00");
    }
}
