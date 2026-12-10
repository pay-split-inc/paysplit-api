//! Domain layer: PaySplit's business rules, one module per bounded context.
//! Nothing here may know about the web, the database or a provider.

pub mod destinations;
pub mod identity;
pub mod ledger;
pub mod notifications;
pub mod payouts;
pub mod salary;
pub mod shared;
pub mod splitting;
pub mod verification;
