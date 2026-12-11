//! Proving that an email address is yours, which switches the account on.

use domain::identity::{Email, UserId, UserStatus};
use secrecy::SecretString;

use super::{
    Caller,
    otp::{OtpPurpose, OtpStore},
    sign_up::{PasswordHash, PasswordHasher},
};
use crate::Unavailable;

#[derive(Debug, Clone)]
pub struct Registered {
    pub id: UserId,
    pub status: UserStatus,
    pub password: PasswordHash,
}

pub trait Verifications: Send + Sync {
    fn find(
        &self,
        email: &Email,
    ) -> impl Future<Output = Result<Option<Registered>, Unavailable>> + Send;

    /// Make a pending user active. No, if they've stopped being pending, or their
    /// password is no longer `password`: someone may have just signed up again.
    fn activate(
        &self,
        user: UserId,
        email: &Email,
        password: &PasswordHash,
        caller: &Caller,
    ) -> impl Future<Output = Result<bool, Unavailable>> + Send;

    /// Have a new code emailed, if a pending user has this address.
    fn resend_code(&self, email: &Email) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

/// Are the password and code both right? If so, the account is now active.
///
/// Whoever calls this must count every `false` towards a lockout, and must not say
/// what was wrong. The password is asked for because of what `sign_up` explains.
pub async fn verify_email(
    accounts: &impl Verifications,
    hasher: &impl PasswordHasher,
    otps: &impl OtpStore,
    email: &Email,
    password: &SecretString,
    code: &str,
    caller: &Caller,
) -> Result<bool, Unavailable> {
    let user = accounts.find(email).await?;
    let hash = user.as_ref().map(|user| &user.password);
    // Checked first, so nobody without the password can use up the owner's code.
    let matches = hasher.matches(password, hash).await?;
    let Some(user) = user.filter(|_| matches) else {
        return Ok(false);
    };

    match user.status {
        // They got here already, and perhaps didn't see our answer.
        UserStatus::Active => Ok(true),
        UserStatus::Suspended => Ok(false),
        UserStatus::Pending => {
            let purpose = OtpPurpose::VerifyEmail;
            if !otps.verify(purpose, user.id, code).await? {
                return Ok(false);
            }
            let password = &user.password;
            accounts.activate(user.id, email, password, caller).await
        }
    }
}
