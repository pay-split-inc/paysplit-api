//! Saving movements of money.

use crate::Unavailable;

/// Why a movement of money wasn't saved. None of it was: it's all or nothing.
#[derive(Debug, thiserror::Error)]
pub enum PostError {
    #[error("there isn't enough money in the account")]
    InsufficientFunds,
    /// It doesn't exist, is closed, or is someone else's.
    #[error("the account can't be used")]
    AccountUnusable,
    #[error("the reference was already used for a different movement")]
    ReferenceReused,
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

/// One movement of a user's money, as they see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Movement {
    pub id: domain::ledger::TransactionId,
    pub kind: domain::ledger::TransactionKind,
    pub amount: domain::shared::money::Money,
    /// The wallet it went into or came out of.
    pub wallet: Option<String>,
    /// The beneficiary it was sent to.
    pub beneficiary: Option<String>,
    pub created_at: time::OffsetDateTime,
}

/// A movement with what a receipt shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovementDetail {
    pub movement: Movement,
    /// Ours: the same movement always has the same one.
    pub reference: String,
    /// For a split's movement: the run, and the rule as it was called then.
    pub run: Option<domain::splitting::RunId>,
    pub rule_name: Option<String>,
    /// For a transfer to a beneficiary: `pending`, `sent` or `failed`.
    pub transfer_status: Option<String>,
    /// The payment provider's own name for it, when it went through them.
    pub provider_reference: Option<String>,
}

/// What came in and went out on one day in Nigeria.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayFlow {
    pub day: time::Date,
    pub received: domain::shared::money::Money,
    pub to_wallets: domain::shared::money::Money,
    pub to_beneficiaries: domain::shared::money::Money,
}

pub trait Movements: Send + Sync {
    /// Only days with something on them, oldest first.
    fn daily(
        &self,
        user: domain::identity::UserId,
        from: time::Date,
        to: time::Date,
    ) -> impl Future<Output = Result<Vec<DayFlow>, Unavailable>> + Send;

    /// One of the user's, with its details.
    fn find(
        &self,
        user: domain::identity::UserId,
        id: domain::ledger::TransactionId,
    ) -> impl Future<Output = Result<Option<MovementDetail>, Unavailable>> + Send;

    /// The latest ones, newest first.
    fn list(
        &self,
        user: domain::identity::UserId,
    ) -> impl Future<Output = Result<Vec<Movement>, Unavailable>> + Send;

    /// All of them on these days in Nigeria, both included, oldest first. `None`: no limit
    /// on that side.
    fn statement(
        &self,
        user: domain::identity::UserId,
        from: Option<time::Date>,
        to: Option<time::Date>,
    ) -> impl Future<Output = Result<Vec<Movement>, Unavailable>> + Send;
}
