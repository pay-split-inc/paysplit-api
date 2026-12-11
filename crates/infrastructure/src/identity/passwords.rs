use std::sync::Arc;

use application::{
    Unavailable,
    identity::sign_up::{PasswordHash, PasswordHasher},
};
use argon2::{
    Algorithm, Argon2, Params, Version,
    password_hash::{Error, PasswordHasher as _, PasswordVerifier, phc},
};
use domain::identity::NewPassword;
use secrecy::{ExposeSecret, SecretString};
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

impl Argon2Hasher {
    async fn hash_secret(&self, password: &SecretString) -> Result<PasswordHash, Unavailable> {
        let hash = self.run(password, |argon2, password| {
            let hash: phc::PasswordHash = argon2.hash_password(password)?;
            Ok(hash.to_string())
        });
        Ok(PasswordHash(hash.await?.into()))
    }

    /// Argon2 is slow on purpose, so `work` runs away from the threads that answer
    /// requests, once it's our turn.
    async fn run<T: Send + 'static>(
        &self,
        password: &SecretString,
        work: impl FnOnce(Argon2<'_>, &[u8]) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Unavailable> {
        let turn = Arc::clone(&self.turns).acquire_owned().await;
        let turn = turn.map_err(Unavailable::new)?;

        let (params, password) = (self.params.clone(), password.clone());
        tokio::task::spawn_blocking(move || {
            let _turn = turn; // held until the work ends, even if nobody waits for it
            let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
            work(argon2, password.expose_secret().as_bytes())
        })
        .await
        .map_err(Unavailable::new)?
        .map_err(Unavailable::new)
    }
}

impl PasswordHasher for Argon2Hasher {
    async fn hash(&self, password: &NewPassword) -> Result<PasswordHash, Unavailable> {
        self.hash_secret(password.secret()).await
    }

    async fn matches(
        &self,
        password: &SecretString,
        hash: Option<&PasswordHash>,
    ) -> Result<bool, Unavailable> {
        let Some(hash) = hash else {
            self.hash_secret(password).await?;
            return Ok(false);
        };
        let hash = hash.0.clone();
        self.run(password, move |_, password| {
            let hash = phc::PasswordHash::new(hash.expose_secret())?;
            // The hash remembers the settings it was made with.
            match Argon2::default().verify_password(password, &hash) {
                Ok(()) => Ok(true),
                Err(Error::PasswordInvalid) => Ok(false),
                Err(err) => Err(err),
            }
        })
        .await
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
    use domain::identity::{Email, NewPassword, PasswordPolicy};
    use secrecy::ExposeSecret;

    use super::{Argon2Hasher, FOR_TESTS, HashSettings, PasswordHash, PasswordHasher};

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
        let (hash, text) = (&hash, hash.0.expose_secret());

        assert!(text.starts_with("$argon2id$"));
        assert_ne!(text, again.0.expose_secret(), "every hash has its own salt");
        assert!(matches(&hasher, "plum-tiger-90", Some(hash)).await);
        assert!(!matches(&hasher, "plum-tiger-91", Some(hash)).await);
        assert!(!matches(&hasher, "plum-tiger-90", None).await);
    }

    #[tokio::test]
    async fn old_hashes_still_match_after_the_settings_change() {
        let old = Argon2Hasher::new(&FOR_TESTS).expect("valid");
        let hash = old.hash(&password()).await.expect("hashed");
        let new = Argon2Hasher::new(&HashSettings {
            memory_kib: 128,
            ..FOR_TESTS
        });

        let new = new.expect("valid");
        assert!(matches(&new, "plum-tiger-90", Some(&hash)).await);
    }

    async fn matches(hasher: &Argon2Hasher, guess: &str, hash: Option<&PasswordHash>) -> bool {
        let matches = hasher.matches(&guess.into(), hash).await;
        matches.expect("checked")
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
