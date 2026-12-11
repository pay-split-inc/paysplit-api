use uuid::Uuid;

use crate::{
    destinations::{BeneficiaryId, WalletId},
    shared::{amount::Amount, label::Label},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RuleId(pub Uuid);

pub type RuleName = Label<100>;

/// Where a rule sends money.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Destination {
    Wallet(WalletId),
    Beneficiary(BeneficiaryId),
}

/// How much a rule sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allocation {
    Fixed(Amount),
    /// Of the whole salary, not of what earlier rules left.
    Percentage(Percentage),
}

/// More than nothing, up to all of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Percentage(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a percentage must be more than 0% and at most 100%")]
pub struct InvalidPercentage;

impl Percentage {
    /// 1% is 100 basis points.
    pub fn from_basis_points(basis_points: i64) -> Result<Self, InvalidPercentage> {
        match u32::try_from(basis_points) {
            Ok(points @ 1..=10_000) => Ok(Self(points)),
            _ => Err(InvalidPercentage),
        }
    }

    #[must_use]
    pub fn basis_points(self) -> u32 {
        self.0
    }
}

/// Which rule goes first: 1 before 10.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Priority(u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a priority must be from 1 to 10")]
pub struct InvalidPriority;

impl Priority {
    pub fn parse(raw: i64) -> Result<Self, InvalidPriority> {
        match u8::try_from(raw) {
            Ok(priority @ 1..=10) => Ok(Self(priority)),
            _ => Err(InvalidPriority),
        }
    }

    #[must_use]
    pub fn get(self) -> u8 {
        self.0
    }
}

/// Only active rules move money.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleStatus {
    /// Not turned on yet.
    Draft,
    Active,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a rule status")]
pub struct UnknownRuleStatus;

impl RuleStatus {
    pub fn parse(raw: &str) -> Result<Self, UnknownRuleStatus> {
        match raw {
            "draft" => Ok(Self::Draft),
            "active" => Ok(Self::Active),
            "paused" => Ok(Self::Paused),
            _ => Err(UnknownRuleStatus),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
            Self::Paused => "paused",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Percentage, Priority, RuleStatus};

    #[test]
    fn percentages_are_more_than_nothing_and_at_most_everything() {
        for good in [1, 1_250, 10_000] {
            let percentage = Percentage::from_basis_points(good).expect("valid");
            assert_eq!(i64::from(percentage.basis_points()), good);
        }
        for bad in [0, -1, 10_001, i64::MAX, i64::MIN] {
            assert!(Percentage::from_basis_points(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn priorities_go_from_one_to_ten() {
        let (first, last) = (Priority::parse(1), Priority::parse(10));
        assert!(first.expect("valid") < last.expect("valid"));
        for bad in [0, 11, -1, 257] {
            assert!(Priority::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn statuses_survive_being_written_and_read() {
        for status in [RuleStatus::Draft, RuleStatus::Active, RuleStatus::Paused] {
            assert_eq!(RuleStatus::parse(status.as_str()), Ok(status));
        }
        assert!(RuleStatus::parse("removed").is_err());
    }
}
