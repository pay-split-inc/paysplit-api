//! Application layer: use cases, and the traits (ports) they need.
//! One module per bounded context, matching the domain.

pub mod destinations;
pub mod identity;
pub mod ledger;
pub mod notifications;
pub mod payouts;
pub mod salary;
pub mod splitting;
pub mod verification;
