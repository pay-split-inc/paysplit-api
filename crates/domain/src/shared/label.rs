/// A short line of text someone typed in, such as a wallet's name. At most `MAX`
/// characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label<const MAX: usize>(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LabelError {
    #[error("the text is empty")]
    Empty,
    #[error("the text is too long")]
    TooLong,
    #[error("the text has a character that can't be printed")]
    BadCharacter,
}

impl<const MAX: usize> Label<MAX> {
    pub fn parse(raw: &str) -> Result<Self, LabelError> {
        let text = raw.trim();
        if text.is_empty() {
            return Err(LabelError::Empty);
        }
        if text.chars().count() > MAX {
            return Err(LabelError::TooLong);
        }
        if text.contains(char::is_control) {
            return Err(LabelError::BadCharacter);
        }
        Ok(Self(text.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Label, LabelError};

    #[test]
    fn accepts_text_and_trims_it() {
        for (raw, text) in [
            (" Rent ", "Rent"),
            ("Owó ilé", "Owó ilé"),
            ("ọọọọọ", "ọọọọọ"),
        ] {
            assert_eq!(Label::<7>::parse(raw).expect("valid").as_str(), text);
        }
    }

    #[test]
    fn refuses_bad_text() {
        for (raw, error) in [
            ("  ", LabelError::Empty),
            ("123456", LabelError::TooLong),
            ("a\nb", LabelError::BadCharacter),
            ("a\0b", LabelError::BadCharacter),
        ] {
            assert_eq!(Label::<5>::parse(raw), Err(error));
        }
    }
}
