//! Choosing a new password with a code emailed to the account's address.

use domain::identity::{Email, NewPassword, UserId};

use super::{
    Caller,
    otp::{OtpPurpose, OtpStore},
    sign_up::{PasswordHash, PasswordHasher},
};
use crate::Unavailable;

pub trait PasswordResets: Send + Sync {
    /// Have a code emailed, if an active user has this address. Nothing says whether one
    /// does.
    fn request(
        &self,
        email: &Email,
        caller: &Caller,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;

    /// The active user with this address.
    fn active_user(
        &self,
        email: &Email,
    ) -> impl Future<Output = Result<Option<UserId>, Unavailable>> + Send;

    /// Save the new password and end every session, so anyone signed in with the old one
    /// is signed out. Both or neither.
    fn reset(
        &self,
        user: UserId,
        email: &Email,
        password: &PasswordHash,
        caller: &Caller,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

/// Is the code right for this address? If so, the password is now `password`.
///
/// Whoever calls this must count every `false` towards a lockout, and must not say
/// whether the address has an account.
pub async fn reset_password(
    resets: &impl PasswordResets,
    hasher: &impl PasswordHasher,
    otps: &impl OtpStore,
    email: &Email,
    code: &str,
    password: &NewPassword,
    caller: &Caller,
) -> Result<bool, Unavailable> {
    let Some(user) = resets.active_user(email).await? else {
        return Ok(false);
    };
    if !otps.verify(OtpPurpose::ResetPassword, user, code).await? {
        return Ok(false);
    }
    let hash = hasher.hash(password).await?;
    resets.reset(user, email, &hash, caller).await?;
    Ok(true)
}
