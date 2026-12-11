use domain::{
    identity::UserId,
    splitting::{Allocation, Destination, Priority, RuleId, RuleName, RuleStatus},
};
use time::OffsetDateTime;

use crate::Unavailable;

/// What its owner may change. Not the destination: that takes a new rule.
#[derive(Debug, Clone)]
pub struct RuleDetails {
    pub name: RuleName,
    pub allocation: Allocation,
    pub priority: Priority,
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub id: RuleId,
    pub details: RuleDetails,
    pub destination: Destination,
    pub destination_name: String,
    pub destination_category: String,
    pub status: RuleStatus,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, thiserror::Error)]
pub enum RuleError {
    /// It doesn't exist, was removed, or is someone else's.
    #[error("no such rule")]
    NotFound,
    /// The same, about the wallet or beneficiary.
    #[error("no such destination")]
    NoSuchDestination,
    #[error("the destination already has a rule")]
    DestinationTaken,
    /// A draft can't be paused.
    #[error("the rule isn't active")]
    NotActive,
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

pub trait Rules: Send + Sync {
    /// The new rule is a draft.
    fn create(
        &self,
        user: UserId,
        destination: Destination,
        details: &RuleDetails,
    ) -> impl Future<Output = Result<Rule, RuleError>> + Send;

    /// In the order they run.
    fn list(&self, user: UserId) -> impl Future<Output = Result<Vec<Rule>, Unavailable>> + Send;

    fn find(
        &self,
        user: UserId,
        rule: RuleId,
    ) -> impl Future<Output = Result<Rule, RuleError>> + Send;

    fn update(
        &self,
        user: UserId,
        rule: RuleId,
        details: &RuleDetails,
    ) -> impl Future<Output = Result<Rule, RuleError>> + Send;

    /// Turn it on, for the first time or again.
    fn activate(
        &self,
        user: UserId,
        rule: RuleId,
    ) -> impl Future<Output = Result<Rule, RuleError>> + Send;

    fn pause(
        &self,
        user: UserId,
        rule: RuleId,
    ) -> impl Future<Output = Result<Rule, RuleError>> + Send;

    fn remove(
        &self,
        user: UserId,
        rule: RuleId,
    ) -> impl Future<Output = Result<(), RuleError>> + Send;
}
