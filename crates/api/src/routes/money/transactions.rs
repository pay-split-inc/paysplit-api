use application::ledger::{Movement, Movements};
use axum::{Json, extract::State};
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{AppState, error::ApiError, signed_in::SignedIn};

#[derive(Debug, Serialize)]
pub struct TransactionBody {
    id: Uuid,
    kind: &'static str,
    amount_kobo: i64,
    wallet_name: Option<String>,
    beneficiary_name: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Debug, Serialize)]
pub struct TransactionList {
    transactions: Vec<TransactionBody>,
}

impl From<Movement> for TransactionBody {
    fn from(movement: Movement) -> Self {
        Self {
            id: movement.id.0,
            kind: movement.kind.as_str(),
            amount_kobo: movement.amount.kobo(),
            wallet_name: movement.wallet,
            beneficiary_name: movement.beneficiary,
            created_at: movement.created_at,
        }
    }
}

/// `GET /v1/transactions`
pub async fn list(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<TransactionList>, ApiError> {
    let movements = state.movements.list(identity.user).await?;
    let transactions = movements.into_iter().map(TransactionBody::from).collect();
    Ok(Json(TransactionList { transactions }))
}
