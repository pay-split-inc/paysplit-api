mod common;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use common::{PASSWORD, app, check_response, new_email, new_ip, post, post_checked, read};
use infrastructure::postgres;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const ACTIVITY: &str = "/v1/me/activity";

/// An active account. Its email.
async fn account(app: &Router, pool: &PgPool) -> String {
    let email = new_email();
    let details =
        json!({ "first_name": "Ada", "last_name": "Obi", "email": email, "password": PASSWORD });
    post_checked(app, "/v1/auth/sign-up", &details).await;
    sqlx::query(
        "UPDATE users SET status = 'active', email_verified_at = now() WHERE email = $1::citext",
    )
    .bind(&email)
    .execute(pool)
    .await
    .expect("activated");
    email
}

async fn activity(app: &Router, token: &str) -> (StatusCode, Value) {
    let request = Request::get(ACTIVITY)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("valid");
    let (status, body) = read(app.clone().oneshot(request).await.expect("answer")).await;
    check_response("get", ACTIVITY, status, &body);
    (status, body)
}

#[sqlx::test(migrations = false)]
async fn a_user_sees_their_own_security_activity(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let email = account(&app, &pool).await;
    let ip = new_ip();

    let wrong = json!({ "email": email, "password": "not-the-password-at-all" });
    let response = post(&app, "/v1/auth/login", ip, &wrong).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let right = json!({ "email": email, "password": PASSWORD });
    let (status, bearer) = read(post(&app, "/v1/auth/login", ip, &right).await).await;
    assert_eq!(status, StatusCode::OK);
    let token = bearer["access_token"].as_str().expect("token");

    let (status, body) = activity(&app, token).await;
    assert_eq!(status, StatusCode::OK);
    let events = body["events"].as_array().expect("events");
    let kinds: Vec<&str> = events
        .iter()
        .filter_map(|event| event["event"].as_str())
        .collect();
    assert!(
        kinds.contains(&"login_success") && kinds.contains(&"login_failure"),
        "{kinds:?}"
    );
    let failure = events
        .iter()
        .find(|event| event["event"] == "login_failure")
        .expect("there");
    assert_eq!(failure["outcome"], "failure");
    assert_eq!(failure["ip"], ip.to_string());
    assert_eq!(failure["user_agent"], "Firefox");

    // Someone else sees only their own.
    let other = account(&app, &pool).await;
    let details = json!({ "email": other, "password": PASSWORD });
    let (_, theirs) = read(post(&app, "/v1/auth/login", new_ip(), &details).await).await;
    let (_, body) = activity(&app, theirs["access_token"].as_str().expect("token")).await;
    let failures = body["events"].as_array().expect("events").iter();
    assert_eq!(
        failures
            .filter(|event| event["event"] == "login_failure")
            .count(),
        0
    );

    let (status, _) = activity(&app, "not-a-token").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
