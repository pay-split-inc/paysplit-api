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

pub trait Movements: Send + Sync {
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
