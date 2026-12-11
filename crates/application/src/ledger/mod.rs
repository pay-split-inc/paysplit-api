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
