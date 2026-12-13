//! Alerts about the user's money.

use application::notifications::{Notification, Notifications};
use axum::{
    Json,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use super::Route;
use crate::{AppState, error::ApiError, signed_in::SignedIn};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route {
            method: "get",
            path: "/v1/notifications",
            handler: get(list),
        },
        Route {
            method: "post",
            path: "/v1/notifications/read",
            handler: post(read_all),
        },
    ]
}

#[derive(Debug, Serialize)]
struct NotificationBody {
    id: Uuid,
    kind: &'static str,
    title: String,
    body: String,
    link: String,
    #[serde(with = "time::serde::rfc3339::option")]
    read_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Debug, Serialize)]
struct InboxBody {
    unread_count: u32,
    notifications: Vec<NotificationBody>,
}

impl From<Notification> for NotificationBody {
    fn from(note: Notification) -> Self {
        Self {
            id: note.id.0,
            kind: note.kind.as_str(),
            title: note.title,
            body: note.body,
            link: note.link,
            read_at: note.read_at,
            created_at: note.created_at,
        }
    }
}

/// `GET /v1/notifications`
async fn list(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<InboxBody>, ApiError> {
    let inbox = state.notifications.inbox(identity.user).await?;
    Ok(Json(InboxBody {
        unread_count: inbox.unread,
        notifications: inbox
            .latest
            .into_iter()
            .map(NotificationBody::from)
            .collect(),
    }))
}

/// `POST /v1/notifications/read`
async fn read_all(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiError> {
    state.notifications.read_all(identity.user).await?;
    Ok(StatusCode::NO_CONTENT)
}
