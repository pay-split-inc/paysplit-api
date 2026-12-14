mod common;

use application::identity::otp::{OtpPurpose::ResetPassword, OtpStore};
use axum::{Router, http::StatusCode};
use common::{PASSWORD, app, check_request, new_email, otps, post_checked};
use domain::identity::UserId;
use infrastructure::postgres;
use secrecy::ExposeSecret;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const FORGOT: &str = "/v1/auth/forgot-password";
const RESET: &str = "/v1/auth/reset-password";
const LOG_IN: &str = "/v1/auth/login";
const NEW_PASSWORD: &str = "a-brand-new-long-secret";

/// An active account. Returns the app, its email and id.
async fn active_user(pool: &PgPool) -> (Router, String, Uuid) {
    postgres::migrate(pool).await.expect("migrations");
    let (app, email) = (app(pool.clone()), new_email());
    let account = json!({
        "first_name": "Ada",
        "last_name": "Obi",
        "email": email,
        "password": PASSWORD,
    });
    post_checked(&app, "/v1/auth/sign-up", &account).await;
    let id: Uuid = sqlx::query_scalar(
        "UPDATE users SET status = 'active', email_verified_at = now()
         WHERE email = $1::citext RETURNING id",
    )
    .bind(&email)
    .fetch_one(pool)
    .await
    .expect("one user");
    (app, email, id)
}

async fn reset_jobs(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT args->>'user_id' FROM river_job WHERE kind = 'send_password_reset_code'",
    )
    .fetch_all(pool)
    .await
    .expect("jobs")
}

#[sqlx::test(migrations = false)]
async fn a_forgotten_password_is_replaced_with_the_emailed_code(pool: PgPool) {
    let (app, email, id) = active_user(&pool).await;
    let (status, session) = post_checked(
        &app,
        LOG_IN,
        &json!({ "email": email, "password": PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    check_request("post", FORGOT, &json!({ "email": email }));
    let (status, body) = post_checked(&app, FORGOT, &json!({ "email": email })).await;
    assert_eq!(
        (status, body),
        (StatusCode::ACCEPTED, json!({ "status": "check_email" }))
    );
    assert_eq!(reset_jobs(&pool).await, [id.to_string()]);

    // What the job would email.
    let code = otps()
        .issue(ResetPassword, UserId(id))
        .await
        .expect("issued");
    let code = code.expose_secret().to_owned();

    let wrong_code = if code == "000000" { "111111" } else { "000000" };
    let wrong = json!({ "email": email, "code": wrong_code, "password": NEW_PASSWORD });
    let (status, body) = post_checked(&app, RESET, &wrong).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            &json!("incorrect_details")
        )
    );

    let weak = json!({ "email": email, "code": code, "password": "short" });
    let (status, body) = post_checked(&app, RESET, &weak).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["fields"][0]["field"], "password");

    let good = json!({ "email": email, "code": code, "password": NEW_PASSWORD });
    check_request("post", RESET, &good);
    let (status, body) = post_checked(&app, RESET, &good).await;
    assert_eq!(
        (status, body),
        (StatusCode::OK, json!({ "status": "password_reset" }))
    );

    // The code is used up, the old password is gone, and the old session has ended.
    let (status, _) = post_checked(&app, RESET, &good).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = post_checked(
        &app,
        LOG_IN,
        &json!({ "email": email, "password": PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = post_checked(
        &app,
        LOG_IN,
        &json!({ "email": email, "password": NEW_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sessions WHERE user_id = $1 AND revoked_reason = 'password_reset'",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .expect("counted");
    assert_eq!(live, 1);
    let old_token = session["access_token"].as_str().expect("token");
    let request = axum::http::Request::get("/v1/me")
        .header("authorization", format!("Bearer {old_token}"))
        .body(axum::body::Body::empty())
        .expect("valid");
    let response = tower::ServiceExt::oneshot(app.clone(), request)
        .await
        .expect("answer");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let events: Vec<String> = sqlx::query_scalar(
        "SELECT event_type FROM auth_events
         WHERE subject_user_id = $1 AND event_type LIKE 'password_reset%' ORDER BY created_at",
    )
    .bind(id)
    .fetch_all(&pool)
    .await
    .expect("events");
    assert_eq!(
        events,
        ["password_reset_requested", "password_reset_completed"]
    );
}

#[sqlx::test(migrations = false)]
async fn nobody_learns_which_addresses_have_accounts(pool: PgPool) {
    let (app, _, _) = active_user(&pool).await;
    let stranger = new_email();
    let (status, body) = post_checked(&app, FORGOT, &json!({ "email": stranger })).await;
    assert_eq!(
        (status, body),
        (StatusCode::ACCEPTED, json!({ "status": "check_email" }))
    );
    assert_eq!(reset_jobs(&pool).await, Vec::<String>::new());

    let guess = json!({ "email": stranger, "code": "123456", "password": NEW_PASSWORD });
    let (status, body) = post_checked(&app, RESET, &guess).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            &json!("incorrect_details")
        )
    );

    // A second request straight away waits.
    let (status, _) = post_checked(&app, FORGOT, &json!({ "email": stranger })).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}
