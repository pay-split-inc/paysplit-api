//! What has happened on a user's account: their own audit trail.

use domain::identity::UserId;
use time::OffsetDateTime;

use crate::Unavailable;

/// One thing that happened on the account, from the append-only record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountEvent {
    /// Such as `login_success` or `password_reset_completed`.
    pub kind: String,
    /// `success`, `failure` or `denied`.
    pub outcome: String,
    pub reason: Option<String>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub at: OffsetDateTime,
}

pub trait Activity: Send + Sync {
    /// The latest, newest first. Only the user's own.
    fn recent(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<Vec<AccountEvent>, Unavailable>> + Send;
}
