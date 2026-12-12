use std::sync::Arc;

use domain::destinations::{BankAccount, BankCode};

use crate::Unavailable;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bank {
    pub code: BankCode,
    pub name: String,
}

/// A bank account that exists.
#[derive(Debug, Clone)]
pub struct VerifiedAccount {
    pub account: BankAccount,
    pub bank_name: String,
    pub account_name: String,
}

pub trait BankDirectory: Send + Sync {
    /// Every bank money can be sent to, by name.
    fn banks(&self) -> impl Future<Output = Result<Arc<[Bank]>, Unavailable>> + Send;

    /// Who owns an account, or `None` if there's no such account.
    fn owner(
        &self,
        account: &BankAccount,
    ) -> impl Future<Output = Result<Option<String>, Unavailable>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum LookupError {
    #[error("no bank has that code")]
    UnknownBank,
    #[error("the bank has no such account")]
    NoSuchAccount,
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

pub async fn look_up(
    directory: &impl BankDirectory,
    account: BankAccount,
) -> Result<VerifiedAccount, LookupError> {
    let banks = directory.banks().await?;
    let bank = banks.iter().find(|bank| bank.code == account.bank);
    
    let bank = bank.ok_or(LookupError::UnknownBank)?;
    let owner = directory.owner(&account).await?;
    Ok(VerifiedAccount {
        account_name: owner.ok_or(LookupError::NoSuchAccount)?,
        bank_name: bank.name.clone(),
        account,
    })
}
