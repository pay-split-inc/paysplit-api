//! Refresh tokens, kept in Redis until they expire. Only hashes are stored.

use std::{ops::Deref, time::Duration};

use ::redis::{Script, aio::ConnectionManager};
use application::{
    Unavailable,
    identity::sessions::{RefreshTokens, Rotation},
};
use domain::identity::SessionId;
use hmac::{Hmac, KeyInit, Mac};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::redis::{millis, private_key};

#[derive(Debug, Clone)]
pub struct RefreshSettings {
    /// Each token is made from the last one and this.
    pub secret: SecretString,
    pub lifetime: Duration,
    /// How long after being replaced a token may come back without it being theft.
    pub retry_within: Duration,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct InvalidRefreshSettings(&'static str);

#[derive(Clone)]
pub struct RedisRefreshTokens {
    redis: ConnectionManager,
    settings: RefreshSettings,
    rotate: Script,
}

impl RedisRefreshTokens {
    pub fn new(
        redis: ConnectionManager,
        settings: RefreshSettings,
    ) -> Result<Self, InvalidRefreshSettings> {
        if settings.secret.expose_secret().len() < 32 {
            let problem = "the secret must be at least 32 characters";
            return Err(InvalidRefreshSettings(problem));
        }
        if settings.lifetime < Duration::from_secs(1) {
            let problem = "refresh tokens must last at least 1 second";
            return Err(InvalidRefreshSettings(problem));
        }
        Ok(Self {
            redis,
            settings,
            rotate: Script::new(include_str!("rotate.lua")),
        })
    }

    /// The token that replaces `token`. The same nonce always makes the same one, so we
    /// can repeat an answer without ever storing a token.
    fn replacement(&self, session: SessionId, token: &str, nonce: &str) -> String {
        let secret = self.settings.secret.expose_secret().as_bytes();
        let mut mac =
            Hmac::<Sha256>::new_from_slice(secret).expect("HMAC takes a key of any length");
        mac.update(format!("refresh:{token}:{nonce}").as_bytes());
        token_for(session, &hex::encode(mac.finalize().into_bytes()))
    }
}

impl RefreshTokens for RedisRefreshTokens {
    async fn issue(&self, session: SessionId) -> Result<SecretString, Unavailable> {
        let token = token_for(session, &random());
        ::redis::pipe()
            .atomic()
            .del(key(session))
            .ignore()
            .hset(key(session), "current", hash(&token))
            .ignore()
            .cmd("PEXPIRE")
            .arg(key(session))
            .arg(millis(self.settings.lifetime))
            .ignore()
            .query_async::<()>(&mut self.redis.clone())
            .await
            .map_err(Unavailable::new)?;
        Ok(token.into())
    }

    async fn rotate(&self, token: &SecretString) -> Result<Rotation, Unavailable> {
        let token = token.expose_secret();
        let Some(session) = session_of(token) else {
            return Ok(Rotation::Unknown);
        };

        let nonce = random();
        let replacement = self.replacement(session, token, &nonce);
        let (result, nonce) = self
            .rotate
            .key(key(session))
            .arg(hash(token))
            .arg(hash(&replacement))
            .arg(nonce)
            .arg(millis(self.settings.retry_within))
            .arg(millis(self.settings.lifetime))
            .invoke_async::<(String, String)>(&mut self.redis.clone())
            .await
            .map_err(Unavailable::new)?;

        Ok(match result.deref() {
            "renewed" => Rotation::Renewed {
                session,
                token: self.replacement(session, token, &nonce).into(),
            },
            "reused" => Rotation::Reused { session },
            _ => Rotation::Unknown,
        })
    }

    async fn revoke(&self, session: SessionId) -> Result<(), Unavailable> {
        ::redis::cmd("DEL")
            .arg(key(session))
            .query_async(&mut self.redis.clone())
            .await
            .map_err(Unavailable::new)
    }
}

impl std::fmt::Debug for RedisRefreshTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisRefreshTokens")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

fn token_for(session: SessionId, secret: &str) -> String {
    format!("{}.{secret}", session.0.simple())
}

fn session_of(token: &str) -> Option<SessionId> {
    let (session, _) = token.split_once('.')?;
    Uuid::try_parse(session).ok().map(SessionId)
}

/// The token is too random to guess, so a plain hash hides it well enough.
fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token))
}

fn random() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

fn key(session: SessionId) -> String {
    private_key("refresh", "session", &session.0.to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use super::{
        Duration, ExposeSecret, RedisRefreshTokens, RefreshSettings, RefreshTokens, Rotation,
        SecretString, SessionId, Uuid, key,
    };
    use crate::redis::{RedisSettings, connect, connect_for_tests};

    fn settings() -> RefreshSettings {
        RefreshSettings {
            secret: "a test secret of thirty-two chars!!".into(),
            lifetime: Duration::from_mins(1),
            retry_within: Duration::from_secs(20),
        }
    }

    fn store(settings: RefreshSettings) -> RedisRefreshTokens {
        RedisRefreshTokens::new(connect_for_tests(), settings).expect("valid")
    }

    fn new_session() -> SessionId {
        SessionId(Uuid::new_v4())
    }

    async fn renew(tokens: &RedisRefreshTokens, token: &SecretString) -> SecretString {
        match tokens.rotate(token).await {
            Ok(Rotation::Renewed { token, .. }) => token,
            other => panic!("should be renewed: {other:?}"),
        }
    }

    async fn is_reuse(tokens: &RedisRefreshTokens, token: &SecretString) -> bool {
        matches!(tokens.rotate(token).await, Ok(Rotation::Reused { .. }))
    }

    async fn is_unknown(tokens: &RedisRefreshTokens, token: &SecretString) -> bool {
        matches!(tokens.rotate(token).await, Ok(Rotation::Unknown))
    }

    #[tokio::test]
    async fn every_use_brings_a_new_token() {
        let (tokens, session) = (store(settings()), new_session());
        let mut token = tokens.issue(session).await.expect("issued");
        let mut seen = BTreeSet::from([token.expose_secret().to_owned()]);

        for _ in 0..5 {
            token = renew(&tokens, &token).await;
            assert!(seen.insert(token.expose_secret().to_owned()), "repeated");
        }
    }

    #[tokio::test]
    async fn tabs_refreshing_together_all_get_the_same_token() {
        let (tokens, session) = (store(settings()), new_session());
        let token = tokens.issue(session).await.expect("issued");

        let mut tabs = tokio::task::JoinSet::new();
        for _ in 0..20 {
            let (tokens, token) = (tokens.clone(), token.clone());
            tabs.spawn(async move { renew(&tokens, &token).await.expose_secret().to_owned() });
        }
        let answers: BTreeSet<String> = tabs.join_all().await.into_iter().collect();

        assert_eq!(answers.len(), 1);
        let newest = answers.into_iter().next().expect("one").into();
        renew(&tokens, &newest).await;
    }

    #[tokio::test]
    async fn a_token_that_was_replaced_too_long_ago_is_reuse() {
        let (tokens, session) = (
            store(RefreshSettings {
                retry_within: Duration::from_millis(100),
                ..settings()
            }),
            new_session(),
        );
        let token = tokens.issue(session).await.expect("issued");
        renew(&tokens, &token).await;

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(is_reuse(&tokens, &token).await);
    }

    #[tokio::test]
    async fn only_the_last_token_may_be_retried() {
        let (tokens, session) = (store(settings()), new_session());
        let first = tokens.issue(session).await.expect("issued");
        let second = renew(&tokens, &first).await;
        renew(&tokens, &second).await;

        assert!(is_reuse(&tokens, &first).await);
    }

    #[tokio::test]
    async fn a_made_up_token_never_works() {
        let (tokens, session) = (store(settings()), new_session());
        tokens.issue(session).await.expect("issued");

        let guess = format!("{}.{}", session.0.simple(), "0".repeat(64));
        assert!(is_reuse(&tokens, &guess.into()).await);
        for nonsense in ["", "nonsense", ".", "nonsense.nonsense"] {
            assert!(is_unknown(&tokens, &nonsense.into()).await);
        }
    }

    #[tokio::test]
    async fn a_revoked_or_expired_token_is_forgotten() {
        let (tokens, session) = (store(settings()), new_session());
        let token = tokens.issue(session).await.expect("issued");
        tokens.revoke(session).await.expect("revoked");
        assert!(is_unknown(&tokens, &token).await);

        let lifetime = Duration::from_secs(1);
        let tokens = store(RefreshSettings {
            lifetime,
            ..settings()
        });
        let token = tokens.issue(new_session()).await.expect("issued");
        tokio::time::sleep(lifetime + Duration::from_millis(100)).await;
        assert!(is_unknown(&tokens, &token).await);
    }

    #[tokio::test]
    async fn redis_never_holds_a_token() {
        let (tokens, session) = (store(settings()), new_session());
        let first = tokens.issue(session).await.expect("issued");
        let second = renew(&tokens, &first).await;

        let saved: HashMap<String, String> = ::redis::cmd("HGETALL")
            .arg(key(session))
            .query_async(&mut connect_for_tests())
            .await
            .expect("saved");
        for token in [first, second] {
            let (_, secret) = token.expose_secret().split_once('.').expect("two parts");
            assert!(saved.values().all(|value| !value.contains(secret)));
        }
    }

    #[tokio::test]
    async fn reports_an_error_when_redis_is_down() {
        let nothing_there = connect(&"redis://127.0.0.1:1".into(), &RedisSettings::FOR_TESTS);
        let tokens = RedisRefreshTokens::new(nothing_there.expect("valid URL"), settings());
        let (tokens, session) = (tokens.expect("valid"), new_session());

        assert!(tokens.issue(session).await.is_err());
        let token = super::token_for(session, "x").into();
        assert!(tokens.rotate(&token).await.is_err());
        assert!(tokens.revoke(session).await.is_err());
    }
}
