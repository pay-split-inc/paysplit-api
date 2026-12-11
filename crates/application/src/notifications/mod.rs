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
