use application::identity::Caller;
use domain::identity::{Email, UserId};
use sqlx::PgConnection;

/// Add to the history that someone who isn't signed in did something to an account.
pub(super) async fn record_anonymous(
    db: &mut PgConnection,
    event: &str,
    outcome: &str,
    subject: UserId,
    email: &Email,
    caller: &Caller,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO auth_events
            (event_type, outcome, actor_type, subject_user_id, identifier_masked,
             ip, user_agent, request_id)
         VALUES ($1, $2, 'anonymous', $3, left($4, 100), $5::inet, left($6, 512), $7)",
    )
    .bind(event)
    .bind(outcome)
    .bind(subject.0)
    .bind(email.masked())
    .bind(caller.ip.map(|ip| ip.to_string()))
    .bind(caller.user_agent.as_deref())
    .bind(caller.request_id.to_string())
    .execute(db)
    .await
    .map(|_| ())
}

/// Add to the history that we did something to an account ourselves.
pub(super) async fn record_by_system(
    db: &mut PgConnection,
    event: &str,
    subject: UserId,
    email: &Email,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO auth_events
            (event_type, outcome, actor_type, subject_user_id, identifier_masked)
         VALUES ($1, 'success', 'system', $2, left($3, 100))",
    )
    .bind(event)
    .bind(subject.0)
    .bind(email.masked())
    .execute(db)
    .await
    .map(|_| ())
}
