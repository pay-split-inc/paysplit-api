//! Storage for split rules, and carrying out splits.

mod history;
mod rules;
mod run_now;
pub(crate) mod runs;

use application::Unavailable;
use domain::{
    destinations::{BeneficiaryId, WalletId},
    shared::amount::Amount,
    splitting::{Allocation, Destination, Percentage},
};
pub use history::PostgresSplitHistory;
pub use rules::PostgresRules;
pub use run_now::PostgresRunNow;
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

/// Postgres doesn't allow it, so this shouldn't happen.
#[derive(Debug, thiserror::Error)]
#[error("a saved rule has no destination or amount, or two")]
struct BrokenRule;

/// From `wallet_id` and `beneficiary_id`.
fn destination(
    wallet: Option<Uuid>,
    beneficiary: Option<Uuid>,
) -> Result<Destination, Unavailable> {
    match (wallet, beneficiary) {
        (Some(id), None) => Ok(Destination::Wallet(WalletId(id))),
        (None, Some(id)) => Ok(Destination::Beneficiary(BeneficiaryId(id))),
        _ => Err(Unavailable::new(BrokenRule)),
    }
}

/// From `fixed_kobo` and `basis_points`.
fn allocation(fixed: Option<i64>, basis_points: Option<i32>) -> Result<Allocation, Unavailable> {
    match (fixed, basis_points) {
        (Some(kobo), None) => {
            let amount = Amount::from_kobo(kobo).map_err(Unavailable::new)?;
            Ok(Allocation::Fixed(amount))
        }
        (None, Some(points)) => {
            let share = Percentage::from_basis_points(points.into());
            Ok(Allocation::Percentage(share.map_err(Unavailable::new)?))
        }
        _ => Err(Unavailable::new(BrokenRule)),
    }
}
