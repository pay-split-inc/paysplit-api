//! Split rules, the split engine and its executions.

mod rule;

pub use rule::{
    Allocation, Destination, InvalidPercentage, InvalidPriority, Percentage, Priority, RuleId,
    RuleName, RuleStatus, UnknownRuleStatus,
};
