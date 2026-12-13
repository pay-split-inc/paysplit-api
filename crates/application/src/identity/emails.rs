//! Emails about an account. Each is sent later, so first check it's still wanted.

use std::time::Duration;

use domain::identity::{Email, UserId, UserStatus};
use secrecy::ExposeSecret;

use super::otp::{OtpPurpose, OtpStore};
use crate::{
    Unavailable,
    notifications::{EmailMessage, Mailer},
};

#[derive(Debug, Clone)]
pub struct Contact {
    pub email: Email,
    pub status: UserStatus,
}

pub trait Contacts: Send + Sync {
    fn find(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<Option<Contact>, Unavailable>> + Send;

    /// Add to the history that a code was sent.
    fn code_sent(
        &self,
        user: UserId,
        email: &Email,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

/// Make a code and email it. `lifetime` is how long the code works for.
pub async fn send_verification_code(
    contacts: &impl Contacts,
    otps: &impl OtpStore,
    mailer: &impl Mailer,
    user: UserId,
    lifetime: Duration,
) -> Result<(), Unavailable> {
    let Some(contact) = contacts.find(user).await? else {
        return Ok(());
    };
    if contact.status != UserStatus::Pending {
        return Ok(());
    }

    let code = otps.issue(OtpPurpose::VerifyEmail, user).await?;
    let html = format!(
        "<p>Your PaySplit code is:</p>\
         <p style=\"font-size:28px;letter-spacing:6px\"><strong>{}</strong></p>\
         <p>It works for {} minutes. Never share it: we'll never ask you for it.</p>\
         <p>If you didn't sign up for PaySplit, ignore this email.</p>",
        code.expose_secret(),
        lifetime.as_secs().div_ceil(60),
    );
    let message = EmailMessage {
        to: contact.email,
        subject: "Your PaySplit code",
        html: html.into(),
    };
    mailer.send(&message).await?;
    contacts.code_sent(user, &message.to).await
}

/// Tell the owner of an account that someone tried to sign up with their address.
pub async fn send_account_exists(
    contacts: &impl Contacts,
    mailer: &impl Mailer,
    user: UserId,
) -> Result<(), Unavailable> {
    let Some(contact) = contacts.find(user).await? else {
        return Ok(());
    };
    if contact.status != UserStatus::Active {
        return Ok(());
    }

    let html = "<p>Someone tried to sign up for PaySplit with this email address, but you \
                already have an account.</p>\
                <p>If it was you, sign in instead, or reset your password if you've \
                forgotten it. If it wasn't, you don't need to do anything.</p>";
    let message = EmailMessage {
        to: contact.email,
        subject: "You already have a PaySplit account",
        html: html.into(),
    };
    mailer.send(&message).await
}

/// Email a code for choosing a new password. Only an active account gets one.
pub async fn send_password_reset_code(
    contacts: &impl Contacts,
    otps: &impl OtpStore,
    mailer: &impl Mailer,
    user: UserId,
    lifetime: Duration,
) -> Result<(), Unavailable> {
    let Some(contact) = contacts.find(user).await? else {
        return Ok(());
    };
    if contact.status != UserStatus::Active {
        return Ok(());
    }

    let code = otps.issue(OtpPurpose::ResetPassword, user).await?;
    let html = format!(
        "<p>Your code for choosing a new PaySplit password is:</p>\
         <p style=\"font-size:28px;letter-spacing:6px\"><strong>{}</strong></p>\
         <p>It works for {} minutes. Never share it: we'll never ask you for it.</p>\
         <p>If you didn't ask for it, ignore this email: your password stays the same.</p>",
        code.expose_secret(),
        lifetime.as_secs().div_ceil(60),
    );
    let message = EmailMessage {
        to: contact.email,
        subject: "Reset your PaySplit password",
        html: html.into(),
    };
    mailer.send(&message).await
}
