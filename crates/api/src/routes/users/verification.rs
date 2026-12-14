use application::verification::{
    KycError, Selfie, Verification, Verifications, submit_number, submit_selfie,
};
use axum::{Json, extract::State};
use base64::{Engine, engine::general_purpose::STANDARD};
use domain::verification::{IdNumber, IdType, SelfieProblem};
use serde::{Deserialize, Serialize};

use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    limits::enforce,
    signed_in::SignedIn,
};

/// Larger bodies are allowed here than anywhere else.
pub const SELFIE_PATH: &str = "/v1/verification/selfie";

#[derive(Debug, Serialize)]
pub struct VerificationBody {
    status: &'static str,
    id_type: Option<&'static str>,
    masked_id: Option<String>,
    /// Why the last selfie wasn't accepted.
    problem: Option<&'static str>,
    selfie_tries_left: u32,
}

// No `Debug`: it holds an identity number.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumberRequest {
    id_type: String,
    number: String,
}

// No `Debug`: it holds a face.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelfieRequest {
    image: String,
}

impl std::fmt::Debug for NumberRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NumberRequest")
    }
}

impl std::fmt::Debug for SelfieRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SelfieRequest")
    }
}

/// `GET /v1/verification`
pub async fn status(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<VerificationBody>, ApiError> {
    let found = state.verifications.find(identity.user).await?;

    Ok(Json(body(&state, &found)))
}

/// `POST /v1/verification/identity`
pub async fn identity(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<NumberRequest>,
) -> Result<Json<VerificationBody>, ApiError> {
    let id_type = IdType::parse(&request.id_type)
        .map_err(|_| FieldError::new("id_type", FieldCode::Invalid, "Choose BVN or NIN."));

    let number = IdNumber::parse(&request.number).map_err(|_| {
        FieldError::new(
            "number",
            FieldCode::Invalid,
            "Enter the 11 digits of the number.",
        )
    });

    let (id_type, number) = match (id_type, number) {
        (Ok(id_type), Ok(number)) => (id_type, number),
        (id_type, number) => {
            let fields = [id_type.err(), number.err()].into_iter().flatten();
            return Err(ApiError::InvalidFields(fields.collect()));
        }
    };

    limit(&state, identity.user.0).await?;

    let (store, checker) = (&state.verifications, &state.dojah);

    let found = submit_number(store, checker, identity.user, id_type, &number).await?;

    Ok(Json(body(&state, &found)))
}

/// `POST /v1/verification/selfie`
pub async fn selfie(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<SelfieRequest>,
) -> Result<Json<VerificationBody>, ApiError> {
    let selfie = image(&request.image)?;
    limit(&state, identity.user.0).await?;
    let (store, checker, tries) = (
        &state.verifications,
        &state.dojah,
        state.kyc.max_selfie_tries,
    );
    let found = submit_selfie(store, checker, identity.user, &selfie, tries).await?;
    Ok(Json(body(&state, &found)))
}

/// Each check costs us money, so they're limited per person.
async fn limit(state: &AppState, user: uuid::Uuid) -> Result<(), ApiError> {
    let subject = user.to_string();

    enforce(&state.limiter, "kyc-check", &subject, state.kyc.checks).await
}

/// A JPEG or PNG, as base64 with or without a `data:` prefix.
fn image(raw: &str) -> Result<Selfie, ApiError> {
    let bad = || {
        let message = "Send a JPEG or PNG photo.";
        ApiError::InvalidFields(vec![FieldError::new("image", FieldCode::Invalid, message)])
    };
    let data = raw.split_once(";base64,").map_or(raw, |(_, data)| data);
    let bytes = STANDARD.decode(data).map_err(|_| bad())?;
    let picture = bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || bytes.starts_with(b"\x89PNG");
    if !picture {
        return Err(bad());
    }
    Ok(Selfie(data.to_owned().into()))
}

pub(crate) fn body(state: &AppState, found: &Verification) -> VerificationBody {
    VerificationBody {
        status: found.status.as_str(),
        id_type: found.id_type.map(IdType::as_str),
        masked_id: found
            .id_last4
            .as_ref()
            .map(|last4| format!("*******{last4}")),
        problem: found.problem.map(SelfieProblem::as_str),
        selfie_tries_left: state
            .kyc
            .max_selfie_tries
            .saturating_sub(found.selfie_tries),
    }
}

impl From<KycError> for ApiError {
    fn from(err: KycError) -> Self {
        match err {
            KycError::ProfileIncomplete => Self::ProfileIncomplete,
            KycError::NoSuchNumber => Self::InvalidFields(vec![FieldError::new(
                "number",
                FieldCode::Invalid,
                "We can't find that number. Check it and try again.",
            )]),
            KycError::NumberFirst => Self::IdentityFirst,
            KycError::Finished => Self::VerificationFinished,
            KycError::Unavailable(err) => err.into(),
        }
    }
}
