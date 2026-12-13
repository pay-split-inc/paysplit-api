//! A split that was carried out: one step per active rule, and how it went overall.

use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunId(pub Uuid);

/// What started a split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// A salary payment arrived.
    Salary,
    /// The user asked for it.
    Manual,
}

impl Trigger {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Salary => "salary",
            Self::Manual => "manual",
        }
    }
}

/// Where one rule's share has got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    /// In the wallet.
    Allocated,
    /// On its way to the beneficiary.
    Pending,
    /// The beneficiary's bank has it.
    Sent,
    /// The transfer failed, and the money went back to the salary account.
    Failed,
    /// Skipped: there wasn't enough left when its turn came.
    InsufficientFunds,
    /// Skipped: its share rounds down to nothing.
    TooSmall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a split step status")]
pub struct UnknownStepStatus;

impl StepStatus {
    pub fn parse(raw: &str) -> Result<Self, UnknownStepStatus> {
        match raw {
            "allocated" => Ok(Self::Allocated),
            "pending" => Ok(Self::Pending),
            "sent" => Ok(Self::Sent),
            "failed" => Ok(Self::Failed),
            "insufficient_funds" => Ok(Self::InsufficientFunds),
            "too_small" => Ok(Self::TooSmall),
            _ => Err(UnknownStepStatus),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allocated => "allocated",
            Self::Pending => "pending",
            Self::Sent => "sent",
            Self::Failed => "failed",
            Self::InsufficientFunds => "insufficient_funds",
            Self::TooSmall => "too_small",
        }
    }

    /// The money got where it was going.
    #[must_use]
    pub fn succeeded(self) -> bool {
        matches!(self, Self::Allocated | Self::Sent)
    }
}

/// How a split went overall.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// A transfer is still on its way.
    Pending,
    /// Every step succeeded.
    Successful,
    /// Some succeeded, and some were skipped or failed.
    PartiallyCompleted,
    /// None succeeded.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a split run status")]
pub struct UnknownRunStatus;

impl RunStatus {
    /// Decided by its steps.
    pub fn of(steps: impl IntoIterator<Item = StepStatus>) -> Self {
        let (mut succeeded, mut other) = (0_usize, 0_usize);
        for step in steps {
            match step {
                StepStatus::Pending => return Self::Pending,
                step if step.succeeded() => succeeded += 1,
                _ => other += 1,
            }
        }
        match (succeeded, other) {
            (0, _) => Self::Failed,
            (_, 0) => Self::Successful,
            _ => Self::PartiallyCompleted,
        }
    }

    pub fn parse(raw: &str) -> Result<Self, UnknownRunStatus> {
        match raw {
            "pending" => Ok(Self::Pending),
            "successful" => Ok(Self::Successful),
            "partially_completed" => Ok(Self::PartiallyCompleted),
            "failed" => Ok(Self::Failed),
            _ => Err(UnknownRunStatus),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Successful => "successful",
            Self::PartiallyCompleted => "partially_completed",
            Self::Failed => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RunStatus, StepStatus};

    const ALL: [StepStatus; 6] = [
        StepStatus::Allocated,
        StepStatus::Pending,
        StepStatus::Sent,
        StepStatus::Failed,
        StepStatus::InsufficientFunds,
        StepStatus::TooSmall,
    ];

    fn status(steps: &[StepStatus]) -> RunStatus {
        RunStatus::of(steps.iter().copied())
    }

    #[test]
    fn a_run_succeeds_when_every_step_does() {
        use StepStatus::{Allocated, Sent};
        assert_eq!(status(&[Allocated, Sent]), RunStatus::Successful);
        assert_eq!(status(&[Sent]), RunStatus::Successful);
    }

    #[test]
    fn a_skipped_or_failed_step_makes_it_partial() {
        use StepStatus::{Allocated, Failed, InsufficientFunds, Sent, TooSmall};
        for other in [Failed, InsufficientFunds, TooSmall] {
            assert_eq!(status(&[Allocated, other]), RunStatus::PartiallyCompleted);
            assert_eq!(status(&[other, Sent]), RunStatus::PartiallyCompleted);
        }
    }

    #[test]
    fn a_run_where_nothing_got_through_failed() {
        use StepStatus::{Failed, InsufficientFunds, TooSmall};
        assert_eq!(status(&[InsufficientFunds, TooSmall]), RunStatus::Failed);
        assert_eq!(status(&[Failed]), RunStatus::Failed);
    }

    #[test]
    fn a_transfer_on_its_way_keeps_the_run_pending() {
        for other in ALL {
            assert_eq!(status(&[other, StepStatus::Pending]), RunStatus::Pending);
        }
    }

    #[test]
    fn statuses_survive_being_written_and_read() {
        for step in ALL {
            assert_eq!(StepStatus::parse(step.as_str()), Ok(step));
        }
        for run in [
            RunStatus::Pending,
            RunStatus::Successful,
            RunStatus::PartiallyCompleted,
            RunStatus::Failed,
        ] {
            assert_eq!(RunStatus::parse(run.as_str()), Ok(run));
        }
        assert!(StepStatus::parse("skipped").is_err());
        assert!(RunStatus::parse("done").is_err());
    }
}
