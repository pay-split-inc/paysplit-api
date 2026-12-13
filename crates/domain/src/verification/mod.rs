//! KYC (identity and liveness checks).

use std::fmt;

/// Which Nigerian identity number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdType {
    /// Bank Verification Number.
    Bvn,
    /// National Identification Number.
    Nin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not an identity number type")]
pub struct UnknownIdType;

impl IdType {
    pub fn parse(raw: &str) -> Result<Self, UnknownIdType> {
        match raw {
            "bvn" => Ok(Self::Bvn),
            "nin" => Ok(Self::Nin),
            _ => Err(UnknownIdType),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bvn => "bvn",
            Self::Nin => "nin",
        }
    }
}

/// A BVN or NIN: 11 digits. Only its last digits show up in logs.
#[derive(Clone, PartialEq, Eq)]
pub struct IdNumber(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("an identity number has 11 digits")]
pub struct InvalidIdNumber;

impl IdNumber {
    const DIGITS: usize = 11;

    pub fn parse(raw: &str) -> Result<Self, InvalidIdNumber> {
        let number: String = raw.chars().filter(|c| !c.is_whitespace()).collect();

        let valid = number.len() == Self::DIGITS && number.bytes().all(|b| b.is_ascii_digit());
        
        valid.then_some(Self(number)).ok_or(InvalidIdNumber)
    }

    /// All of it. Only for the provider, and for encrypting.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn last4(&self) -> &str {
        &self.0[Self::DIGITS - 4..]
    }
}

impl fmt::Debug for IdNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "*******{}", self.last4())
    }
}

/// How far a user's KYC has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KycStatus {
    NotStarted,
    /// The number is checked; a selfie is next.
    InProgress,
    /// The last selfie wasn't accepted, and they may try again.
    ActionRequired,
    Approved,
    /// Out of tries.
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a KYC status")]
pub struct UnknownKycStatus;

impl KycStatus {
    pub fn parse(raw: &str) -> Result<Self, UnknownKycStatus> {
        match raw {
            "not_started" => Ok(Self::NotStarted),
            "in_progress" => Ok(Self::InProgress),
            "action_required" => Ok(Self::ActionRequired),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            _ => Err(UnknownKycStatus),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotStarted => "not_started",
            Self::InProgress => "in_progress",
            Self::ActionRequired => "action_required",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    /// Whether the identity number may be (re)entered.
    #[must_use]
    pub fn takes_a_number(self) -> bool {
        matches!(
            self,
            Self::NotStarted | Self::InProgress | Self::ActionRequired
        )
    }

    /// Whether a selfie may be sent.
    #[must_use]
    pub fn takes_a_selfie(self) -> bool {
        matches!(self, Self::InProgress | Self::ActionRequired)
    }
}

/// Why a selfie wasn't accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfieProblem {
    /// It may be a photo of a photo, or a screen.
    NotLive,
    /// A real face, but not the one on record for the number.
    NoMatch,
}

impl SelfieProblem {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotLive => "not_live",
            Self::NoMatch => "no_match",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "not_live" => Some(Self::NotLive),
            "no_match" => Some(Self::NoMatch),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{IdNumber, IdType, KycStatus};

    #[test]
    fn numbers_have_eleven_digits_and_stay_out_of_logs() {
        let number = IdNumber::parse(" 222 2222 2222 ").expect("valid");
        assert_eq!(number.expose(), "22222222222");
        assert_eq!(format!("{number:?}"), "*******2222");
        for bad in ["", "2222222222", "222222222222", "2222222222a"] {
            assert!(IdNumber::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_survive_being_written_and_read() {
        for kind in [IdType::Bvn, IdType::Nin] {
            assert_eq!(IdType::parse(kind.as_str()), Ok(kind));
        }
        for status in [
            KycStatus::NotStarted,
            KycStatus::InProgress,
            KycStatus::ActionRequired,
            KycStatus::Approved,
            KycStatus::Rejected,
        ] {
            assert_eq!(KycStatus::parse(status.as_str()), Ok(status));
        }
    }

    #[test]
    fn a_finished_check_takes_nothing_more() {
        for done in [KycStatus::Approved, KycStatus::Rejected] {
            assert!(!done.takes_a_number() && !done.takes_a_selfie());
        }
        assert!(!KycStatus::NotStarted.takes_a_selfie());
    }
}
