mod common;

use axum::http::StatusCode;
use common::{app, check_response, send, unreachable_pool};
use infrastructure::postgres;
use sqlx::PgPool;

/// `#[sqlx::test]` gives each test its own new database, with our migrations applied.
#[sqlx::test(migrations = "../../migrations")]
async fn healthy_when_the_database_answers(pool: PgPool) {
    let (status, body) = send(app(pool), "GET", "/healthz").await;

    assert_eq!(status, StatusCode::OK);
    check_response("get", "/healthz", status, &body);
}

#[tokio::test]
async fn unhealthy_when_the_database_is_down() {
    let (status, body) = send(app(unreachable_pool()), "GET", "/healthz").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "db_unavailable");
    check_response("get", "/healthz", status, &body);
}

#[tokio::test]
async fn unknown_paths_get_a_json_error() {
    let (status, body) = send(app(unreachable_pool()), "GET", "/nope").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
}

#[tokio::test]
async fn wrong_methods_get_a_json_error() {
    let (status, body) = send(app(unreachable_pool()), "POST", "/healthz").await;

    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(body["error"]["code"], "method_not_allowed");
}

#[sqlx::test(migrations = false)]
async fn migrations_run_twice_safely_and_create_rivers_tables(pool: PgPool) {
    postgres::migrate(&pool).await.expect("first run");
    postgres::migrate(&pool).await.expect("second run");

    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM river_job")
        .fetch_one(&pool)
        .await
        .expect("river_job exists");
    assert_eq!(jobs, 0);
}
