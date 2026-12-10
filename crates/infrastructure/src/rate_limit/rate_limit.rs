//! Limits how often something may happen, e.g. 5 sign-in attempts a minute.
//! The counts live in Redis, so every copy of the API shares them.

use std::time::Duration;

use ::redis::{RedisError, Script, aio::ConnectionManager};

use crate::redis::private_key;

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
    #[must_use]
    pub fn new(redis: ConnectionManager) -> Self {
        Self {
            redis,
            script: Script::new(include_str!("rate_limit.lua")),
        }
    }

    /// Count one attempt at `action` by `subject`, allowing `limit` of them per `window`.
    pub async fn hit(
        &self,
        action: &str,
        subject: &str,
        limit: u32,
        window: Duration,
    ) -> Result<Attempt, RedisError> {
        let window_ms = u64::try_from(window.as_millis()).unwrap_or(u64::MAX);

        let (count, wait_ms): (u32, u64) = self
            .script
            .key(private_key("rate", action, subject))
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
    use crate::redis::{RedisSettings, connect, connect_for_tests};

    const MINUTE: Duration = Duration::from_secs(60);

    fn limiter() -> RateLimiter {
        RateLimiter::new(connect_for_tests())
    }

    /// A subject no other test, or earlier run, has used.
    fn new_key(name: &str) -> String {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        format!("test:{name}:{}", now.expect("clock").as_nanos())
    }

    #[tokio::test]
    async fn allows_up_to_the_limit_then_blocks() {
        let (limiter, key) = (limiter(), new_key("limit"));

        for _ in 0..3 {
            assert_eq!(
                limiter.hit("test", &key, 3, MINUTE).await,
                Ok(Attempt::Allowed)
            );
        }
        let Ok(Attempt::Blocked { retry_after }) = limiter.hit("test", &key, 3, MINUTE).await
        else {
            panic!("the fourth attempt should be blocked");
        };
        assert!(retry_after > Duration::from_secs(50) && retry_after <= MINUTE);
    }

    #[tokio::test]
    async fn allows_again_after_the_window() {
        let (limiter, key) = (limiter(), new_key("window"));
        let window = Duration::from_millis(100);

        assert_eq!(
            limiter.hit("test", &key, 1, window).await,
            Ok(Attempt::Allowed)
        );
        tokio::time::sleep(window * 2).await;
        assert_eq!(
            limiter.hit("test", &key, 1, window).await,
            Ok(Attempt::Allowed)
        );
    }

    #[tokio::test]
    async fn attempts_at_the_same_moment_cannot_slip_through() {
        let (limiter, key) = (limiter(), new_key("race"));

        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..20 {
            let (limiter, key) = (limiter.clone(), key.clone());
            tasks.spawn(async move { limiter.hit("test", &key, 5, MINUTE).await });
        }
        let results = tasks.join_all().await;

        let allowed = results.iter().filter(|r| **r == Ok(Attempt::Allowed));
        assert_eq!(allowed.count(), 5);
    }

    #[tokio::test]
    async fn reports_an_error_when_redis_is_down() {
        let nothing_there =
            connect(&"redis://127.0.0.1:1".into(), &RedisSettings::FOR_TESTS).expect("valid URL");
        let limiter = RateLimiter::new(nothing_there);

        assert!(limiter.hit("test", "any", 1, MINUTE).await.is_err());
    }
}
