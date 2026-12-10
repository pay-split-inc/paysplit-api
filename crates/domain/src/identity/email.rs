/// A tidied-up email address, always lowercase. Only a code sent to it can prove that
/// it's real, so this just catches what can't be one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Email(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not an email address")]
pub struct InvalidEmail;

impl Email {
    /// The longest address that mail servers accept.
    const MAX_LENGTH: usize = 254;

    pub fn parse(raw: &str) -> Result<Self, InvalidEmail> {
        let email = raw.trim().to_lowercase();
        let (user, host) = email.split_once('@').ok_or(InvalidEmail)?;

        let host_is_fine = host.contains('.') && host.split('.').all(|part| !part.is_empty());
        let bad_character = |c: char| c.is_whitespace() || c.is_control();
        if user.is_empty()
            || !host_is_fine
            || host.contains('@')
            || email.contains(bad_character)
            || email.len() > Self::MAX_LENGTH
        {
            return Err(InvalidEmail);
        }
        Ok(Self(email))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The part before the `@`.
    #[must_use]
    pub fn user(&self) -> &str {
        self.0.split('@').next().unwrap_or_default()
    }

    /// Safe for logs and history: `a***@x.com`.
    #[must_use]
    pub fn masked(&self) -> String {
        let host = self.0.split('@').nth(1).unwrap_or_default();
        let first: String = self.0.chars().take(1).collect();
        format!("{first}***@{host}")
    }
}

#[cfg(test)]
mod tests {
    use super::Email;

    #[test]
    fn tidies_up_an_address() {
        let email = Email::parse("  Ada.Obi+pay@Mail.X.com ").expect("valid");
        assert_eq!(email.as_str(), "ada.obi+pay@mail.x.com");
        assert_eq!(email.masked(), "a***@mail.x.com");
    }

    #[test]
    fn refuses_what_cannot_be_an_address() {
        let too_long = format!("{}@x.com", "a".repeat(250));
        for bad in [
            "",
            "ada",
            "@x.com",
            "ada@",
            "ada@x",
            "ada@x.",
            "ada@.com",
            "ada@x..com",
            "a@b@x.com",
            "ada obi@x.com",
            "ada@x.com\nbcc:obi@x.com",
            &too_long,
        ] {
            assert!(Email::parse(bad).is_err(), "{bad:?}");
        }
    }
}
