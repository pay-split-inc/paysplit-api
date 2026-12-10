//! Limits how often something may happen, e.g. 5 sign-in attempts a minute.
//! The counts live in Redis, so every copy of the API shares them.

use std::time::Duration;

use redis::{
    Client, RedisError, Script,
    aio::{ConnectionManager, ConnectionManagerConfig},
};
use secrecy::{ExposeSecret, SecretString};

#[derive(Clone)]
pub struct RateLimiter {
    redis: ConnectionManager,
    script: Script,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    Allowed,
    Blocked { retry_after: Duration },
}

impl RateLimiter {
    /// Prepare the connection. It's lazy, so the API can start while Redis is down.
    pub fn new(url: &SecretString) -> Result<Self, RedisError> {
        let config = ConnectionManagerConfig::new()
            .set_connection_timeout(Some(Duration::from_secs(2)))
            .set_response_timeout(Some(Duration::from_secs(2)))
            .set_number_of_retries(1);

        Ok(Self {
            redis: Client::open(url.expose_secret())?.get_connection_manager_lazy(config)?,
            script: Script::new(include_str!("hit.lua")),
        })
    }

    /// Count one attempt at `key`, allowing `limit` of them per `window`.
    pub async fn hit(
        &self,
        key: &str,
        limit: u32,
        window: Duration,
    ) -> Result<Attempt, RedisError> {
        let window_ms = u64::try_from(window.as_millis()).unwrap_or(u64::MAX);
        let (count, wait_ms): (u32, u64) = self
            .script
            .key(format!("rate:{key}"))
            .arg(window_ms)
            .invoke_async(&mut self.redis.clone()) // cheap: clones share one connection
            .await?;

        if count <= limit {
            return Ok(Attempt::Allowed);
        }
        Ok(Attempt::Blocked {
            retry_after: Duration::from_millis(wait_ms),
        })
    }
}

impl std::fmt::Debug for RateLimiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RateLimiter")
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::{Attempt, Duration, RateLimiter};

    const MINUTE: Duration = Duration::from_secs(60);

    fn limiter() -> RateLimiter {
        let url =
            std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6381".to_owned());
        RateLimiter::new(&url.into()).expect("valid URL")
    }

    /// A key no other test, or earlier run, has used.
    fn new_key(name: &str) -> String {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        format!("test:{name}:{}", now.expect("clock").as_nanos())
    }

    #[tokio::test]
    async fn allows_up_to_the_limit_then_blocks() {
        let (limiter, key) = (limiter(), new_key("limit"));

        for _ in 0..3 {
            assert_eq!(limiter.hit(&key, 3, MINUTE).await, Ok(Attempt::Allowed));
        }
        let Ok(Attempt::Blocked { retry_after }) = limiter.hit(&key, 3, MINUTE).await else {
            panic!("the fourth attempt should be blocked");
        };
        assert!(retry_after > Duration::from_secs(50) && retry_after <= MINUTE);
    }

    #[tokio::test]
    async fn allows_again_after_the_window() {
        let (limiter, key) = (limiter(), new_key("window"));
        let window = Duration::from_millis(100);

        assert_eq!(limiter.hit(&key, 1, window).await, Ok(Attempt::Allowed));
        tokio::time::sleep(window * 2).await;
        assert_eq!(limiter.hit(&key, 1, window).await, Ok(Attempt::Allowed));
    }

    #[tokio::test]
    async fn attempts_at_the_same_moment_cannot_slip_through() {
        let (limiter, key) = (limiter(), new_key("race"));

        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..20 {
            let (limiter, key) = (limiter.clone(), key.clone());
            tasks.spawn(async move { limiter.hit(&key, 5, MINUTE).await });
        }
        let results = tasks.join_all().await;

        let allowed = results.iter().filter(|r| **r == Ok(Attempt::Allowed));
        assert_eq!(allowed.count(), 5);
    }

    #[tokio::test]
    async fn reports_an_error_when_redis_is_down() {
        let limiter = RateLimiter::new(&"redis://127.0.0.1:1".into()).expect("valid URL");
        assert!(limiter.hit("any", 1, MINUTE).await.is_err());
    }
}
