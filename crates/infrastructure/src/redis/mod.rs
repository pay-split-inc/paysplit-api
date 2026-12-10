//! The Redis connection, and everything we keep in Redis.

use std::time::Duration;

// `::redis` is the crate; plain `redis` would look like this module.
use ::redis::{Client, RedisError, aio::ConnectionManagerConfig};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};

pub use ::redis::aio::ConnectionManager;

#[derive(Debug, Clone)]
pub struct RedisSettings {
    pub connect_timeout: Duration,
    pub response_timeout: Duration,
    pub retries: usize,
}

/// Prepare the one connection the whole app shares. Cloning it is cheap: every
/// clone uses the same connection, and it reconnects by itself.
///
/// It's lazy, so the API can start while Redis is down.
pub fn connect(
    url: &SecretString,
    settings: &RedisSettings,
) -> Result<ConnectionManager, RedisError> {
    let config = ConnectionManagerConfig::new()
        .set_connection_timeout(Some(settings.connect_timeout))
        .set_response_timeout(Some(settings.response_timeout))
        .set_number_of_retries(settings.retries);

    Client::open(url.expose_secret())?.get_connection_manager_lazy(config)
}

/// A key about one person, such as `lockout:login:<hash>`. The hash keeps emails and
/// addresses from being readable in Redis.
pub(crate) fn private_key(prefix: &str, action: &str, subject: &str) -> String {
    format!("{prefix}:{action}:{}", hex::encode(Sha256::digest(subject)))
}

/// Redis counts time in milliseconds.
pub(crate) fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
impl RedisSettings {
    pub(crate) const FOR_TESTS: Self = Self {
        connect_timeout: Duration::from_secs(2),
        response_timeout: Duration::from_secs(2),
        retries: 1,
    };
}

#[cfg(test)]
pub(crate) fn connect_for_tests() -> ConnectionManager {
    let url =
        std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6381".to_owned());
    connect(&url.into(), &RedisSettings::FOR_TESTS).expect("valid URL")
}

#[cfg(test)]
mod tests {
    use super::private_key;

    #[test]
    fn keys_hide_the_person_but_stay_the_same() {
        let key = private_key("rate", "login", "ada@x.com");

        assert!(key.starts_with("rate:login:") && !key.contains("ada"));
        assert_eq!(key, private_key("rate", "login", "ada@x.com"));
        assert_ne!(key, private_key("rate", "login", "obi@x.com"));
    }
}
