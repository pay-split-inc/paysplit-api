//! Refusing people who ask too often.

use std::{net::IpAddr, time::Duration};

use infrastructure::rate_limit::{Attempt, RateLimiter};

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
