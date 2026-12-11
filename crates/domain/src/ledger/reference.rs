/// The name of one movement of money. Saving the same one again changes nothing, so a
/// repeated request can't move money twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a reference is 1 to 100 letters, digits or symbols, without spaces")]
pub struct InvalidReference;

impl Reference {
    const MAX_LENGTH: usize = 100;

    pub fn parse(raw: &str) -> Result<Self, InvalidReference> {
        let valid = (1..=Self::MAX_LENGTH).contains(&raw.len())
            && raw.bytes().all(|byte| byte.is_ascii_graphic());
        valid.then(|| Self(raw.to_owned())).ok_or(InvalidReference)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::Reference;

    #[test]
    fn refuses_references_that_could_be_confused() {
        for good in ["salary:1", &"a".repeat(100)] {
            assert_eq!(Reference::parse(good).expect("valid").as_str(), good);
        }
        for bad in ["", " ", "salary 1", "salary:1\n", "é", &"a".repeat(101)] {
            assert!(Reference::parse(bad).is_err(), "{bad:?}");
        }
    }
}
