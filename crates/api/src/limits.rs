//! Refusing people who ask too often.

use std::{net::IpAddr, time::Duration};

use infrastructure::{
    lockout::{LockState, Lockout},
    rate_limit::{Attempt, RateLimiter},
};

use crate::error::ApiError;

/// At most `max` requests per `window`.
#[derive(Debug, Clone, Copy)]
pub struct Limit {
    pub max: u32,
    pub window: Duration,
}

/// Count one request, and refuse it if it's over the limit.
pub async fn enforce(
    limiter: &RateLimiter,
    action: &str,
    subject: &str,
    limit: Limit,
) -> Result<(), ApiError> {
    match limiter
        .hit(action, subject, limit.max, limit.window)
        .await
        .map_err(|err| ApiError::Unavailable(Box::new(err)))?
    {
        Attempt::Allowed => Ok(()),
        Attempt::Blocked { retry_after } => Err(ApiError::RateLimited { retry_after }),
    }
}

/// Wrong passwords count together wherever they're tried, or each place would bring
/// new tries.
pub const SIGN_IN: &str = "sign-in";

/// Refuse someone who's locked out. Ask before checking a password or code.
pub async fn check_lock(lockout: &Lockout, action: &str, subject: &str) -> Result<(), ApiError> {
    let state = lockout.check(action, subject).await;
    match state.map_err(|err| ApiError::Unavailable(Box::new(err)))? {
        LockState::Open => Ok(()),
        LockState::Locked { retry_after } => Err(ApiError::Locked { retry_after }),
    }
}

/// Count a wrong password or code. Returns the error to answer with.
pub async fn count_failure(lockout: &Lockout, action: &str, subject: &str) -> ApiError {
    match lockout.record_failure(action, subject).await {
        Ok(LockState::Open) => ApiError::IncorrectDetails,
        Ok(LockState::Locked { retry_after }) => ApiError::Locked { retry_after },
        Err(err) => ApiError::Unavailable(Box::new(err)),
    }
}

/// Start counting again, after a right password.
pub async fn forget_failures(
    lockout: &Lockout,
    action: &str,
    subject: &str,
) -> Result<(), ApiError> {
    let done = lockout.reset(action, subject).await;
    done.map_err(|err| ApiError::Unavailable(Box::new(err)))
}

/// Who to count a request against. One home gets a whole `/64` of IPv6 addresses, so
/// counting each of them would be no limit at all.
#[must_use]
pub fn network(ip: Option<IpAddr>) -> String {
    match ip {
        Some(IpAddr::V4(ip)) => ip.to_string(),
        Some(IpAddr::V6(ip)) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
        None => "unknown".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::network;

    fn of(ip: &str) -> String {
        network(Some(ip.parse().expect("address")))
    }

    #[test]
    fn one_home_counts_as_one() {
        assert_eq!(of("2001:db8:1:2::1"), of("2001:db8:1:2:ffff::9"));
        assert_ne!(of("2001:db8:1:2::1"), of("2001:db8:1:3::1"));
        assert_ne!(of("1.1.1.1"), of("1.1.1.2"));
    }
}
