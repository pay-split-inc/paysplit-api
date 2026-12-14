use application::identity::Caller;
use domain::identity::{Email, SessionId, UserId};
use sqlx::PgConnection;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Actor {
    /// Someone who isn't signed in.
    Anonymous,
    User(UserId),
    /// Ourselves.
    System,
    Admin(UserId),
}

/// One line of the history of who did what.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Event<'a> {
    pub kind: &'a str,
    pub outcome: &'a str,
    pub reason: Option<&'a str>,
    pub actor: Actor,
    /// Whose account it was done to.
    pub subject: Option<UserId>,
    pub session: Option<SessionId>,
    pub email: Option<&'a Email>,
    pub caller: Option<&'a Caller>,
}

impl Event<'_> {
    /// A success, with everything else left out.
    pub const fn success(kind: &str, actor: Actor) -> Event<'_> {
        Event {
            kind,
            outcome: "success",
            reason: None,
            actor,
            subject: None,
            session: None,
            email: None,
            caller: None,
        }
    }

    pub async fn record(self, db: &mut PgConnection) -> Result<(), sqlx::Error> {
        let (actor, actor_id) = match self.actor {
            Actor::Anonymous => ("anonymous", None),
            Actor::User(user) => ("user", Some(user.0)),
            Actor::System => ("system", None),
            Actor::Admin(admin) => ("admin", Some(admin.0)),
        };
        sqlx::query(
            "INSERT INTO auth_events
                (event_type, outcome, reason, actor_type, actor_user_id, subject_user_id,
                 session_id, identifier_masked, ip, user_agent, request_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, left($8, 100), $9::inet, left($10, 512), $11)",
        )
        .bind(self.kind)
        .bind(self.outcome)
        .bind(self.reason)
        .bind(actor)
        .bind(actor_id)
        .bind(self.subject.map(|user| user.0))
        .bind(self.session.map(|session| session.0))
        .bind(self.email.map(Email::masked))
        .bind(self.caller.and_then(|c| c.ip).map(|ip| ip.to_string()))
        .bind(self.caller.and_then(|c| c.user_agent.as_deref()))
        .bind(self.caller.map(|c| c.request_id.to_string()))
        .execute(db)
        .await
        .map(|_| ())
    }
}
