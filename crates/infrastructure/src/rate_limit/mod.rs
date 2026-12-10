#[allow(clippy::module_inception, reason = "the limiter is the whole module")]
mod rate_limit;

pub use rate_limit::{Attempt, RateLimiter};
