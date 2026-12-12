//! Salary accounts and the payments made into them.

use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PaymentId(pub Uuid);

/// Where a payment into a salary account has got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaymentStatus {
    /// Asked for, not yet confirmed by the provider.
    Pending,
    /// Confirmed, and in the salary account.
    Received,
    /// It failed, or never arrived in time.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a payment status")]
pub struct UnknownPaymentStatus;

impl PaymentStatus {
    pub fn parse(raw: &str) -> Result<Self, UnknownPaymentStatus> {
        match raw {
            "pending" => Ok(Self::Pending),
            "received" => Ok(Self::Received),
            "failed" => Ok(Self::Failed),
            _ => Err(UnknownPaymentStatus),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Received => "received",
            Self::Failed => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PaymentStatus;

    #[test]
    fn statuses_read_back_as_written() {
        for status in [
            PaymentStatus::Pending,
            PaymentStatus::Received,
            PaymentStatus::Failed,
        ] {
            assert_eq!(PaymentStatus::parse(status.as_str()), Ok(status));
        }
        assert!(PaymentStatus::parse("paid").is_err());
    }
}
