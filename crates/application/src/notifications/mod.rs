//! Use cases for emails and in-app alerts.

use domain::identity::Email;
use secrecy::SecretString;

use crate::Unavailable;

/// Never put anything a user typed in `html`: a stranger could sign up with someone's
/// address and a "name" that's an advert, and we'd deliver it.
#[derive(Debug)]
pub struct EmailMessage {
    pub to: Email,
    pub subject: &'static str,
    /// May hold a code, so it's kept out of logs.
    pub html: SecretString,
}

pub trait Mailer: Send + Sync {
    fn send(&self, message: &EmailMessage) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

/// One notification, as its owner sees it in the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub id: domain::notifications::NotificationId,
    pub kind: domain::notifications::NotificationKind,
    pub title: String,
    pub body: String,
    /// Where in the app to see more, such as `/transactions`.
    pub link: String,
    pub read_at: Option<time::OffsetDateTime>,
    pub created_at: time::OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inbox {
    pub unread: u32,
    /// The latest, newest first.
    pub latest: Vec<Notification>,
}

pub trait Notifications: Send + Sync {
    fn inbox(
        &self,
        user: domain::identity::UserId,
    ) -> impl Future<Output = Result<Inbox, Unavailable>> + Send;

    fn read_all(
        &self,
        user: domain::identity::UserId,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

/// A notification's email, still to send.
#[derive(Debug, Clone)]
pub struct NotificationEmail {
    pub to: Email,
    pub kind: domain::notifications::NotificationKind,
    /// Our words and amounts only.
    pub body: String,
}

pub trait NotificationEmails: Send + Sync {
    /// `None` once it's been sent, or if there's nothing to send.
    fn unsent(
        &self,
        id: domain::notifications::NotificationId,
    ) -> impl Future<Output = Result<Option<NotificationEmail>, Unavailable>> + Send;

    fn sent(
        &self,
        id: domain::notifications::NotificationId,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

/// Email a notification, once.
pub async fn send_notification_email(
    store: &impl NotificationEmails,
    mailer: &impl Mailer,
    id: domain::notifications::NotificationId,
) -> Result<(), Unavailable> {
    let Some(email) = store.unsent(id).await? else {
        return Ok(());
    };
    let html = format!(
        "<p>{}</p><p>Open PaySplit to see the details.</p>\
         <p>You get these emails about money moving in your PaySplit account.</p>",
        email.body
    );
    let message = EmailMessage {
        to: email.to,
        subject: email.kind.subject(),
        html: html.into(),
    };
    mailer.send(&message).await?;
    store.sent(id).await
}
