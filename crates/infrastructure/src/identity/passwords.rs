use std::sync::Arc;

use application::{
    Unavailable,
    identity::sign_up::{PasswordHash, PasswordHasher},
};
use argon2::{
    Algorithm, Argon2, Params, Version,
    password_hash::{PasswordHasher as _, phc},
};
use domain::identity::NewPassword;
use secrecy::ExposeSecret;
use tokio::sync::Semaphore;

#[derive(Debug, Clone)]
pub struct HashSettings {
    /// Memory for one hash. More makes guessing cost more.
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
    /// Stops a rush of sign-ins from using up all the memory.
    pub max_at_once: usize,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct InvalidHashSettings(String);

#[derive(Debug, Clone)]
pub struct Argon2Hasher {
    params: Params,
    turns: Arc<Semaphore>,
}

impl Argon2Hasher {
    pub fn new(settings: &HashSettings) -> Result<Self, InvalidHashSettings> {
        if settings.max_at_once == 0 {
            return Err(InvalidHashSettings("max at once must be at least 1".into()));
        }
        let params = Params::new(
            settings.memory_kib,
            settings.iterations,
            settings.parallelism,
            None,
        )
        .map_err(|err| InvalidHashSettings(err.to_string()))?;

        Ok(Self {
            params,
            turns: Arc::new(Semaphore::new(settings.max_at_once)),
        })
    }
}

impl PasswordHasher for Argon2Hasher {
    async fn hash(&self, password: &NewPassword) -> Result<PasswordHash, Unavailable> {
        let turn = Arc::clone(&self.turns).acquire_owned().await;
        let turn = turn.map_err(Unavailable::new)?;

        let (params, secret) = (self.params.clone(), password.secret().clone());
        // Slow on purpose, so it runs away from the threads that answer requests.
        let hash = tokio::task::spawn_blocking(move || {
            let _turn = turn; // held until the work ends, even if nobody waits for it
            let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
            let hash: Result<phc::PasswordHash, _> =
                argon2.hash_password(secret.expose_secret().as_bytes());
            hash.map(|hash| hash.to_string())
        })
        .await
        .map_err(Unavailable::new)?
        .map_err(Unavailable::new)?;

        Ok(PasswordHash(hash.into()))
    }
}

#[cfg(test)]
pub(super) const FOR_TESTS: HashSettings = HashSettings {
    memory_kib: 64, // weak, but fast
    iterations: 1,
    parallelism: 1,
    max_at_once: 2,
};

#[cfg(test)]
mod tests {
    use argon2::{
        Argon2,
        password_hash::{PasswordVerifier, phc},
    };
    use domain::identity::{Email, NewPassword, PasswordPolicy};
    use secrecy::ExposeSecret;

    use super::{Argon2Hasher, FOR_TESTS, HashSettings, PasswordHasher};

    fn password() -> NewPassword {
        let email = Email::parse("ada@x.com").expect("valid");
        let policy = PasswordPolicy { min_characters: 12 };
        policy.accept("plum-tiger-90".into(), &email).expect("good")
    }

    #[tokio::test]
    async fn a_hash_matches_only_its_password() {
        let hasher = Argon2Hasher::new(&FOR_TESTS).expect("valid");
        let hash = hasher.hash(&password()).await.expect("hashed");
        let again = hasher.hash(&password()).await.expect("hashed");
        let hash = hash.0.expose_secret();

        assert!(hash.starts_with("$argon2id$"));
        assert_ne!(hash, again.0.expose_secret(), "every hash has its own salt");

        let hash = phc::PasswordHash::new(hash).expect("valid hash");
        let matches = |guess: &[u8]| Argon2::default().verify_password(guess, &hash).is_ok();
        assert!(matches(b"plum-tiger-90"));
        assert!(!matches(b"plum-tiger-91"));
    }

    #[test]
    fn refuses_settings_that_make_no_sense() {
        let bad = [
            HashSettings {
                memory_kib: 0,
                ..FOR_TESTS
            },
            HashSettings {
                iterations: 0,
                ..FOR_TESTS
            },
            HashSettings {
                max_at_once: 0,
                ..FOR_TESTS
            },
        ];
        for settings in bad {
            assert!(Argon2Hasher::new(&settings).is_err(), "{settings:?}");
        }
    }
}
