/// A first or last name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonName(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("a name is required")]
    Empty,
    #[error("a name is too long")]
    TooLong,
    #[error("a name has a character that can't be printed")]
    BadCharacter,
}

impl PersonName {
    const MAX_CHARACTERS: usize = 100;

    pub fn parse(raw: &str) -> Result<Self, NameError> {
        let name = raw.trim();
        if name.is_empty() {
            return Err(NameError::Empty);
        }
        if name.chars().count() > Self::MAX_CHARACTERS {
            return Err(NameError::TooLong);
        }
        if name.contains(char::is_control) {
            return Err(NameError::BadCharacter);
        }
        Ok(Self(name.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{NameError, PersonName};

    #[test]
    fn accepts_real_names() {
        for name in ["Ada", "Olúwaṣeun", "Anne-Marie O'Neil", "李"] {
            assert_eq!(PersonName::parse(name).expect("valid").as_str(), name);
        }
        assert_eq!(PersonName::parse(" Ada ").expect("valid").as_str(), "Ada");
    }

    #[test]
    fn refuses_bad_names() {
        assert_eq!(PersonName::parse("  "), Err(NameError::Empty));
        assert_eq!(PersonName::parse(&"ọ".repeat(101)), Err(NameError::TooLong));
        assert_eq!(PersonName::parse("A\nda"), Err(NameError::BadCharacter));
    }
}
