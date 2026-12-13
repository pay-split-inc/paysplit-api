//! Emails and in-app alerts.

use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NotificationId(pub Uuid);

/// What a notification is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    /// A salary arrived, and no rule was on to split it.
    SalaryReceived,
    /// A salary arrived and was split.
    SalarySplit,
    /// The user's "Run now" split.
    SplitRun,
    TransferSent,
    /// A transfer failed, and the money went back to the salary account.
    TransferFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a notification kind")]
pub struct UnknownNotificationKind;

impl NotificationKind {
    pub fn parse(raw: &str) -> Result<Self, UnknownNotificationKind> {
        match raw {
            "salary_received" => Ok(Self::SalaryReceived),
            "salary_split" => Ok(Self::SalarySplit),
            "split_run" => Ok(Self::SplitRun),
            "transfer_sent" => Ok(Self::TransferSent),
            "transfer_failed" => Ok(Self::TransferFailed),
            _ => Err(UnknownNotificationKind),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SalaryReceived => "salary_received",
            Self::SalarySplit => "salary_split",
            Self::SplitRun => "split_run",
            Self::TransferSent => "transfer_sent",
            Self::TransferFailed => "transfer_failed",
        }
    }

    /// An email's subject: ours only, never anything a user typed.
    #[must_use]
    pub fn subject(self) -> &'static str {
        match self {
            Self::SalaryReceived => "Your salary arrived",
            Self::SalarySplit => "Your salary was split",
            Self::SplitRun => "Your split ran",
            Self::TransferSent => "A transfer arrived",
            Self::TransferFailed => "A transfer failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NotificationKind;

    #[test]
    fn kinds_survive_being_written_and_read() {
        for kind in [
            NotificationKind::SalaryReceived,
            NotificationKind::SalarySplit,
            NotificationKind::SplitRun,
            NotificationKind::TransferSent,
            NotificationKind::TransferFailed,
        ] {
            assert_eq!(NotificationKind::parse(kind.as_str()), Ok(kind));
            assert_ne!(kind.subject(), "");
        }
        assert!(NotificationKind::parse("spam").is_err());
    }
}
