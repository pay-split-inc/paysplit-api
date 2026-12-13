use application::destinations::beneficiaries::{
    Beneficiaries, Beneficiary, BeneficiaryDetails, BeneficiaryError,
};
use axum::{Json, extract::State, http::StatusCode};
use domain::destinations::{BankAccount, BeneficiaryCategory, BeneficiaryId};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use super::banks::{self, AccountRequest};
use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    fields,
    path_id::PathId,
    signed_in::SignedIn,
};

// No `Debug`: these hold account numbers.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewBeneficiary {
    name: String,
    category: String,
    narration: Option<String>,
    account: AccountRequest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BeneficiaryChange {
    name: String,
    category: String,
    narration: Option<String>,
    /// Left out: keep the one they have.
    account: Option<AccountRequest>,
}

#[derive(Debug, Serialize)]
pub struct BeneficiaryBody {
    id: Uuid,
    name: String,
    category: &'static str,
    narration: Option<String>,
    bank_code: String,
    bank_name: String,
    masked_account_number: String,
    account_name: String,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Debug, Serialize)]
pub struct BeneficiaryList {
    beneficiaries: Vec<BeneficiaryBody>,
}

/// `POST /v1/beneficiaries`
pub async fn create(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<NewBeneficiary>,
) -> Result<(StatusCode, Json<BeneficiaryBody>), ApiError> {
    let details = details(
        &request.name,
        &request.category,
        request.narration.as_deref(),
    );
    let (details, account) = match (details, banks::validate(&request.account)) {
        (Ok(details), Ok(account)) => (details, account),
        (details, account) => return Err(bad(details.err(), account.err())),
    };

    let account = banks::verify(&state, identity.user, account).await?;
    let all = &state.beneficiaries;
    let made = all.create(identity.user, &details, &account).await?;
    Ok((StatusCode::CREATED, Json(made.into())))
}

/// `GET /v1/beneficiaries`
pub async fn list(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<BeneficiaryList>, ApiError> {
    let found = state.beneficiaries.list(identity.user).await?;

    let beneficiaries = found.into_iter().map(BeneficiaryBody::from).collect();
    Ok(Json(BeneficiaryList { beneficiaries }))
}

/// `GET /v1/beneficiaries/{id}`
pub async fn find(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<Json<BeneficiaryBody>, ApiError> {
    let found = state.beneficiaries.find(identity.user, BeneficiaryId(id));
    Ok(Json(found.await?.into()))
}

/// `PUT /v1/beneficiaries/{id}`
pub async fn update(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<BeneficiaryChange>,
) -> Result<Json<BeneficiaryBody>, ApiError> {
    let details = details(
        &request.name,
        &request.category,
        request.narration.as_deref(),
    );
    let account: Result<Option<BankAccount>, _> =
        request.account.as_ref().map(banks::validate).transpose();

    let (details, account) = match (details, account) {
        (Ok(details), Ok(account)) => (details, account),
        (details, account) => return Err(bad(details.err(), account.err())),
    };

    let (all, user, id) = (&state.beneficiaries, identity.user, BeneficiaryId(id));
    let account = match account {
        Some(account) => {
            all.find(user, id).await?; // don't ask the bank on behalf of nobody
            Some(banks::verify(&state, user, account).await?)
        }
        None => None,
    };
    
    let updated = all.update(user, id, &details, account.as_ref()).await?;
    Ok(Json(updated.into()))
}

/// `DELETE /v1/beneficiaries/{id}`
pub async fn remove(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiError> {
    let id = BeneficiaryId(id);
    state.beneficiaries.remove(identity.user, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn details(
    name: &str,
    category: &str,
    narration: Option<&str>,
) -> Result<BeneficiaryDetails, Vec<FieldError>> {
    let name = fields::label("name", name);

    let category = BeneficiaryCategory::parse(category).map_err(|_| {
        let message = "Choose one of the categories.";
        FieldError::new("category", FieldCode::Invalid, message)
    });

    let narration = fields::optional_label("narration", narration);

    match (name, category, narration) {
        (Ok(name), Ok(category), Ok(narration)) => Ok(BeneficiaryDetails {
            name,
            category,
            narration,
        }),
        (name, category, narration) => Err(fields::listed([
            name.err(),
            category.err(),
            narration.err(),
        ])),
    }
}

/// Reports every bad field at once, not just the first.
fn bad(details: Option<Vec<FieldError>>, account: Option<Vec<FieldError>>) -> ApiError {
    let all = details.into_iter().chain(account).flatten();
    ApiError::InvalidFields(all.collect())
}

impl From<Beneficiary> for BeneficiaryBody {
    fn from(beneficiary: Beneficiary) -> Self {
        let Beneficiary {
            details, account, ..
        } = beneficiary;
        Self {
            id: beneficiary.id.0,
            name: details.name.as_str().to_owned(),
            category: details.category.as_str(),
            narration: details.narration.map(|text| text.as_str().to_owned()),
            bank_code: account.account.bank.as_str().to_owned(),
            bank_name: account.bank_name,
            masked_account_number: account.account.number.masked(),
            account_name: account.account_name,
            created_at: beneficiary.created_at,
        }
    }
}

impl From<BeneficiaryError> for ApiError {
    fn from(err: BeneficiaryError) -> Self {
        match err {
            BeneficiaryError::NotFound => Self::NotFound,
            BeneficiaryError::AccountTaken => Self::InvalidFields(vec![FieldError::new(
                "account_number",
                FieldCode::Taken,
                "You already have a beneficiary with that account.",
            )]),
            BeneficiaryError::HasRule => Self::HasRule,
            BeneficiaryError::TooMany => Self::LimitReached,
            BeneficiaryError::Unavailable(err) => err.into(),
        }
    }
}
