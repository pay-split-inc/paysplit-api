//! Proving that an email address is yours, which switches the account on.

use domain::identity::{Email, UserId, UserStatus};
use secrecy::SecretString;

use super::{
    Caller,
    credentials::{Credentials, check_password},
    otp::{OtpPurpose, OtpStore},
    sign_up::{PasswordHash, PasswordHasher},
};
use crate::Unavailable;

pub trait Verifications: Credentials {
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
    // Checked first, so nobody without the password can use up the owner's code.
    let Some(user) = check_password(accounts, hasher, email, password).await? else {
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
