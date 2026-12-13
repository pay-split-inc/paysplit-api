//! Bank transfers to beneficiaries.

use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PayoutId(pub Uuid);
