//! What administrators can see and do. Every use case here must only be reached after
//! checking that the caller is an administrator.

use domain::{identity::UserId, shared::money::Money};
use time::OffsetDateTime;

use crate::Unavailable;

/// The platform at a glance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    pub users: u64,
    /// KYC approved.
    pub verified: u64,
    pub unverified: u64,
    /// Every salary payment confirmed by the provider.
    pub salary_received: Money,
}

/// One user in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserSummary {
    pub id: UserId,
    pub email: String,
    pub first_name: String,
    pub last_name: String,
    /// `pending`, `active` or `suspended`.
    pub status: String,
    /// `not_started`, `in_progress`, `action_required`, `approved` or `rejected`.
    pub kyc: String,
    pub has_salary_account: bool,
    pub created_at: OffsetDateTime,
}

/// A salary payment anywhere on the platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformPayment {
    pub id: uuid::Uuid,
    pub user: UserId,
    pub email: String,
    pub status: String,
    pub requested: Money,
    pub amount: Option<Money>,
    pub fee: Option<Money>,
    pub provider_reference: Option<String>,
    pub created_at: OffsetDateTime,
}

/// One line of the audit trail, across all users.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub event: String,
    pub outcome: String,
    pub reason: Option<String>,
    /// `user`, `admin`, `system` or `anonymous`.
    pub actor_type: String,
    pub actor_email: Option<String>,
    /// Whose account it was about.
    pub subject_email: Option<String>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub at: OffsetDateTime,
}

pub trait AdminStore: Send + Sync {
    /// Is this user an administrator? Checked on every admin request.
    fn is_admin(&self, user: UserId) -> impl Future<Output = Result<bool, Unavailable>> + Send;

    fn overview(&self) -> impl Future<Output = Result<Overview, Unavailable>> + Send;

    /// The newest first; `search` matches part of the email or name.
    fn users(
        &self,
        search: Option<&str>,
    ) -> impl Future<Output = Result<Vec<UserSummary>, Unavailable>> + Send;

    fn user(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<Option<UserSummary>, Unavailable>> + Send;

    /// The newest first, optionally only those with this status.
    fn payments(
        &self,
        status: Option<&str>,
    ) -> impl Future<Output = Result<Vec<PlatformPayment>, Unavailable>> + Send;

    /// The newest first, optionally only this event, or only about this email.
    fn audit(
        &self,
        event: Option<&str>,
        email: Option<&str>,
    ) -> impl Future<Output = Result<Vec<AuditEntry>, Unavailable>> + Send;

    /// Whose split run this is. `None`: there's no such run.
    fn run_owner(
        &self,
        run: domain::splitting::RunId,
    ) -> impl Future<Output = Result<Option<UserId>, Unavailable>> + Send;

    /// Record what an administrator did to a user's account.
    fn record(
        &self,
        admin: UserId,
        event: &'static str,
        subject: UserId,
        caller: &crate::identity::Caller,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}
