use uuid::Uuid;

use crate::shared::label::Label;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WalletId(pub Uuid);

pub type WalletName = Label<50>;
pub type WalletDescription = Label<200>;

/// What a wallet is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalletCategory {
    Savings,
    Emergency,
    Rent,
    Bills,
    Education,
    Travel,
    Investment,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a wallet category")]
pub struct UnknownWalletCategory;

impl WalletCategory {
    pub const ALL: [Self; 8] = [
        Self::Savings,
        Self::Emergency,
        Self::Rent,
        Self::Bills,
        Self::Education,
        Self::Travel,
        Self::Investment,
        Self::Other,
    ];

    pub fn parse(raw: &str) -> Result<Self, UnknownWalletCategory> {
        let found = Self::ALL.into_iter().find(|it| it.as_str() == raw);
        found.ok_or(UnknownWalletCategory)
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Savings => "savings",
            Self::Emergency => "emergency",
            Self::Rent => "rent",
            Self::Bills => "bills",
            Self::Education => "education",
            Self::Travel => "travel",
            Self::Investment => "investment",
            Self::Other => "other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{UnknownWalletCategory, WalletCategory};

    #[test]
    fn categories_survive_being_written_and_read() {
        for category in WalletCategory::ALL {
            assert_eq!(WalletCategory::parse(category.as_str()), Ok(category));
        }
        for bad in ["", "Rent", "food"] {
            assert_eq!(WalletCategory::parse(bad), Err(UnknownWalletCategory));
        }
    }
}
