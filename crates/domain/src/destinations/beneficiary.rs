use uuid::Uuid;

use crate::shared::label::Label;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BeneficiaryId(pub Uuid);

pub type BeneficiaryName = Label<100>;
/// What the person paid sees on their statement.
pub type Narration = Label<50>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeneficiaryCategory {
    Family,
    Personal,
    Rent,
    Utilities,
    Education,
    Bills,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a beneficiary category")]
pub struct UnknownBeneficiaryCategory;

impl BeneficiaryCategory {
    pub const ALL: [Self; 7] = [
        Self::Family,
        Self::Personal,
        Self::Rent,
        Self::Utilities,
        Self::Education,
        Self::Bills,
        Self::Other,
    ];

    pub fn parse(raw: &str) -> Result<Self, UnknownBeneficiaryCategory> {
        let found = Self::ALL.into_iter().find(|it| it.as_str() == raw);
        found.ok_or(UnknownBeneficiaryCategory)
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Family => "family",
            Self::Personal => "personal",
            Self::Rent => "rent",
            Self::Utilities => "utilities",
            Self::Education => "education",
            Self::Bills => "bills",
            Self::Other => "other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BeneficiaryCategory;

    #[test]
    fn categories_survive_being_written_and_read() {
        for category in BeneficiaryCategory::ALL {
            assert_eq!(BeneficiaryCategory::parse(category.as_str()), Ok(category));
        }
        assert!(BeneficiaryCategory::parse("Family").is_err());
    }
}
