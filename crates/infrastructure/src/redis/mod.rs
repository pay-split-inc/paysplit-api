//! The Redis connection, and everything we keep in Redis.

mod rate_limit;

use std::time::Duration;

// `::redis` is the crate; plain `redis` would look like this module.
use ::redis::{Client, RedisError, aio::ConnectionManagerConfig};
use secrecy::{ExposeSecret, SecretString};

pub use ::redis::aio::ConnectionManager;
pub use rate_limit::{Attempt, RateLimiter};

/// Prepare the one connection the whole app shares. Cloning it is cheap: every
/// clone uses the same connection, and it reconnects by itself.
///
/// It's lazy, so the API can start while Redis is down.
pub fn connect(url: &SecretString) -> Result<ConnectionManager, RedisError> {
    let config = ConnectionManagerConfig::new()
        .set_connection_timeout(Some(Duration::from_secs(2)))
        .set_response_timeout(Some(Duration::from_secs(2)))
        .set_number_of_retries(1);

    Client::open(url.expose_secret())?.get_connection_manager_lazy(config)
}
