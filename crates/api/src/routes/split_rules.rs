use application::{
    splitting::rules::{Rule, RuleDetails, RuleError, Rules},
    verification::Verifications,
};
use axum::{Json, extract::State, http::StatusCode};
use domain::{
    destinations::{BeneficiaryId, WalletId},
    splitting::{Allocation, Destination, Percentage, Priority, RuleId},
    verification::KycStatus,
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
pub struct NewRule {
    name: String,
    destination: DestinationRequest,
    allocation: AllocationBody,
    priority: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleChange {
    name: String,
    allocation: AllocationBody,
    priority: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DestinationRequest {
    r#type: DestinationType,
    id: Uuid,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum DestinationType {
    Wallet,
    Beneficiary,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum AllocationBody {
    Fixed { amount_kobo: i64 },
    Percentage { basis_points: i64 },
}

#[derive(Debug, Serialize)]
pub struct RuleBody {
    id: Uuid,
    name: String,
    destination: DestinationBody,
    allocation: AllocationBody,
    priority: u8,
    status: &'static str,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Debug, Serialize)]
struct DestinationBody {
    r#type: DestinationType,
    id: Uuid,
    name: String,
    category: String,
}

#[derive(Debug, Serialize)]
pub struct RuleList {
    split_rules: Vec<RuleBody>,
}

/// `POST /v1/split-rules`
pub async fn create(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<NewRule>,
) -> Result<(StatusCode, Json<RuleBody>), ApiError> {
    let details = validate(&request.name, request.allocation, request.priority)?;
    let id = request.destination.id;
    
    let destination = match request.destination.r#type {
        DestinationType::Wallet => Destination::Wallet(WalletId(id)),
        DestinationType::Beneficiary => Destination::Beneficiary(BeneficiaryId(id)),
    };
    let rule = state.rules.create(identity.user, destination, &details);
    Ok((StatusCode::CREATED, Json(rule.await?.into())))
}

/// `GET /v1/split-rules`
pub async fn list(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<RuleList>, ApiError> {
    let rules = state.rules.list(identity.user).await?;
    let split_rules = rules.into_iter().map(RuleBody::from).collect();
    Ok(Json(RuleList { split_rules }))
}

/// `GET /v1/split-rules/{id}`
pub async fn find(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<Json<RuleBody>, ApiError> {
    let rule = state.rules.find(identity.user, RuleId(id)).await?;
    Ok(Json(rule.into()))
}

/// `PUT /v1/split-rules/{id}`
pub async fn update(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<RuleChange>,
) -> Result<Json<RuleBody>, ApiError> {
    let details = validate(&request.name, request.allocation, request.priority)?;
    let rule = state.rules.update(identity.user, RuleId(id), &details);
    Ok(Json(rule.await?.into()))
}

/// `POST /v1/split-rules/{id}/activate`
pub async fn activate(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<Json<RuleBody>, ApiError> {
    // Money only moves for verified people. Checked here, whatever the app shows.
    let kyc = state.verifications.find(identity.user).await?;
    if kyc.status != KycStatus::Approved {
        state.rules.find(identity.user, RuleId(id)).await?; // someone else's is still not found
        return Err(ApiError::KycRequired);
    }
    let rule = state.rules.activate(identity.user, RuleId(id)).await?;
    Ok(Json(rule.into()))
}

/// `POST /v1/split-rules/{id}/pause`
pub async fn pause(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<Json<RuleBody>, ApiError> {
    let rule = state.rules.pause(identity.user, RuleId(id)).await?;
    Ok(Json(rule.into()))
}

/// `DELETE /v1/split-rules/{id}`
pub async fn remove(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiError> {
    state.rules.remove(identity.user, RuleId(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Reports every bad field at once, not just the first.
fn validate(
    name: &str,
    allocation: AllocationBody,
    priority: i64,
) -> Result<RuleDetails, ApiError> {
    let name = fields::label("name", name);
    let allocation = match allocation {
        AllocationBody::Fixed { amount_kobo } => {
            fields::amount("amount_kobo", amount_kobo).map(Allocation::Fixed)
        }
        AllocationBody::Percentage { basis_points } => Percentage::from_basis_points(basis_points)
            .map(Allocation::Percentage)
            .map_err(|_| {
                let message = "Enter a percentage above 0, up to 100.";
                FieldError::new("basis_points", FieldCode::Invalid, message)
            }),
    };
    let priority = Priority::parse(priority).map_err(|_| {
        let message = "Choose a priority from 1 to 10.";
        FieldError::new("priority", FieldCode::Invalid, message)
    });

    match (name, allocation, priority) {
        (Ok(name), Ok(allocation), Ok(priority)) => Ok(RuleDetails {
            name,
            allocation,
            priority,
        }),
        (name, allocation, priority) => Err(ApiError::InvalidFields(fields::listed([
            name.err(),
            allocation.err(),
            priority.err(),
        ]))),
    }
}

impl From<Rule> for RuleBody {
    fn from(rule: Rule) -> Self {
        let (r#type, id) = match rule.destination {
            Destination::Wallet(id) => (DestinationType::Wallet, id.0),
            Destination::Beneficiary(id) => (DestinationType::Beneficiary, id.0),
        };
        Self {
            id: rule.id.0,
            name: rule.details.name.as_str().to_owned(),
            destination: DestinationBody {
                r#type,
                id,
                name: rule.destination_name,
                category: rule.destination_category,
            },
            allocation: match rule.details.allocation {
                Allocation::Fixed(amount) => AllocationBody::Fixed {
                    amount_kobo: amount.kobo(),
                },
                Allocation::Percentage(share) => AllocationBody::Percentage {
                    basis_points: share.basis_points().into(),
                },
            },
            priority: rule.details.priority.get(),
            status: rule.status.as_str(),
            created_at: rule.created_at,
        }
    }
}

impl From<RuleError> for ApiError {
    fn from(err: RuleError) -> Self {
        let destination = |code, message| {
            Self::InvalidFields(vec![FieldError::new("destination", code, message)])
        };
        match err {
            RuleError::NotFound => Self::NotFound,
            RuleError::NoSuchDestination => destination(
                FieldCode::Invalid,
                "Choose one of your wallets or beneficiaries.",
            ),
            RuleError::DestinationTaken => destination(
                FieldCode::Taken,
                "This already has a rule. Change that one instead.",
            ),
            RuleError::NotActive => Self::RuleNotActive,
            RuleError::Unavailable(err) => err.into(),
        }
    }
}
