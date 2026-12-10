//! One-time codes, kept in Redis until they expire. Only a hash is stored.

use std::time::Duration;

use ::redis::{RedisError, Script, aio::ConnectionManager};
use application::{
    Unavailable,
    identity::otp::{OtpPurpose, OtpStore, SendPermission},
};
use domain::identity::UserId;
use hmac::{Hmac, KeyInit, Mac};
use secrecy::{ExposeSecret, SecretString};
use sha2::Sha256;

use crate::{
    rate_limit::{Attempt, RateLimiter},
    redis::{millis, private_key},
};

#[derive(Debug, Clone)]
pub struct OtpSettings {
    /// Mixed into each hash. There are only a million codes, so without it anyone who
    /// saw a hash could find its code by trying them all.
    pub secret: SecretString,
    pub lifetime: Duration,
    pub max_tries: u32,
    /// The wait between sending one code and the next.
    pub resend_after: Duration,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct InvalidSettings(&'static str);

impl OtpSettings {
    fn validate(&self) -> Result<(), InvalidSettings> {
        let second = Duration::from_secs(1);
        if self.secret.expose_secret().len() < 32 {
            return Err(InvalidSettings("secret must be at least 32 characters"));
        }
        if self.max_tries == 0 {
            return Err(InvalidSettings("max tries must be at least 1"));
        }
        if self.lifetime < second || self.resend_after < second {
            return Err(InvalidSettings(
                "lifetime and resend after must be at least 1 second",
            ));
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct RedisOtpStore {
    redis: ConnectionManager,
    limiter: RateLimiter,
    settings: OtpSettings,
    verify: Script,
}

impl RedisOtpStore {
    pub fn new(redis: ConnectionManager, settings: OtpSettings) -> Result<Self, InvalidSettings> {
        settings.validate()?;
        Ok(Self {
            limiter: RateLimiter::new(redis.clone()),
            redis,
            settings,
            verify: Script::new(include_str!("verify.lua")),
        })
    }

    fn hash(&self, purpose: OtpPurpose, user: UserId, code: &str) -> String {
        let secret = self.settings.secret.expose_secret().as_bytes();
        let mut mac =
            Hmac::<Sha256>::new_from_slice(secret).expect("HMAC takes a key of any length");
        mac.update(format!("{}:{}:{code}", name(purpose), user.0).as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }
}

impl OtpStore for RedisOtpStore {
    async fn ask_to_send(
        &self,
        purpose: OtpPurpose,
        user: UserId,
    ) -> Result<SendPermission, Unavailable> {
        let action = format!("otp-send:{}", name(purpose));
        let attempt = self
            .limiter
            .hit(&action, &user.0.to_string(), 1, self.settings.resend_after)
            .await
            .map_err(Unavailable::new)?;

        Ok(match attempt {
            Attempt::Allowed => SendPermission::Granted,
            Attempt::Blocked { retry_after } => SendPermission::Wait(retry_after),
        })
    }

    async fn issue(&self, purpose: OtpPurpose, user: UserId) -> Result<SecretString, Unavailable> {
        let code = format!("{:06}", rand::random_range(0..1_000_000));

        let saved: Result<(), RedisError> = ::redis::pipe()
            .atomic()
            .hset(key(purpose, user), "hash", self.hash(purpose, user, &code))
            .ignore()
            .hset(key(purpose, user), "tries_left", self.settings.max_tries)
            .ignore()
            .cmd("PEXPIRE")
            .arg(key(purpose, user))
            .arg(millis(self.settings.lifetime))
            .ignore()
            .query_async(&mut self.redis.clone())
            .await;

        saved.map_err(Unavailable::new)?;
        Ok(code.into())
    }

    async fn verify(
        &self,
        purpose: OtpPurpose,
        user: UserId,
        code: &str,
    ) -> Result<bool, Unavailable> {
        self.verify
            .key(key(purpose, user))
            .arg(self.hash(purpose, user, code))
            .invoke_async(&mut self.redis.clone())
            .await
            .map_err(Unavailable::new)
    }
}

impl std::fmt::Debug for RedisOtpStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisOtpStore")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

fn key(purpose: OtpPurpose, user: UserId) -> String {
    private_key("otp", name(purpose), &user.0.to_string())
}

fn name(purpose: OtpPurpose) -> &'static str {
    match purpose {
        OtpPurpose::VerifyEmail => "verify-email",
        OtpPurpose::ResetPassword => "reset-password",
    }
}

#[cfg(test)]
mod tests {
    use secrecy::ExposeSecret;
    use uuid::Uuid;

    use super::{
        Duration,
        OtpPurpose::{ResetPassword, VerifyEmail},
        OtpSettings, OtpStore, RedisOtpStore, SendPermission, UserId, key,
    };
    use crate::redis::{RedisSettings, connect, connect_for_tests};

    fn settings() -> OtpSettings {
        OtpSettings {
            secret: "a test secret of thirty-two chars!!".into(),
            lifetime: Duration::from_mins(10),
            max_tries: 3,
            resend_after: Duration::from_mins(1),
        }
    }

    fn store(settings: OtpSettings) -> RedisOtpStore {
        RedisOtpStore::new(connect_for_tests(), settings).expect("valid settings")
    }

    fn new_user() -> UserId {
        UserId(Uuid::new_v4())
    }

    /// Six digits, but not these ones.
    fn wrong(code: &str) -> &'static str {
        if code == "000000" { "111111" } else { "000000" }
    }

    #[tokio::test]
    async fn a_code_is_six_digits_and_works_once() {
        let (otps, user) = (store(settings()), new_user());
        let code = otps.issue(VerifyEmail, user).await.expect("issued");
        let code = code.expose_secret();

        assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
        assert!(otps.verify(VerifyEmail, user, code).await.expect("checked"));
        assert!(!otps.verify(VerifyEmail, user, code).await.expect("checked"));
    }

    #[tokio::test]
    async fn using_a_code_many_times_at_once_works_once() {
        let (otps, user) = (store(settings()), new_user());
        let code = otps.issue(VerifyEmail, user).await.expect("issued");

        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..20 {
            let (otps, code) = (otps.clone(), code.clone());
            tasks.spawn(async move { otps.verify(VerifyEmail, user, code.expose_secret()).await });
        }
        let right = tasks.join_all().await.into_iter();

        assert_eq!(right.filter(|r| matches!(r, Ok(true))).count(), 1);
    }

    #[tokio::test]
    async fn too_many_wrong_tries_kill_the_code() {
        let (otps, user) = (store(settings()), new_user());

        for (wrong_tries, still_works) in [(2, true), (3, false)] {
            let code = otps.issue(VerifyEmail, user).await.expect("issued");
            let code = code.expose_secret();
            for _ in 0..wrong_tries {
                let right = otps.verify(VerifyEmail, user, wrong(code)).await;
                assert!(!right.expect("checked"));
            }
            let right = otps.verify(VerifyEmail, user, code).await;
            assert_eq!(right.expect("checked"), still_works);
        }
    }

    #[tokio::test]
    async fn a_new_code_replaces_the_old_one() {
        let (otps, user) = (store(settings()), new_user());
        let old = otps.issue(VerifyEmail, user).await.expect("issued");
        let mut new = otps.issue(VerifyEmail, user).await.expect("issued");
        while new.expose_secret() == old.expose_secret() {
            new = otps.issue(VerifyEmail, user).await.expect("issued");
        }

        let old_works = otps.verify(VerifyEmail, user, old.expose_secret()).await;
        assert!(!old_works.expect("checked"));
        let new_works = otps.verify(VerifyEmail, user, new.expose_secret()).await;
        assert!(new_works.expect("checked"));
    }

    #[tokio::test]
    async fn a_code_works_only_for_its_user_and_purpose() {
        let (otps, user) = (store(settings()), new_user());
        let code = otps.issue(VerifyEmail, user).await.expect("issued");
        let code = code.expose_secret();

        let other_user = otps.verify(VerifyEmail, new_user(), code).await;
        assert!(!other_user.expect("checked"));
        let other_purpose = otps.verify(ResetPassword, user, code).await;
        assert!(!other_purpose.expect("checked"));
    }

    #[tokio::test]
    async fn a_code_expires() {
        let lifetime = Duration::from_secs(1);
        let (otps, user) = (
            store(OtpSettings {
                lifetime,
                ..settings()
            }),
            new_user(),
        );
        let code = otps.issue(VerifyEmail, user).await.expect("issued");

        tokio::time::sleep(lifetime + Duration::from_millis(50)).await;

        let right = otps.verify(VerifyEmail, user, code.expose_secret()).await;
        assert!(!right.expect("checked"));
    }

    #[tokio::test]
    async fn sending_again_has_to_wait() {
        let resend_after = Duration::from_secs(1);
        let (otps, user) = (
            store(OtpSettings {
                resend_after,
                ..settings()
            }),
            new_user(),
        );
        let ask = || otps.ask_to_send(VerifyEmail, user);

        assert_eq!(ask().await.expect("asked"), SendPermission::Granted);
        assert!(matches!(ask().await, Ok(SendPermission::Wait(_))));
        tokio::time::sleep(resend_after + Duration::from_millis(50)).await;
        assert_eq!(ask().await.expect("asked"), SendPermission::Granted);
    }

    #[tokio::test]
    async fn redis_never_holds_the_code_itself() {
        let (otps, user) = (store(settings()), new_user());
        let code = otps.issue(VerifyEmail, user).await.expect("issued");

        let hash: String = ::redis::cmd("HGET")
            .arg(key(VerifyEmail, user))
            .arg("hash")
            .query_async(&mut connect_for_tests())
            .await
            .expect("stored");
        assert_eq!(hash.len(), 64);
        assert_ne!(hash, code.expose_secret());

        let secret = "another secret of thirty-two chars!".into();
        let other = store(OtpSettings {
            secret,
            ..settings()
        });
        let right = other.verify(VerifyEmail, user, code.expose_secret()).await;
        assert!(!right.expect("checked"));
    }

    #[tokio::test]
    async fn reports_an_error_when_redis_is_down() {
        let nothing_there = connect(&"redis://127.0.0.1:1".into(), &RedisSettings::FOR_TESTS);
        let otps = RedisOtpStore::new(nothing_there.expect("valid URL"), settings());
        let (otps, user) = (otps.expect("valid settings"), new_user());

        assert!(otps.ask_to_send(VerifyEmail, user).await.is_err());
        assert!(otps.issue(VerifyEmail, user).await.is_err());
        assert!(otps.verify(VerifyEmail, user, "123456").await.is_err());
    }

    #[tokio::test]
    async fn refuses_settings_that_make_no_sense() {
        let bad = [
            OtpSettings {
                secret: "short".into(),
                ..settings()
            },
            OtpSettings {
                max_tries: 0,
                ..settings()
            },
            OtpSettings {
                lifetime: Duration::ZERO,
                ..settings()
            },
            OtpSettings {
                resend_after: Duration::ZERO,
                ..settings()
            },
        ];
        for settings in bad {
            assert!(RedisOtpStore::new(connect_for_tests(), settings).is_err());
        }
    }
}
