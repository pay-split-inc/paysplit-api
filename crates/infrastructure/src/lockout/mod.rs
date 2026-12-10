//! Locks something, such as signing in to one account, after too many failures.
//! Each new lock lasts twice as long as the one before, up to a limit.

use std::time::Duration;

use ::redis::{RedisError, Script, aio::ConnectionManager};

use crate::redis::private_key;

#[derive(Debug, Clone)]
pub struct LockoutPolicy {
    /// This many failures within `window` start a lock.
    pub max_failures: u32,
    pub window: Duration,
    pub first_lock: Duration,
    pub longest_lock: Duration,
    /// Locks start again from `first_lock` after this long without a new one.
    pub memory: Duration,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct InvalidPolicy(&'static str);

impl LockoutPolicy {
    fn validate(&self) -> Result<(), InvalidPolicy> {
        if self.max_failures == 0 {
            return Err(InvalidPolicy("max failures must be at least 1"));
        }
        if self.window < Duration::from_secs(1) || self.first_lock < Duration::from_secs(1) {
            return Err(InvalidPolicy(
                "window and first lock must be at least 1 second",
            ));
        }
        if self.longest_lock < self.first_lock {
            return Err(InvalidPolicy("longest lock is shorter than the first"));
        }
        if self.memory <= self.longest_lock {
            // Or strikes would be forgotten during the lock, and locks would stop growing.
            return Err(InvalidPolicy("memory must be longer than the longest lock"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockState {
    Open,
    Locked { retry_after: Duration },
}

impl LockState {
    /// Redis answers with 0 or less when there's no lock.
    fn from_millis(remaining: i64) -> Self {
        match u64::try_from(remaining) {
            Ok(ms) if ms > 0 => Self::Locked {
                retry_after: Duration::from_millis(ms),
            },
            _ => Self::Open,
        }
    }
}

#[derive(Clone)]
pub struct Lockout {
    redis: ConnectionManager,
    policy: LockoutPolicy,
    record_failure: Script,
}

impl Lockout {
    pub fn new(redis: ConnectionManager, policy: LockoutPolicy) -> Result<Self, InvalidPolicy> {
        policy.validate()?;
        Ok(Self {
            redis,
            policy,
            record_failure: Script::new(include_str!("record_failure.lua")),
        })
    }

    /// Is `subject` locked out of `action`? Ask before checking a password or code.
    pub async fn check(&self, action: &str, subject: &str) -> Result<LockState, RedisError> {
        let remaining = ::redis::cmd("PTTL")
            .arg(Keys::new(action, subject).lock)
            .query_async(&mut self.redis.clone())
            .await?;
        Ok(LockState::from_millis(remaining))
    }

    /// Count one failure. The answer says whether it's now locked.
    pub async fn record_failure(
        &self,
        action: &str,
        subject: &str,
    ) -> Result<LockState, RedisError> {
        let keys = Keys::new(action, subject);
        let remaining = self
            .record_failure
            .key(keys.failures)
            .key(keys.lock)
            .key(keys.strikes)
            .arg(self.policy.max_failures)
            .arg(millis(self.policy.window))
            .arg(millis(self.policy.first_lock))
            .arg(millis(self.policy.longest_lock))
            .arg(millis(self.policy.memory))
            .invoke_async(&mut self.redis.clone())
            .await?;
        Ok(LockState::from_millis(remaining))
    }

    /// Forget past failures after a success. Doesn't lift a lock.
    pub async fn reset(&self, action: &str, subject: &str) -> Result<(), RedisError> {
        let keys = Keys::new(action, subject);
        self.delete(&[keys.failures, keys.strikes]).await
    }

    /// Lift a lock and forget the past. Only once the person has proved who they are
    /// some other way, such as a password reset.
    pub async fn unlock(&self, action: &str, subject: &str) -> Result<(), RedisError> {
        let keys = Keys::new(action, subject);
        self.delete(&[keys.failures, keys.lock, keys.strikes]).await
    }

    async fn delete(&self, keys: &[String]) -> Result<(), RedisError> {
        ::redis::cmd("DEL")
            .arg(keys)
            .query_async(&mut self.redis.clone())
            .await
    }
}

impl std::fmt::Debug for Lockout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lockout")
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

struct Keys {
    failures: String,
    lock: String,
    strikes: String,
}

impl Keys {
    fn new(action: &str, subject: &str) -> Self {
        let key = |kind: &str| private_key(&format!("lockout:{kind}"), action, subject);
        Self {
            failures: key("failures"),
            lock: key("lock"),
            strikes: key("strikes"),
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::{Duration, LockState, Lockout, LockoutPolicy};
    use crate::redis::{RedisSettings, connect, connect_for_tests};

    /// Locks on the second failure: for 1 second, then 2, then 3 at most.
    const POLICY: LockoutPolicy = LockoutPolicy {
        max_failures: 2,
        window: Duration::from_secs(60),
        first_lock: Duration::from_secs(1),
        longest_lock: Duration::from_secs(3),
        memory: Duration::from_secs(60),
    };

    fn lockout() -> Lockout {
        Lockout::new(connect_for_tests(), POLICY).expect("valid policy")
    }

    /// An account no other test, or earlier run, has used.
    fn new_account(name: &str) -> String {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        format!("test:{name}:{}", now.expect("clock").as_nanos())
    }

    /// Fail twice, and say how long that locked it for.
    async fn lock(lockout: &Lockout, account: &str) -> Duration {
        let first = lockout.record_failure("login", account).await;
        assert_eq!(first, Ok(LockState::Open));
        match lockout.record_failure("login", account).await {
            Ok(LockState::Locked { retry_after }) => retry_after,
            other => panic!("should be locked, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn each_lock_is_longer_up_to_the_limit() {
        let (lockout, account) = (lockout(), new_account("grows"));

        for seconds in [1, 2, 3, 3] {
            let length = lock(&lockout, &account).await;
            assert_eq!(length, Duration::from_secs(seconds));
            tokio::time::sleep(length + Duration::from_millis(50)).await;
            let state = lockout.check("login", &account).await;
            assert_eq!(state, Ok(LockState::Open));
        }
    }

    #[tokio::test]
    async fn locks_only_that_action_and_account() {
        let (lockout, account) = (lockout(), new_account("alone"));
        lock(&lockout, &account).await;

        let login = lockout.check("login", &account).await;
        assert!(matches!(login, Ok(LockState::Locked { .. })));
        let other_action = lockout.check("otp", &account).await;
        assert_eq!(other_action, Ok(LockState::Open));
        let other_account = lockout.check("login", &new_account("other")).await;
        assert_eq!(other_account, Ok(LockState::Open));
    }

    #[tokio::test]
    async fn failing_while_locked_does_not_extend_the_lock() {
        let (lockout, account) = (lockout(), new_account("no-extend"));
        let length = lock(&lockout, &account).await;

        tokio::time::sleep(Duration::from_millis(50)).await;
        let Ok(LockState::Locked { retry_after }) = lockout.record_failure("login", &account).await
        else {
            panic!("should still be locked");
        };
        assert!(retry_after < length);
    }

    #[tokio::test]
    async fn a_success_forgets_past_failures() {
        let (lockout, account) = (lockout(), new_account("reset"));

        for _ in 0..3 {
            let state = lockout.record_failure("login", &account).await;
            assert_eq!(state, Ok(LockState::Open));
            lockout.reset("login", &account).await.expect("reset");
        }
    }

    #[tokio::test]
    async fn unlocking_starts_again_from_the_first_lock() {
        let (lockout, account) = (lockout(), new_account("unlock"));
        lock(&lockout, &account).await;

        lockout.unlock("login", &account).await.expect("unlocked");

        let state = lockout.check("login", &account).await;
        assert_eq!(state, Ok(LockState::Open));
        let length = lock(&lockout, &account).await;
        assert_eq!(length, POLICY.first_lock);
    }

    #[tokio::test]
    async fn reports_an_error_when_redis_is_down() {
        let nothing_there = connect(&"redis://127.0.0.1:1".into(), &RedisSettings::FOR_TESTS);
        let lockout = Lockout::new(nothing_there.expect("valid URL"), POLICY).expect("valid");

        assert!(lockout.check("login", "any").await.is_err());
        assert!(lockout.record_failure("login", "any").await.is_err());
    }

    #[tokio::test]
    async fn refuses_settings_that_make_no_sense() {
        let bad = [
            LockoutPolicy {
                max_failures: 0,
                ..POLICY
            },
            LockoutPolicy {
                window: Duration::ZERO,
                ..POLICY
            },
            LockoutPolicy {
                longest_lock: Duration::ZERO,
                ..POLICY
            },
            LockoutPolicy {
                memory: POLICY.longest_lock,
                ..POLICY
            },
        ];
        for policy in bad {
            assert!(Lockout::new(connect_for_tests(), policy).is_err());
        }
    }
}
