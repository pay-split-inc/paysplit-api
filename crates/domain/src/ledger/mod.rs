//! Double-entry bookkeeping: every movement of money has debits and credits that match.

mod posting;
mod reference;

pub use posting::{Entry, Posting, PostingError, Side, TransactionKind, UnknownTransactionKind};
pub use reference::{InvalidReference, Reference};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransactionId(pub Uuid);

/// Where a user's money can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountKind {
    /// In their salary account.
    Salary,
    Wallet,
    /// On its way to a beneficiary.
    Payout,
}

impl AccountKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Salary => "salary",
            Self::Wallet => "wallet",
            Self::Payout => "payout",
        }
    }
}
