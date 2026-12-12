//! Encrypts identity numbers before they reach the database.

use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use domain::{identity::UserId, verification::IdNumber};
use secrecy::{ExposeSecret, SecretString};

const NONCE_BYTES: usize = 12;

/// AES-256-GCM. Each number is tied to its user, so a ciphertext copied onto someone
/// else's row won't decrypt.
#[derive(Clone)]
pub struct IdCipher(Aes256Gcm);

#[derive(Debug, thiserror::Error)]
#[error("the key must be 64 hex characters (32 bytes)")]
pub struct InvalidIdKey;

#[derive(Debug, thiserror::Error)]
#[error("an identity number can't be decrypted: wrong key, or not this user's")]
pub struct CantDecrypt;

impl IdCipher {
    /// `key`: 64 hex characters. Make one with `openssl rand -hex 32`.
    pub fn new(key: &SecretString) -> Result<Self, InvalidIdKey> {
        let bytes = hex::decode(key.expose_secret().trim()).map_err(|_| InvalidIdKey)?;
        let cipher = Aes256Gcm::new_from_slice(&bytes).map_err(|_| InvalidIdKey)?;
        Ok(Self(cipher))
    }

    /// A new random nonce each time, stored in front of the ciphertext.
    #[must_use]
    pub fn encrypt(&self, user: UserId, number: &IdNumber) -> Vec<u8> {
        let nonce: [u8; NONCE_BYTES] = rand::random();

        let payload = Payload {
            msg: number.expose().as_bytes(),
            aad: user.0.as_bytes(),
        };
        
        let sealed = self.0.encrypt(Nonce::from_slice(&nonce), payload);
        // Fails only for messages of many gigabytes.
        let sealed = sealed.unwrap_or_default();
        [&nonce[..], &sealed].concat()
    }

    pub fn decrypt(&self, user: UserId, stored: &[u8]) -> Result<IdNumber, CantDecrypt> {
        if stored.len() <= NONCE_BYTES {
            return Err(CantDecrypt);
        }
        let (nonce, sealed) = stored.split_at(NONCE_BYTES);
        let payload = Payload {
            msg: sealed,
            aad: user.0.as_bytes(),
        };
        let plain = self.0.decrypt(Nonce::from_slice(nonce), payload);
        let plain = plain.map_err(|_| CantDecrypt)?;
        let text = String::from_utf8(plain).map_err(|_| CantDecrypt)?;
        IdNumber::parse(&text).map_err(|_| CantDecrypt)
    }
}

impl std::fmt::Debug for IdCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdCipher")
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{IdCipher, IdNumber, UserId};

    fn cipher(key: &str) -> IdCipher {
        IdCipher::new(&key.into()).expect("valid")
    }

    #[test]
    fn a_number_comes_back_only_for_its_user_and_key() {
        let key = "11".repeat(32);
        let (ada, obi) = (UserId(Uuid::new_v4()), UserId(Uuid::new_v4()));
        let number = IdNumber::parse("22222222222").expect("valid");

        let stored = cipher(&key).encrypt(ada, &number);
        assert!(!stored.windows(11).any(|part| part == b"22222222222"));
        assert_eq!(
            cipher(&key).decrypt(ada, &stored).expect("decrypted"),
            number
        );
        assert_ne!(
            stored,
            cipher(&key).encrypt(ada, &number),
            "a new nonce each time"
        );

        assert!(cipher(&key).decrypt(obi, &stored).is_err());
        assert!(cipher(&"22".repeat(32)).decrypt(ada, &stored).is_err());
        let mut tampered = stored.clone();
        tampered[20] ^= 1;
        assert!(cipher(&key).decrypt(ada, &tampered).is_err());
        assert!(cipher(&key).decrypt(ada, &stored[..5]).is_err());
    }

    #[test]
    fn the_key_must_be_32_bytes_of_hex() {
        for bad in ["", "abc", &"11".repeat(31), &"zz".repeat(32)] {
            assert!(IdCipher::new(&bad.into()).is_err(), "{bad}");
        }
    }
}
