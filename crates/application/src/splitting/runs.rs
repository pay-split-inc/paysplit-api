//! Reading the history of splits.

use domain::{
    identity::UserId,
    shared::money::Money,
    splitting::{Destination, Priority, RuleId, RunId, RunStatus, StepStatus, Trigger},
};
use time::OffsetDateTime;

use crate::Unavailable;

/// A split as its owner sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitRun {
    pub id: RunId,
    pub trigger: Trigger,
    pub status: RunStatus,
    /// What percentages were taken of.
    pub base: Money,
    /// What could be shared out.
    pub available: Money,
    /// What stayed in the salary account.
    pub remainder: Money,
    /// Now in wallets.
    pub to_wallets: Money,
    /// Arrived at beneficiaries' banks.
    pub to_beneficiaries: Money,
    /// Still on its way to beneficiaries.
    pub on_the_way: Money,
    pub created_at: OffsetDateTime,
    pub finished_at: Option<OffsetDateTime>,
}

/// One rule's part in a split, as the rule was then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitStep {
    pub rule: RuleId,
    pub rule_name: String,
    pub priority: Priority,
    pub destination: Destination,
    /// As it's called now.
    pub destination_name: String,
    /// Zero when its share rounded down to nothing.
    pub requested: Money,
    /// When skipped for lack of money: what was left when its turn came.
    pub available: Option<Money>,
    pub status: StepStatus,
}

/// One rule's part in one split, for that rule's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleStep {
    pub run: RunId,
    pub trigger: Trigger,
    pub at: OffsetDateTime,
    pub requested: Money,
    pub available: Option<Money>,
    pub status: StepStatus,
}

pub trait SplitRuns: Send + Sync {
    /// The latest of a rule's steps, newest first, even once it's deleted. `None`: no such
    /// rule of theirs.
    fn rule_history(
        &self,
        user: UserId,
        rule: RuleId,
    ) -> impl Future<Output = Result<Option<Vec<RuleStep>>, Unavailable>> + Send;

    /// The latest ones, newest first.
    fn list(&self, user: UserId)
    -> impl Future<Output = Result<Vec<SplitRun>, Unavailable>> + Send;

    /// One of theirs, with its steps in the order they ran.
    fn find(
        &self,
        user: UserId,
        run: RunId,
    ) -> impl Future<Output = Result<Option<(SplitRun, Vec<SplitStep>)>, Unavailable>> + Send;
}

/// What "Run now" would do with what's in the salary account now. Nothing has moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// What's in the salary account: both what's shared out and what percentages are of.
    pub available: Money,
    pub remainder: Money,
    pub steps: Vec<SplitStep>,
}

#[derive(Debug, thiserror::Error)]
pub enum RunNowError {
    #[error("there's no salary account yet")]
    NoSalaryAccount,
    #[error("the salary account is empty")]
    NothingToSplit,
    #[error("no rule is active")]
    NoActiveRules,
    /// Money moved since the preview, so the user hasn't seen what this would do.
    #[error("the salary account's balance changed")]
    BalanceChanged,
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

pub trait RunNow: Send + Sync {
    fn preview(&self, user: UserId) -> impl Future<Output = Result<Preview, RunNowError>> + Send;

    /// Split what's in the salary account, but only if it's still `expected`.
    fn run_now(
        &self,
        user: UserId,
        expected: Money,
    ) -> impl Future<Output = Result<RunId, RunNowError>> + Send;
}
