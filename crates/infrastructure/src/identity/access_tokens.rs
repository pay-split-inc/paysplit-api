use std::time::{Duration, SystemTime};

use application::identity::sessions::Identity;
use domain::identity::{SessionId, UserId};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct AccessTokenSettings {
    pub secret: SecretString,
    pub lifetime: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum AccessTokenError {
    #[error("{0}")]
    Settings(&'static str),
    #[error("can't make a token")]
    Token(#[from] jsonwebtoken::errors::Error),
    #[error("the clock is wrong")]
    Clock(#[from] std::time::SystemTimeError),
}

/// Short-lived tokens that say who's asking, and in which session.
#[derive(Clone)]
pub struct AccessTokens {
    encoding: EncodingKey,
    decoding: DecodingKey,
    validation: Validation,
    lifetime: Duration,
}

#[derive(Serialize, Deserialize)]
struct Claims {
    iss: String,
    sub: Uuid,
    sid: Uuid,
    iat: u64,
    exp: u64,
}

const ISSUER: &str = "paysplit";

impl AccessTokens {
    pub fn new(settings: &AccessTokenSettings) -> Result<Self, AccessTokenError> {
        let secret = settings.secret.expose_secret().as_bytes();
        if secret.len() < 32 {
            let problem = "the secret must be at least 32 characters";
            return Err(AccessTokenError::Settings(problem));
        }
        if settings.lifetime < Duration::from_secs(1) {
            let problem = "access tokens must last at least 1 second";
            return Err(AccessTokenError::Settings(problem));
        }

        // Only this algorithm: a token mustn't choose how it's checked.
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 0;
        validation.set_issuer(&[ISSUER]);
        validation.set_required_spec_claims(&["exp", "iss", "sub"]);

        Ok(Self {
            encoding: EncodingKey::from_secret(secret)?,
            decoding: DecodingKey::from_secret(secret)?,
            validation,
            lifetime: settings.lifetime,
        })
    }

    #[must_use]
    pub fn lifetime(&self) -> Duration {
        self.lifetime
    }

    pub fn issue(&self, identity: Identity) -> Result<SecretString, AccessTokenError> {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_secs();
        let claims = Claims {
            iss: ISSUER.to_owned(),
            sub: identity.user.0,
            sid: identity.session.0,
            iat: now,
            exp: now + self.lifetime.as_secs(),
        };
        let token = encode(&Header::new(Algorithm::HS256), &claims, &self.encoding)?;
        Ok(token.into())
    }

    /// Who a token says is asking, if it's one of ours and hasn't expired. Their session
    /// may be over, so check that too.
    #[must_use]
    pub fn read(&self, token: &str) -> Option<Identity> {
        let claims = decode::<Claims>(token, &self.decoding, &self.validation)
            .ok()?
            .claims;
        Some(Identity {
            user: UserId(claims.sub),
            session: SessionId(claims.sid),
        })
    }
}

impl std::fmt::Debug for AccessTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccessTokens")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AccessTokenSettings, AccessTokens, Algorithm, Claims, Duration, EncodingKey, ExposeSecret,
        Header, ISSUER, Identity, SessionId, UserId, Uuid, encode,
    };

    const SECRET: &str = "a test secret of thirty-two chars!!";

    fn tokens(secret: &str) -> AccessTokens {
        AccessTokens::new(&AccessTokenSettings {
            secret: secret.into(),
            lifetime: Duration::from_mins(15),
        })
        .expect("valid")
    }

    fn ada() -> Identity {
        Identity {
            user: UserId(Uuid::new_v4()),
            session: SessionId(Uuid::new_v4()),
        }
    }

    fn forge(algorithm: Algorithm, iss: &str, exp: u64) -> String {
        let claims = Claims {
            iss: iss.to_owned(),
            sub: Uuid::new_v4(),
            sid: Uuid::new_v4(),
            iat: 0,
            exp,
        };
        let key = EncodingKey::from_secret(SECRET.as_bytes()).expect("valid");
        encode(&Header::new(algorithm), &claims, &key).expect("made")
    }

    const FAR_FUTURE: u64 = 9_999_999_999;

    #[test]
    fn a_token_says_who_it_is_for() {
        let (tokens, ada) = (tokens(SECRET), ada());
        let token = tokens.issue(ada).expect("issued");
        assert_eq!(tokens.read(token.expose_secret()), Some(ada));
    }

    #[test]
    fn accepts_only_our_own_tokens() {
        let tokens = tokens(SECRET);
        let good = forge(Algorithm::HS256, ISSUER, FAR_FUTURE);
        assert!(tokens.read(&good).is_some(), "the forgery itself works");

        let (message, signature) = good.rsplit_once('.').expect("signed");
        let (header, payload) = message.split_once('.').expect("two parts");
        let other = forge(Algorithm::HS256, ISSUER, FAR_FUTURE);
        let other_payload = other.split('.').nth(1).expect("payload");
        // {"alg":"none"}
        let unsigned = format!("eyJhbGciOiJub25lIn0.{payload}.");
        for bad in [
            "",
            "nonsense",
            message,
            &format!("{message}."),
            &format!("{header}.{other_payload}.{signature}"),
            &unsigned,
            &forge(Algorithm::HS512, ISSUER, FAR_FUTURE),
            &forge(Algorithm::HS256, "someone else", FAR_FUTURE),
            &forge(Algorithm::HS256, ISSUER, 1),
        ] {
            assert_eq!(tokens.read(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_new_secret_ends_every_token() {
        let token = tokens(SECRET).issue(ada()).expect("issued");
        let other = tokens("another secret of thirty-two chars!");
        assert_eq!(other.read(token.expose_secret()), None);
    }

    #[test]
    fn refuses_settings_that_make_no_sense() {
        for (secret, lifetime) in [("short", Duration::from_mins(15)), (SECRET, Duration::ZERO)] {
            let secret = secret.into();
            assert!(AccessTokens::new(&AccessTokenSettings { secret, lifetime }).is_err());
        }
    }
}
