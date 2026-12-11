//! Storage for split rules.

mod rules;

use application::Unavailable;
use domain::splitting::Destination;
pub use rules::PostgresRules;
use sqlx::PgConnection;
use uuid::Uuid;

/// Is there a rule that sends money there? Call `one_at_a_time` first, or one may be
/// added straight after.
pub(crate) async fn has_rule(
    db: &mut PgConnection,
    destination: Destination,
) -> Result<bool, Unavailable> {
    let (wallet, beneficiary) = columns(destination);
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM split_rules
                        WHERE (wallet_id = $1 OR beneficiary_id = $2) AND removed_at IS NULL)",
    )
    .bind(wallet)
    .bind(beneficiary)
    .fetch_one(db)
    .await
    .map_err(Unavailable::new)
}

/// `wallet_id` and `beneficiary_id`.
fn columns(destination: Destination) -> (Option<Uuid>, Option<Uuid>) {
    match destination {
        Destination::Wallet(id) => (Some(id.0), None),
        Destination::Beneficiary(id) => (None, Some(id.0)),
    }
}
