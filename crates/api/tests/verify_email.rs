mod common;

use application::identity::otp::{OtpPurpose::VerifyEmail, OtpStore};
use axum::{Router, http::StatusCode};
use common::{
    app, app_with, check_request, new_email, new_ip, otps, post, post_checked, read,
    unreachable_pool,
};
use domain::identity::UserId;
use infrastructure::postgres;
use secrecy::ExposeSecret;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const VERIFY: &str = "/v1/auth/verify-email";
const RESEND: &str = "/v1/auth/resend-code";
const PASSWORD: &str = "plum-tiger-90";

fn details(email: &str, code: &str) -> Value {
    json!({ "email": email, "password": PASSWORD, "code": code })
}

/// Sign someone up. Returns the app, their email, and the code they were sent.
async fn sign_up(pool: &PgPool) -> (Router, String, String) {
    postgres::migrate(pool).await.expect("migrations");
    let (app, email) = (app(pool.clone()), new_email());
    let account = json!({
        "first_name": "Ada",
        "last_name": "Obi",
        "email": email,
        "password": PASSWORD,
    });
    let (status, _) = post_checked(&app, "/v1/auth/sign-up", &account).await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1::citext")
        .bind(&email)
        .fetch_one(pool)
        .await
        .expect("one user");
    let code = otps().issue(VerifyEmail, UserId(id)).await.expect("issued");
    (app, email, code.expose_secret().to_owned())
}

/// Six digits, but not these ones.
fn wrong(code: &str) -> &'static str {
    if code == "000000" { "111111" } else { "000000" }
}

async fn user(pool: &PgPool) -> (String, bool) {
    sqlx::query_as("SELECT status, email_verified_at IS NOT NULL FROM users")
        .fetch_one(pool)
        .await
        .expect("one user")
}

async fn jobs(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM river_job WHERE kind = 'send_verification_code'")
        .fetch_one(pool)
        .await
        .expect("count")
}

async fn suspend(pool: &PgPool) {
    let suspend = sqlx::query("UPDATE users SET status = 'suspended'");
    suspend.execute(pool).await.expect("suspended");
}

#[sqlx::test(migrations = false)]
async fn the_right_details_make_the_account_active(pool: PgPool) {
    let (app, email, code) = sign_up(&pool).await;
    let details = details(&email, &code);
    check_request("post", VERIFY, &details);

    let (status, _) = post_checked(&app, VERIFY, &details).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(user(&pool).await, ("active".to_owned(), true));
    let events: Vec<String> =
        sqlx::query_scalar("SELECT event_type FROM auth_events ORDER BY created_at")
            .fetch_all(&pool)
            .await
            .expect("events");
    assert_eq!(events, ["registration_started", "email_verified"]);

    let (again, _) = post_checked(&app, VERIFY, &details).await;
    assert_eq!(again, StatusCode::OK, "safe to repeat");
}

#[sqlx::test(migrations = false)]
async fn every_wrong_detail_gets_the_same_answer(pool: PgPool) {
    let (app, email, code) = sign_up(&pool).await;
    let mut wrong_password = details(&email, &code);
    wrong_password["password"] = json!("plum-tiger-91");

    let mut answers = Vec::new();
    for bad in [
        wrong_password,
        details(&email, wrong(&code)),
        details(&new_email(), &code),
    ] {
        let (status, body) = post_checked(&app, VERIFY, &bad).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        answers.push(body);
    }

    assert_eq!(answers[0]["error"]["code"], "incorrect_details");
    assert!(answers.iter().all(|answer| *answer == answers[0]));
    assert_eq!(user(&pool).await, ("pending".to_owned(), false));

    let (status, _) = post_checked(&app, VERIFY, &details(&email, &code)).await;
    assert_eq!(status, StatusCode::OK, "a wrong try didn't use up the code");
}

#[sqlx::test(migrations = false)]
async fn a_suspended_user_stays_suspended(pool: PgPool) {
    let (app, email, code) = sign_up(&pool).await;
    suspend(&pool).await;

    let (status, body) = post_checked(&app, VERIFY, &details(&email, &code)).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "incorrect_details");
    assert_eq!(user(&pool).await.0, "suspended");
}

#[sqlx::test(migrations = false)]
async fn too_many_wrong_tries_lock_the_address_out(pool: PgPool) {
    let (app, email, code) = sign_up(&pool).await;

    for email in [email, new_email()] {
        for attempt in 1..=5 {
            let bad = details(&email, wrong(&code));
            let (status, body) = post_checked(&app, VERIFY, &bad).await;
            let expected = match attempt {
                5 => (StatusCode::TOO_MANY_REQUESTS, "locked"),
                _ => (StatusCode::UNPROCESSABLE_ENTITY, "incorrect_details"),
            };
            assert_eq!(
                (status, body["error"]["code"].as_str()),
                (expected.0, Some(expected.1))
            );
        }

        // Even the right details, from somewhere else.
        let response = post(&app, VERIFY, new_ip(), &details(&email, &code)).await;
        let wait = response.headers()["retry-after"].to_str().expect("text");
        let wait: u64 = wait.parse().expect("seconds");
        assert!((800..=901).contains(&wait), "{wait}");
        let (_, body) = read(response).await;
        assert_eq!(body["error"]["code"], "locked");
    }
    assert_eq!(user(&pool).await.0, "pending");
}

#[sqlx::test(migrations = false)]
async fn a_success_forgets_earlier_failures(pool: PgPool) {
    let (app, email, code) = sign_up(&pool).await;
    for _ in 0..2 {
        for _ in 0..3 {
            let mut bad = details(&email, &code);
            bad["password"] = json!("plum-tiger-91");
            let (_, body) = post_checked(&app, VERIFY, &bad).await;
            assert_eq!(body["error"]["code"], "incorrect_details");
        }
        let (status, _) = post_checked(&app, VERIFY, &details(&email, &code)).await;
        assert_eq!(status, StatusCode::OK);
    }
}

#[tokio::test]
async fn one_address_cannot_keep_guessing() {
    let app = app_with(unreachable_pool(), &[("sign_up_max_per_ip", json!(1))]);
    let ip = new_ip();
    let guess = details(&new_email(), "123456");

    post(&app, VERIFY, ip, &guess).await;
    let (status, body) = read(post(&app, VERIFY, ip, &guess).await).await;

    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "rate_limited");
}

#[tokio::test]
async fn bad_fields_are_listed() {
    let app = app(unreachable_pool());
    for code in ["", "12345", "1234567", "12345a", "١٢٣٤٥٦"] {
        let (status, body) = post_checked(&app, VERIFY, &details("nonsense", code)).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let fields = body["error"]["fields"].as_array().expect("fields");
        let names: Vec<_> = fields.iter().map(|field| &field["field"]).collect();
        assert_eq!(names, ["email", "code"]);
    }

    let (status, _) = post_checked(&app, RESEND, &json!({ "email": "nonsense" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrations = false)]
async fn a_new_code_is_sent_only_to_a_pending_user(pool: PgPool) {
    let (app, email, _) = sign_up(&pool).await;
    let request = json!({ "email": email });
    check_request("post", RESEND, &request);

    let pending = post_checked(&app, RESEND, &request).await;
    assert_eq!(pending.0, StatusCode::ACCEPTED);
    assert_eq!(jobs(&pool).await, 2, "one from signing up, one from now");

    let nobody = post_checked(&app, RESEND, &json!({ "email": new_email() })).await;
    assert_eq!(nobody, pending);
    assert_eq!(jobs(&pool).await, 2);
}

#[sqlx::test(migrations = false)]
async fn a_suspended_user_is_not_sent_a_code(pool: PgPool) {
    let (app, email, _) = sign_up(&pool).await;
    suspend(&pool).await;

    let (status, _) = post_checked(&app, RESEND, &json!({ "email": email })).await;

    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(jobs(&pool).await, 1);
}

#[sqlx::test(migrations = false)]
async fn asking_for_codes_has_limits(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let unknown = json!({ "email": new_email() });
    let app = app(pool.clone());
    let (first, _) = post_checked(&app, RESEND, &unknown).await;
    let (second, _) = post_checked(&app, RESEND, &unknown).await;
    assert_eq!(first, StatusCode::ACCEPTED);
    assert_eq!(second, StatusCode::TOO_MANY_REQUESTS, "too soon");

    // Signing up counts towards the hour's emails too.
    let (app, email) = (
        app_with(pool, &[("sign_up_max_per_email", json!(1))]),
        new_email(),
    );
    let account = json!({
        "first_name": "Ada",
        "last_name": "Obi",
        "email": email,
        "password": PASSWORD,
    });
    post_checked(&app, "/v1/auth/sign-up", &account).await;
    let (status, _) = post_checked(&app, RESEND, &json!({ "email": email })).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = false)]
async fn nothing_works_while_redis_is_down(pool: PgPool) {
    let (_, email, code) = sign_up(&pool).await;
    let app = app_with(pool, &[("redis_url", json!("redis://127.0.0.1:1"))]);

    for (path, body) in [
        (VERIFY, details(&email, &code)),
        (RESEND, json!({ "email": email })),
    ] {
        let (status, body) = post_checked(&app, path, &body).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"]["code"], "unavailable");
    }
}
