//! Creating an account.

use domain::identity::{Email, NewPassword, PersonName};
use secrecy::SecretString;

use super::Caller;
use crate::Unavailable;

#[derive(Debug, Clone)]
pub struct NewAccount {
    pub email: Email,
    pub first_name: PersonName,
    pub last_name: PersonName,
}

#[derive(Debug, Clone)]
pub struct PasswordHash(pub SecretString);

pub trait PasswordHasher: Send + Sync {
    fn hash(
        &self,
        password: &NewPassword,
    ) -> impl Future<Output = Result<PasswordHash, Unavailable>> + Send;

    /// Does `password` match? Takes as long when there's no hash to compare it with, so
    /// the time taken doesn't reveal which emails have accounts.
    fn matches(
        &self,
        password: &SecretString,
        hash: Option<&PasswordHash>,
    ) -> impl Future<Output = Result<bool, Unavailable>> + Send;
}

pub trait Accounts: Send + Sync {
    /// Save the account and have a code emailed to it, both or neither.
    ///
    /// - Signed up before but never verified: the newest details win.
    /// - Already verified: nothing changes, and its owner is told by email.
    fn register(
        &self,
        account: &NewAccount,
        password: &PasswordHash,
        caller: &Caller,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

/// Sign someone up. Success only ever means "check your email": the answer mustn't
/// reveal whether the address already has an account.
///
/// Anyone can sign up again with an unverified address and so replace its password.
/// That's why verifying must ask for the password as well as the code: otherwise the
/// owner's code could switch on an account with a stranger's password.
pub async fn sign_up(
    accounts: &impl Accounts,
    hasher: &impl PasswordHasher,
    account: &NewAccount,
    password: &NewPassword,
    caller: &Caller,
) -> Result<(), Unavailable> {
    // Always hash, so an address that has an account doesn't answer faster.
    let hash = hasher.hash(password).await?;
    accounts.register(account, &hash, caller).await
}
