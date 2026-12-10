use secrecy::{ExposeSecret, SecretString};

use super::Email;

/// What a new password must be. Long beats complicated, so there are no rules about
/// digits or symbols.
#[derive(Debug, Clone, Copy)]
pub struct PasswordPolicy {
    pub min_characters: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PasswordError {
    #[error("the password is too short")]
    TooShort,
    #[error("the password is too long")]
    TooLong,
    #[error("the password is too easy to guess")]
    TooEasy,
}

/// A password that passed the policy.
#[derive(Debug, Clone)]
pub struct NewPassword(SecretString);

impl PasswordPolicy {
    /// So nobody can keep the server busy hashing megabytes.
    const MAX_CHARACTERS: usize = 128;
    const EASY: [&str; 5] = ["password", "paysplit", "qwerty", "12345678", "abcdefgh"];

    pub fn accept(
        &self,
        password: SecretString,
        email: &Email,
    ) -> Result<NewPassword, PasswordError> {
        let raw = password.expose_secret();
        let length = raw.chars().count();
        if length < self.min_characters {
            return Err(PasswordError::TooShort);
        }
        if length > Self::MAX_CHARACTERS {
            return Err(PasswordError::TooLong);
        }

        let lowercase = raw.to_lowercase();
        let one_character = raw.chars().all(|c| raw.starts_with(c));
        // A short one, like "jo", turns up inside good passwords by chance.
        let has_email = email.user().len() >= 4 && lowercase.contains(email.user());
        if one_character || has_email || Self::EASY.iter().any(|easy| lowercase.contains(easy)) {
            return Err(PasswordError::TooEasy);
        }
        Ok(NewPassword(password))
    }
}

impl NewPassword {
    #[must_use]
    pub fn secret(&self) -> &SecretString {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Email, PasswordError, PasswordPolicy};

    fn check(password: &str) -> Result<(), PasswordError> {
        let email = Email::parse("adaobi@x.com").expect("valid");
        let policy = PasswordPolicy { min_characters: 12 };
        policy.accept(password.into(), &email).map(|_| ())
    }

    #[test]
    fn accepts_a_long_password() {
        for good in ["plum-tiger-90", "twelve chars", &"xy".repeat(64)] {
            assert_eq!(check(good), Ok(()), "{good}");
        }
    }

    #[test]
    fn refuses_a_bad_length() {
        assert_eq!(check("eleven char"), Err(PasswordError::TooShort));
        // Twelve bytes, but only four characters.
        assert_eq!(check("ọọọọ"), Err(PasswordError::TooShort));
        assert_eq!(check(&"xy".repeat(65)), Err(PasswordError::TooLong));
    }

    #[test]
    fn refuses_an_easy_guess() {
        for easy in [
            "MyPassword2026",
            "000000000000",
            "i-am-ADAOBI-ok",
            "qwertyuiopas",
        ] {
            assert_eq!(check(easy), Err(PasswordError::TooEasy), "{easy}");
        }
    }

    #[test]
    fn never_shows_up_in_logs() {
        let email = Email::parse("a@x.com").expect("valid");
        let policy = PasswordPolicy { min_characters: 12 };
        let password = policy.accept("plum-tiger-90".into(), &email);
        assert!(!format!("{password:?}").contains("plum"));
    }
}
