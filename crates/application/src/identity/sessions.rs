//! Signing in, staying signed in, and signing out.

use domain::identity::{Email, SessionId, UserId, UserStatus};
use secrecy::SecretString;

use super::{
    Caller,
    credentials::{Credentials, check_password},
    sign_up::PasswordHasher,
};
use crate::Unavailable;

/// Someone who's signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub user: UserId,
    pub session: SessionId,
}

/// Why someone wasn't let in, for the history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Incorrect,
    Pending,
    Suspended,
    LockedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    LoggedOut,
    /// An old refresh token came back, so someone may have stolen it.
    TokenReused,
}

pub trait Sessions: Send + Sync {
    /// Start a session, unless the user has just stopped being active.
    fn start(
        &self,
        user: UserId,
        email: &Email,
        caller: &Caller,
    ) -> impl Future<Output = Result<Option<SessionId>, Unavailable>> + Send;

    /// Keep a session going. Returns whose it is, or nothing if it's over or its user
    /// isn't active.
    fn extend(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<Option<UserId>, Unavailable>> + Send;

    /// End a session. Does nothing if it's already over.
    fn end(
        &self,
        session: SessionId,
        reason: EndReason,
        caller: &Caller,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;

    /// Is the session still going, and its user active? Asked on every request, so that
    /// logging out or being suspended takes effect at once.
    fn is_live(&self, identity: Identity)
    -> impl Future<Output = Result<bool, Unavailable>> + Send;

    /// Add to the history that someone wasn't let in.
    fn refused(
        &self,
        email: &Email,
        refusal: Refusal,
        caller: &Caller,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

#[derive(Debug)]
pub enum Rotation {
    Renewed {
        session: SessionId,
        token: SecretString,
    },
    /// It expired, or was never ours.
    Unknown,
    /// It was replaced a while ago, or is made up.
    Reused { session: SessionId },
}

/// The long-lived tokens that get someone a new access token.
pub trait RefreshTokens: Send + Sync {
    /// Make a session's first token.
    fn issue(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<SecretString, Unavailable>> + Send;

    /// Replace a token with a new one.
    fn rotate(
        &self,
        token: &SecretString,
    ) -> impl Future<Output = Result<Rotation, Unavailable>> + Send;

    fn revoke(&self, session: SessionId) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

#[derive(Debug)]
pub struct Tokens {
    pub identity: Identity,
    pub refresh: SecretString,
}

/// Whoever calls this must count every `Incorrect` towards a lockout.
pub async fn log_in(
    credentials: &impl Credentials,
    hasher: &impl PasswordHasher,
    sessions: &impl Sessions,
    tokens: &impl RefreshTokens,
    email: &Email,
    password: &SecretString,
    caller: &Caller,
) -> Result<Result<Tokens, Refusal>, Unavailable> {
    let user = check_password(credentials, hasher, email, password).await?;
    // Only someone with the right password may hear about the account's status.
    let refusal = match &user {
        None => Refusal::Incorrect,
        Some(user) => match user.status {
            UserStatus::Pending => Refusal::Pending,
            UserStatus::Suspended => Refusal::Suspended,
            UserStatus::Active => {
                let user = user.id;
                match sessions.start(user, email, caller).await? {
                    Some(session) => {
                        let identity = Identity { user, session };
                        let refresh = tokens.issue(session).await?;
                        return Ok(Ok(Tokens { identity, refresh }));
                    }
                    None => Refusal::Suspended,
                }
            }
        },
    };
    sessions.refused(email, refusal, caller).await?;
    Ok(Err(refusal))
}

/// Swap a refresh token for a new one. Nothing means they must log in again.
pub async fn refresh(
    sessions: &impl Sessions,
    tokens: &impl RefreshTokens,
    token: &SecretString,
    caller: &Caller,
) -> Result<Option<Tokens>, Unavailable> {
    match tokens.rotate(token).await? {
        Rotation::Unknown => Ok(None),
        Rotation::Reused { session } => {
            // We can't tell the thief from the owner, so both are signed out.
            let reason = EndReason::TokenReused;
            end(sessions, tokens, session, reason, caller).await?;
            Ok(None)
        }
        Rotation::Renewed { session, token } => {
            let Some(user) = sessions.extend(session).await? else {
                tokens.revoke(session).await?;
                return Ok(None);
            };
            Ok(Some(Tokens {
                identity: Identity { user, session },
                refresh: token,
            }))
        }
    }
}

pub async fn log_out(
    sessions: &impl Sessions,
    tokens: &impl RefreshTokens,
    session: SessionId,
    caller: &Caller,
) -> Result<(), Unavailable> {
    end(sessions, tokens, session, EndReason::LoggedOut, caller).await
}

async fn end(
    sessions: &impl Sessions,
    tokens: &impl RefreshTokens,
    session: SessionId,
    reason: EndReason,
    caller: &Caller,
) -> Result<(), Unavailable> {
    // This one first: on its own it's enough to stop every token working.
    sessions.end(session, reason, caller).await?;
    tokens.revoke(session).await
}
