//! Storage for wallets and beneficiaries.

mod beneficiaries;
mod wallets;

pub use beneficiaries::PostgresBeneficiaries;
pub use wallets::PostgresWallets;
