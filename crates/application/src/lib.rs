//! Application layer: use cases, and the traits (ports) they need.
//! One module per bounded context, matching the domain.

pub mod admin;
pub mod destinations;
pub mod identity;
pub mod ledger;
pub mod notifications;
pub mod payouts;
pub mod salary;
pub mod splitting;
pub mod verification;

/// Something we depend on, such as Redis, didn't answer.
#[derive(Debug, thiserror::Error)]
#[error("a service we depend on is unavailable")]
pub struct Unavailable(#[source] Box<dyn std::error::Error + Send + Sync>);

impl Unavailable {
    pub fn new(cause: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self(Box::new(cause))
    }
}
