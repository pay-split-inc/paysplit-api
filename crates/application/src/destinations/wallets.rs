use domain::{
    destinations::{WalletCategory, WalletDescription, WalletId, WalletName},
    identity::UserId,
    ledger::TransactionId,
    shared::{amount::Amount, money::Money},
};
use time::OffsetDateTime;

use crate::Unavailable;

/// What its owner may change.
#[derive(Debug, Clone)]
pub struct WalletDetails {
    pub name: WalletName,
    pub category: WalletCategory,
    pub target: Option<Amount>,
    pub description: Option<WalletDescription>,
}

#[derive(Debug, Clone)]
pub struct Wallet {
    pub id: WalletId,
    pub details: WalletDetails,
    pub balance: Money,
    pub created_at: OffsetDateTime,
}

/// A wallet, and what has gone in and out of it.
#[derive(Debug, Clone)]
pub struct WalletHistory {
    pub wallet: Wallet,
    pub total_in: Money,
    pub total_out: Money,
    /// Newest first, and only the newest few.
    pub recent: Vec<WalletMovement>,
}

#[derive(Debug, Clone, Copy)]
pub struct WalletMovement {
    pub transaction: TransactionId,
    pub direction: Direction,
    pub amount: Money,
    pub at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    In,
    Out,
}

#[derive(Debug, thiserror::Error)]
pub enum WalletError {
    /// It doesn't exist, was removed, or is someone else's.
    #[error("no such wallet")]
    NotFound,
    #[error("another of the user's wallets has that name")]
    NameTaken,
    #[error("the user has as many wallets as they may")]
    TooMany,
    #[error("the wallet has money in it")]
    NotEmpty,
    #[error("a split rule sends money to the wallet")]
    HasRule,
    #[error("the wallet has less money than that")]
    NotEnough,
    /// The same request id was sent before with a different amount or wallet.
    #[error("the request id was already used for something else")]
    RequestReused,
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

pub trait Wallets: Send + Sync {
    fn create(
        &self,
        user: UserId,
        details: &WalletDetails,
    ) -> impl Future<Output = Result<Wallet, WalletError>> + Send;

    /// Oldest first.
    fn list(&self, user: UserId) -> impl Future<Output = Result<Vec<Wallet>, Unavailable>> + Send;

    fn find(
        &self,
        user: UserId,
        wallet: WalletId,
    ) -> impl Future<Output = Result<WalletHistory, WalletError>> + Send;

    fn update(
        &self,
        user: UserId,
        wallet: WalletId,
        details: &WalletDetails,
    ) -> impl Future<Output = Result<Wallet, WalletError>> + Send;

    fn remove(
        &self,
        user: UserId,
        wallet: WalletId,
    ) -> impl Future<Output = Result<(), WalletError>> + Send;

    /// Move `amount` back to the salary account. The same `request` moves it only once, so a
    /// retry or a double click is harmless.
    fn withdraw(
        &self,
        user: UserId,
        wallet: WalletId,
        amount: Amount,
        request: uuid::Uuid,
    ) -> impl Future<Output = Result<Wallet, WalletError>> + Send;
}
