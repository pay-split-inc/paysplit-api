use application::{
    admin::AdminStore,
    identity::{activity::Activity, profile::Profiles},
};
use axum::{Json, extract::State};
use domain::identity::{Country, Phone};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    signed_in::SignedIn,
};

#[derive(Debug, Serialize)]
pub struct Me {
    id: Uuid,
    email: String,
    first_name: String,
    last_name: String,
    country: Option<String>,
    phone: Option<String>,
    /// `admin` opens the admin area in the web app.
    role: &'static str,
}

/// `GET /v1/me`
pub async fn me(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<Me>, ApiError> {
    let profile = state.profiles.own(identity.user).await?;
    let profile = profile.ok_or(ApiError::Unauthenticated)?;
    let admin = state.admin.is_admin(identity.user).await?;
    Ok(Json(Me {
        role: if admin { "admin" } else { "user" },
        id: profile.id.0,
        email: profile.email,
        first_name: profile.first_name,
        last_name: profile.last_name,
        country: profile.country,
        phone: profile.phone,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactRequest {
    country: String,
    phone: String,
}

/// `PUT /v1/me/profile`
pub async fn set_contact(
    signed_in: SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<ContactRequest>,
) -> Result<Json<Me>, ApiError> {
    let country = Country::parse(&request.country)
        .map_err(|_| FieldError::new("country", FieldCode::Invalid, "Choose a country."));
    let phone = country.as_ref().ok().map(|country| {
        Phone::parse(&request.phone, country).map_err(|_| {
            let message = "Enter a mobile number for that country.";
            FieldError::new("phone", FieldCode::Invalid, message)
        })
    });
    let (country, phone) = match (country, phone) {
        (Ok(country), Some(Ok(phone))) => (country, phone),
        (country, phone) => {
            let fields = [country.err(), phone.and_then(Result::err)]
                .into_iter()
                .flatten();
            return Err(ApiError::InvalidFields(fields.collect()));
        }
    };

    let user = signed_in.0.user;
    state.profiles.set_contact(user, &country, &phone).await?;
    me(signed_in, State(state)).await
}

#[derive(Debug, Serialize)]
struct EventBody {
    event: String,
    outcome: String,
    reason: Option<String>,
    ip: Option<String>,
    user_agent: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Debug, Serialize)]
pub struct ActivityBody {
    events: Vec<EventBody>,
}

/// `GET /v1/me/activity`
pub async fn activity(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<ActivityBody>, ApiError> {
    let events = state.profiles.recent(identity.user).await?;
    let events = events.into_iter().map(|event| EventBody {
        event: event.kind,
        outcome: event.outcome,
        reason: event.reason,
        ip: event.ip,
        user_agent: event.user_agent,
        created_at: event.at,
    });
    Ok(Json(ActivityBody {
        events: events.collect(),
    }))
}
