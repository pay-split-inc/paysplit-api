mod common;

use std::time::Duration;

use application::identity::sessions::Identity;
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode},
};
use common::{
    TOKEN_SECRET, app, app_with, check_request, check_response, new_email, new_ip, post,
    post_checked, read, unreachable_pool,
};
use domain::identity::{SessionId, UserId};
use infrastructure::{
    identity::{AccessTokenSettings, AccessTokens},
    postgres,
};
use secrecy::ExposeSecret;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const LOGIN: &str = "/v1/auth/login";
const REFRESH: &str = "/v1/auth/refresh";
const LOGOUT: &str = "/v1/auth/logout";
const ME: &str = "/v1/me";
const PASSWORD: &str = "plum-tiger-90";

fn details(email: &str) -> Value {
    json!({ "email": email, "password": PASSWORD })
}

/// Sign someone up and verify their email. Returns the app and their address.
async fn active_user(pool: &PgPool) -> (Router, String) {
    postgres::migrate(pool).await.expect("migrations");
    let (app, email) = (app(pool.clone()), new_email());
    add_user(&app, pool, &email).await;
    (app, email)
}

async fn add_user(app: &Router, pool: &PgPool, email: &str) {
    let account = json!({
        "first_name": "Ada",
        "last_name": "Obi",
        "email": email,
        "password": PASSWORD,
    });
    let (status, _) = post_checked(app, "/v1/auth/sign-up", &account).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    change(
        pool,
        "UPDATE users SET status = 'active', email_verified_at = now()",
    )
    .await;
}

async fn change(pool: &PgPool, sql: &'static str) {
    sqlx::query(sql).execute(pool).await.expect("changed");
}

async fn events(pool: &PgPool, kind: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM auth_events WHERE event_type = $1")
        .bind(kind)
        .fetch_one(pool)
        .await
        .expect("count")
}

/// What the browser holds after logging in.
#[derive(Debug)]
struct Browser {
    access: String,
    refresh: String,
}

/// The refresh token an answer sets, and the whole cookie.
fn cookie(headers: &HeaderMap) -> (String, String) {
    let cookie = headers["set-cookie"].to_str().expect("text").to_owned();
    let pair = cookie.split(';').next().expect("a pair");
    let (name, value) = pair.split_once('=').expect("a value");
    assert_eq!(name, "paysplit_refresh");
    (value.to_owned(), cookie)
}

async fn log_in(app: &Router, email: &str) -> Browser {
    let response = post(app, LOGIN, new_ip(), &details(email)).await;
    let (refresh, _) = cookie(response.headers());
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Browser {
        access: body["access_token"].as_str().expect("text").to_owned(),
        refresh,
    }
}

/// Make a request without a body. Returns the answer, checked against the spec.
async fn call(
    app: &Router,
    method: Method,
    path: &str,
    header: (&str, &str),
) -> (StatusCode, HeaderMap, Value) {
    let request = Request::builder()
        .method(&method)
        .uri(path)
        .header(header.0, header.1)
        .body(Body::empty())
        .expect("valid");
    let response = app.clone().oneshot(request).await.expect("never fails");
    let headers = response.headers().clone();
    if response.status() == StatusCode::NO_CONTENT {
        return (response.status(), headers, Value::Null);
    }
    let (status, body) = read(response).await;
    let method = method.as_str().to_lowercase();
    check_response(&method, path, status, &body);
    (status, headers, body)
}

async fn me(app: &Router, access: &str) -> (StatusCode, Value) {
    let header = format!("Bearer {access}");
    let (status, _, body) = call(app, Method::GET, ME, ("authorization", &header)).await;
    (status, body)
}

/// Refresh with `token`. Returns the status, the new tokens if any, and the headers.
async fn refresh(app: &Router, token: &str) -> (StatusCode, Option<Browser>, HeaderMap) {
    let sent = format!("other=1; paysplit_refresh={token}");
    let (status, headers, body) = call(app, Method::POST, REFRESH, ("cookie", &sent)).await;
    let browser = body["access_token"].as_str().map(|access| Browser {
        access: access.to_owned(),
        refresh: cookie(&headers).0,
    });
    (status, browser, headers)
}

#[sqlx::test(migrations = false)]
async fn logging_in_gives_both_tokens(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    check_request("post", LOGIN, &details(&email));

    let response = post(&app, LOGIN, new_ip(), &details(&email.to_uppercase())).await;

    let (token, cookie) = cookie(response.headers());
    for part in [
        "HttpOnly",
        "SameSite=Strict",
        "Secure",
        "Path=/",
        "Max-Age=604800",
    ] {
        assert!(cookie.contains(part), "{cookie}");
    }
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::OK);
    check_response("post", LOGIN, status, &body);
    assert_eq!(body["expires_in"], 900);
    assert!(!body.to_string().contains(&token), "only in the cookie");
    assert_eq!(events(&pool, "login_success").await, 1);

    let (status, body) = me(&app, body["access_token"].as_str().expect("text")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["email"], email);
    assert_eq!(body["first_name"], "Ada");
}

#[sqlx::test(migrations = false)]
async fn wrong_details_never_say_which(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let mut wrong = details(&email);
    wrong["password"] = json!("plum-tiger-91");

    let known = post_checked(&app, LOGIN, &wrong).await;
    let unknown = post_checked(&app, LOGIN, &details(&new_email())).await;

    assert_eq!(known, unknown);
    assert_eq!(known.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(known.1["error"]["code"], "incorrect_details");
    assert_eq!(events(&pool, "login_failure").await, 2);
}

#[sqlx::test(migrations = false)]
async fn only_active_users_may_log_in(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    for (make_it_so, code) in [
        (
            "UPDATE users SET status = 'pending', email_verified_at = NULL",
            "email_not_verified",
        ),
        ("UPDATE users SET status = 'suspended'", "account_suspended"),
    ] {
        change(&pool, make_it_so).await;

        let response = post(&app, LOGIN, new_ip(), &details(&email)).await;
        assert!(!response.headers().contains_key("set-cookie"));
        let (status, body) = read(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        check_response("post", LOGIN, status, &body);
        assert_eq!(body["error"]["code"], code);

        // Without the password, it's like any other account.
        let mut wrong = details(&email);
        wrong["password"] = json!("plum-tiger-91");
        let (_, body) = post_checked(&app, LOGIN, &wrong).await;
        assert_eq!(body["error"]["code"], "incorrect_details");
    }
}

#[sqlx::test(migrations = false)]
async fn guessing_locks_the_account_wherever_it_is_tried(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let mut wrong = details(&email);
    wrong["password"] = json!("plum-tiger-91");
    let mut wrong_code = wrong.clone();
    wrong_code["code"] = json!("123456");
    for _ in 0..2 {
        post_checked(&app, LOGIN, &wrong).await;
        post_checked(&app, "/v1/auth/verify-email", &wrong_code).await;
    }

    let (status, body) = post_checked(&app, LOGIN, &wrong).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "locked");
    assert_eq!(events(&pool, "lockout").await, 1);

    let (status, body) = post_checked(&app, LOGIN, &details(&email)).await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "even when it's right"
    );
    assert_eq!(body["error"]["code"], "locked");
}

#[sqlx::test(migrations = false)]
async fn a_right_password_forgets_the_wrong_ones(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let mut wrong = details(&email);
    wrong["password"] = json!("plum-tiger-91");
    for _ in 0..2 {
        for _ in 0..3 {
            let (_, body) = post_checked(&app, LOGIN, &wrong).await;
            assert_eq!(body["error"]["code"], "incorrect_details");
        }
        log_in(&app, &email).await;
    }
}

#[tokio::test]
async fn one_internet_address_cannot_keep_guessing() {
    let app = app_with(unreachable_pool(), &[("login_max_per_ip", json!(1))]);
    let ip = new_ip();

    post(&app, LOGIN, ip, &details(&new_email())).await;
    let (status, body) = read(post(&app, LOGIN, ip, &details(&new_email())).await).await;

    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "rate_limited");
}

#[sqlx::test(migrations = false)]
async fn only_a_good_token_gets_in(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let ada = log_in(&app, &email).await;
    let other = new_email();
    add_user(&app, &pool, &other).await;
    let obi = log_in(&app, &other).await;
    let ours = AccessTokens::new(&AccessTokenSettings {
        secret: TOKEN_SECRET.into(),
        lifetime: Duration::from_mins(1),
    })
    .expect("valid");
    let (ada, obi) = (
        ours.read(&ada.access).expect("ours"),
        ours.read(&obi.access).expect("ours"),
    );

    // Our own signature, but someone else's session.
    for identity in [
        Identity {
            user: ada.user,
            session: obi.session,
        },
        Identity {
            user: ada.user,
            session: SessionId(Uuid::new_v4()),
        },
        Identity {
            user: UserId(Uuid::new_v4()),
            session: ada.session,
        },
    ] {
        let token = ours.issue(identity).expect("issued");
        let (status, _) = me(&app, token.expose_secret()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    let good = ours.issue(ada).expect("issued");
    let good = good.expose_secret();
    assert_eq!(me(&app, good).await.0, StatusCode::OK, "the token works");
    for bad in [
        ("x-nothing", String::new()),
        ("authorization", String::new()),
        ("authorization", "Bearer".to_owned()),
        ("authorization", "Bearer nonsense".to_owned()),
        ("authorization", format!("Basic {good}")),
        ("authorization", good.to_owned()),
        ("cookie", format!("paysplit_refresh={good}")),
    ] {
        let (status, headers, _) = call(&app, Method::GET, ME, (bad.0, &bad.1)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{bad:?}");
        assert_eq!(headers["www-authenticate"], "Bearer");
    }
}

#[sqlx::test(migrations = false)]
async fn being_suspended_takes_effect_at_once(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let browser = log_in(&app, &email).await;

    change(&pool, "UPDATE users SET status = 'suspended'").await;

    assert_eq!(me(&app, &browser.access).await.0, StatusCode::UNAUTHORIZED);
    let (status, _, _) = refresh(&app, &browser.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = false)]
async fn a_session_that_has_run_out_is_over(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let browser = log_in(&app, &email).await;

    change(&pool, "UPDATE sessions SET expires_at = now()").await;

    assert_eq!(me(&app, &browser.access).await.0, StatusCode::UNAUTHORIZED);
    let (status, _, _) = refresh(&app, &browser.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = false)]
async fn refreshing_gives_new_tokens(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let first = log_in(&app, &email).await;

    let (status, second, _) = refresh(&app, &first.refresh).await;
    let second = second.expect("tokens");
    assert_eq!(status, StatusCode::OK);
    assert_ne!(second.refresh, first.refresh);
    assert_eq!(me(&app, &second.access).await.0, StatusCode::OK);

    // As if the answer got lost.
    let (_, again, _) = refresh(&app, &first.refresh).await;
    assert_eq!(again.expect("tokens").refresh, second.refresh);

    let (status, _, _) = refresh(&app, &second.refresh).await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test(migrations = false)]
async fn a_stolen_token_ends_the_session(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let first = log_in(&app, &email).await;
    let elsewhere = log_in(&app, &email).await;
    let second = refresh(&app, &first.refresh).await.1.expect("tokens");
    let third = refresh(&app, &second.refresh).await.1.expect("tokens");

    let (status, _, headers) = refresh(&app, &first.refresh).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (value, cookie) = cookie(&headers);
    assert!(value.is_empty() && cookie.contains("Max-Age=0"), "{cookie}");
    assert_eq!(events(&pool, "refresh_reuse_detected").await, 1);
    assert_eq!(me(&app, &third.access).await.0, StatusCode::UNAUTHORIZED);
    let (status, _, _) = refresh(&app, &third.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    assert_eq!(me(&app, &elsewhere.access).await.0, StatusCode::OK);
}

#[sqlx::test(migrations = false)]
async fn refreshing_needs_a_real_cookie(pool: PgPool) {
    let (app, _) = active_user(&pool).await;
    for nonsense in ["", "nonsense", "a.b"] {
        let (status, _, headers) = refresh(&app, nonsense).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(cookie(&headers).0, "");
    }
    let (status, _, _) = call(&app, Method::POST, REFRESH, ("x-nothing", "")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = false)]
async fn logging_out_works_at_once_and_only_here(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let browser = log_in(&app, &email).await;
    let elsewhere = log_in(&app, &email).await;

    let bearer = format!("Bearer {}", browser.access);
    let header = ("authorization", &*bearer);
    let (status, headers, _) = call(&app, Method::POST, LOGOUT, header).await;

    assert_eq!(status, StatusCode::NO_CONTENT);
    let (value, cookie) = cookie(&headers);
    assert!(value.is_empty() && cookie.contains("Max-Age=0"), "{cookie}");
    assert_eq!(me(&app, &browser.access).await.0, StatusCode::UNAUTHORIZED);
    let (status, _, _) = refresh(&app, &browser.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(events(&pool, "logout").await, 1);

    let (status, _, _) = call(&app, Method::POST, LOGOUT, header).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "already logged out");

    assert_eq!(me(&app, &elsewhere.access).await.0, StatusCode::OK);
}

#[sqlx::test(migrations = false)]
async fn without_redis_nobody_logs_in_but_nobody_is_thrown_out(pool: PgPool) {
    let (app, email) = active_user(&pool).await;
    let browser = log_in(&app, &email).await;
    let broken = app_with(pool, &[("redis_url", json!("redis://127.0.0.1:1"))]);

    let (status, _) = post_checked(&broken, LOGIN, &details(&email)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, _, headers) = refresh(&broken, &browser.refresh).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(!headers.contains_key("set-cookie"), "the cookie is kept");
    assert_eq!(me(&broken, &browser.access).await.0, StatusCode::OK);

    let (status, _, _) = refresh(&app, &browser.refresh).await;
    assert_eq!(status, StatusCode::OK, "and it works again");
}
