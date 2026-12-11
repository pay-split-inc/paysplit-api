//! Storage for wallets and beneficiaries.

mod beneficiaries;
mod wallets;

use application::Unavailable;
pub use beneficiaries::PostgresBeneficiaries;
use domain::identity::UserId;
use sqlx::PgConnection;
pub use wallets::PostgresWallets;

/// Make this user's other requests that call this wait for our transaction to end, so
/// that two at once can't both be the last one allowed.
async fn one_at_a_time(db: &mut PgConnection, user: UserId) -> Result<(), Unavailable> {
    sqlx::query("SELECT FROM users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(user.0)
        .execute(db)
        .await
        .map(|_| ())
        .map_err(Unavailable::new)
}
