//! One-time codes, emailed to people to prove an address is theirs.

use std::time::Duration;

use domain::identity::UserId;
use secrecy::SecretString;

use crate::Unavailable;

/// A code for one purpose never works for another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtpPurpose {
    VerifyEmail,
    ResetPassword,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendPermission {
    Granted,
    Wait(Duration),
}

/// A code has few tries, but a new code brings new ones. So whoever calls `verify`
/// must also count wrong codes towards a lockout.
pub trait OtpStore: Send + Sync {
    /// Ask before sending a code. Yes starts the wait before the next one.
    fn ask_to_send(
        &self,
        purpose: OtpPurpose,
        user: UserId,
    ) -> impl Future<Output = Result<SendPermission, Unavailable>> + Send;

    /// Make a code. Any earlier one stops working.
    fn issue(
        &self,
        purpose: OtpPurpose,
        user: UserId,
    ) -> impl Future<Output = Result<SecretString, Unavailable>> + Send;

    /// Is this the right code? A right one is used up.
    fn verify(
        &self,
        purpose: OtpPurpose,
        user: UserId,
        code: &str,
    ) -> impl Future<Output = Result<bool, Unavailable>> + Send;
}
