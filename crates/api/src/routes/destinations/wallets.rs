use application::destinations::wallets::{
    Direction, Wallet, WalletDetails, WalletError, WalletHistory, WalletMovement, Wallets,
};
use axum::{Json, extract::State, http::StatusCode};
use domain::{
    destinations::{WalletCategory, WalletId},
    shared::amount::Amount,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    fields,
    path_id::PathId,
    signed_in::SignedIn,
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalletRequest {
    name: String,
    category: String,
    target_kobo: Option<i64>,
    description: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct WalletBody {
    id: Uuid,
    name: String,
    category: &'static str,
    target_kobo: Option<i64>,
    description: Option<String>,
    balance_kobo: i64,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Debug, Serialize)]
pub struct WalletList {
    wallets: Vec<WalletBody>,
}

#[derive(Debug, Serialize)]
pub struct WalletHistoryBody {
    #[serde(flatten)]
    wallet: WalletBody,
    total_in_kobo: i64,
    total_out_kobo: i64,
    recent: Vec<MovementBody>,
}

#[derive(Debug, Serialize)]
struct MovementBody {
    transaction_id: Uuid,
    direction: &'static str,
    amount_kobo: i64,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
}

/// `POST /v1/wallets`
pub async fn create(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<WalletRequest>,
) -> Result<(StatusCode, Json<WalletBody>), ApiError> {
    let details = validate(&request)?;
    let wallet = state.wallets.create(identity.user, &details).await?;
    Ok((StatusCode::CREATED, Json(wallet.into())))
}

/// `GET /v1/wallets`
pub async fn list(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<WalletList>, ApiError> {
    let wallets = state.wallets.list(identity.user).await?;

    let wallets = wallets.into_iter().map(WalletBody::from).collect();
    Ok(Json(WalletList { wallets }))
}

/// `GET /v1/wallets/{id}`
pub async fn find(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<Json<WalletHistoryBody>, ApiError> {
    let history = state.wallets.find(identity.user, WalletId(id)).await?;
    Ok(Json(history.into()))
}

/// `PUT /v1/wallets/{id}`
pub async fn update(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<WalletRequest>,
) -> Result<Json<WalletBody>, ApiError> {
    let (wallets, details) = (&state.wallets, validate(&request)?);

    let wallet = wallets
        .update(identity.user, WalletId(id), &details)
        .await?;

    Ok(Json(wallet.into()))
}

/// `DELETE /v1/wallets/{id}`
pub async fn remove(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiError> {
    state.wallets.remove(identity.user, WalletId(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WithdrawRequest {
    amount_kobo: i64,
    request_id: Uuid,
}

/// `POST /v1/wallets/{id}/withdraw`
pub async fn withdraw(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<WithdrawRequest>,
) -> Result<Json<WalletBody>, ApiError> {
    let amount = Amount::from_kobo(request.amount_kobo).map_err(|_| {
        let message = "Enter an amount from ₦0.01 to ₦100,000,000,000.";
        ApiError::InvalidFields(vec![FieldError::new(
            "amount_kobo",
            FieldCode::Invalid,
            message,
        )])
    })?;
    let wallets = &state.wallets;
    let wallet = wallets.withdraw(identity.user, WalletId(id), amount, request.request_id);
    Ok(Json(wallet.await?.into()))
}

/// Reports every bad field at once, not just the first.
fn validate(request: &WalletRequest) -> Result<WalletDetails, ApiError> {
    let name = fields::label("name", &request.name);
    let category = WalletCategory::parse(&request.category).map_err(|_| {
        FieldError::new(
            "category",
            FieldCode::Invalid,
            "Choose one of the categories.",
        )
    });

    let target = request
        .target_kobo
        .map(|kobo| fields::amount("target_kobo", kobo))
        .transpose();
    let description = fields::optional_label("description", request.description.as_deref());

    match (name, category, target, description) {
        (Ok(name), Ok(category), Ok(target), Ok(description)) => Ok(WalletDetails {
            name,
            category,
            target,
            description,
        }),
        (name, category, target, description) => Err(ApiError::InvalidFields(fields::listed([
            name.err(),
            category.err(),
            target.err(),
            description.err(),
        ]))),
    }
}

impl From<Wallet> for WalletBody {
    fn from(wallet: Wallet) -> Self {
        let details = wallet.details;
        Self {
            id: wallet.id.0,
            name: details.name.as_str().to_owned(),
            category: details.category.as_str(),
            target_kobo: details.target.map(Amount::kobo),
            description: details.description.map(|text| text.as_str().to_owned()),
            balance_kobo: wallet.balance.kobo(),
            created_at: wallet.created_at,
        }
    }
}

impl From<WalletHistory> for WalletHistoryBody {
    fn from(history: WalletHistory) -> Self {
        let recent = history.recent.into_iter().map(MovementBody::from);
        Self {
            wallet: history.wallet.into(),
            total_in_kobo: history.total_in.kobo(),
            total_out_kobo: history.total_out.kobo(),
            recent: recent.collect(),
        }
    }
}

impl From<WalletMovement> for MovementBody {
    fn from(movement: WalletMovement) -> Self {
        Self {
            transaction_id: movement.transaction.0,
            direction: match movement.direction {
                Direction::In => "in",
                Direction::Out => "out",
            },
            amount_kobo: movement.amount.kobo(),
            at: movement.at,
        }
    }
}

impl From<WalletError> for ApiError {
    fn from(err: WalletError) -> Self {
        match err {
            WalletError::NotFound => Self::NotFound,
            WalletError::NameTaken => Self::InvalidFields(vec![FieldError::new(
                "name",
                FieldCode::Taken,
                "You already have a wallet with that name.",
            )]),
            WalletError::TooMany => Self::LimitReached,
            WalletError::HasRule => Self::HasRule,
            WalletError::NotEmpty => Self::WalletNotEmpty,
            WalletError::NotEnough => Self::NotEnoughMoney,
            WalletError::RequestReused => Self::RequestReused,
            WalletError::Unavailable(err) => err.into(),
        }
    }
}
