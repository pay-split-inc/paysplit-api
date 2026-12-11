use std::time::Duration;

use application::{
    Unavailable,
    identity::{
        Caller,
        sessions::{EndReason, Identity, Refusal, Sessions},
    },
};
use domain::identity::{Email, SessionId, UserId};
use uuid::Uuid;

use super::events::{Actor, Event};
use crate::postgres::{AppPool, SystemPool};

#[derive(Debug, Clone, Copy)]
pub struct SessionSettings {
    /// How long a session lasts without being used.
    pub idle: Duration,
    /// How long it lasts at most, however much it's used.
    pub longest: Duration,
}

#[derive(Debug, Clone)]
pub struct PostgresSessions {
    app: AppPool,
    system: SystemPool,
    settings: SessionSettings,
}

impl PostgresSessions {
    #[must_use]
    pub fn new(app: AppPool, system: SystemPool, settings: SessionSettings) -> Self {
        Self {
            app,
            system,
            settings,
        }
    }
}

impl Sessions for PostgresSessions {
    async fn start(
        &self,
        user: UserId,
        email: &Email,
        caller: &Caller,
    ) -> Result<Option<SessionId>, Unavailable> {
        let mut tx = self.system.pool().begin().await.map_err(Unavailable::new)?;
        let session: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO sessions (user_id, ip, user_agent, expires_at, absolute_expires_at)
             SELECT id, $2::inet, left($3, 512), now() + LEAST($4, $5), now() + $5
             FROM users WHERE id = $1 AND status = 'active'
             RETURNING id",
        )
        .bind(user.0)
        .bind(caller.ip.map(|ip| ip.to_string()))
        .bind(caller.user_agent.as_deref())
        .bind(self.settings.idle)
        .bind(self.settings.longest)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        let Some(session) = session.map(SessionId) else {
            return Ok(None);
        };

        let event = Event {
            subject: Some(user),
            session: Some(session),
            email: Some(email),
            caller: Some(caller),
            ..Event::success("login_success", Actor::User(user))
        };
        event.record(&mut tx).await.map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)?;
        Ok(Some(session))
    }

    async fn extend(&self, session: SessionId) -> Result<Option<UserId>, Unavailable> {
        sqlx::query_scalar(
            "UPDATE sessions
             SET last_used_at = now(), expires_at = LEAST(now() + $2, absolute_expires_at)
             FROM users
             WHERE sessions.id = $1 AND users.id = user_id AND status = 'active'
               AND revoked_at IS NULL AND expires_at > now()
             RETURNING user_id",
        )
        .bind(session.0)
        .bind(self.settings.idle)
        .fetch_optional(self.system.pool())
        .await
        .map(|user| user.map(UserId))
        .map_err(Unavailable::new)
    }

    async fn end(
        &self,
        session: SessionId,
        reason: EndReason,
        caller: &Caller,
    ) -> Result<(), Unavailable> {
        let mut tx = self.system.pool().begin().await.map_err(Unavailable::new)?;
        let user: Option<Uuid> = sqlx::query_scalar(
            "UPDATE sessions SET revoked_at = now(), revoked_reason = $2
             WHERE id = $1 AND revoked_at IS NULL RETURNING user_id",
        )
        .bind(session.0)
        .bind(match reason {
            EndReason::LoggedOut => "logged_out",
            EndReason::TokenReused => "token_reused",
        })
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        let Some(user) = user.map(UserId) else {
            return Ok(());
        };

        let event = match reason {
            EndReason::LoggedOut => Event::success("logout", Actor::User(user)),
            EndReason::TokenReused => Event {
                outcome: "denied",
                ..Event::success("refresh_reuse_detected", Actor::Anonymous)
            },
        };
        let event = Event {
            subject: Some(user),
            session: Some(session),
            caller: Some(caller),
            ..event
        };
        event.record(&mut tx).await.map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)
    }

    async fn is_live(&self, identity: Identity) -> Result<bool, Unavailable> {
        let mut tx = self
            .app
            .begin(identity.user)
            .await
            .map_err(Unavailable::new)?;
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT FROM sessions JOIN users ON users.id = user_id
                WHERE sessions.id = $1 AND user_id = $2 AND status = 'active'
                  AND revoked_at IS NULL AND expires_at > now()
             )",
        )
        .bind(identity.session.0)
        .bind(identity.user.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(Unavailable::new)
    }

    async fn refused(
        &self,
        email: &Email,
        refusal: Refusal,
        caller: &Caller,
    ) -> Result<(), Unavailable> {
        let mut db = self
            .system
            .pool()
            .acquire()
            .await
            .map_err(Unavailable::new)?;
        let user: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
            .bind(email.as_str())
            .fetch_optional(&mut *db)
            .await
            .map_err(Unavailable::new)?;

        let (kind, outcome, reason) = match refusal {
            Refusal::Incorrect => ("login_failure", "failure", "incorrect"),
            Refusal::Pending => ("login_failure", "denied", "pending"),
            Refusal::Suspended => ("login_failure", "denied", "suspended"),
            Refusal::LockedOut => ("lockout", "denied", "too_many_failures"),
        };
        let event = Event {
            outcome,
            reason: Some(reason),
            subject: user.map(UserId),
            email: Some(email),
            caller: Some(caller),
            ..Event::success(kind, Actor::Anonymous)
        };
        event.record(&mut db).await.map_err(Unavailable::new)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppPool, Caller, Duration, Email, EndReason, Identity, PostgresSessions, SessionId,
        SessionSettings, Sessions, SystemPool, UserId, Uuid,
    };
    use crate::postgres::{PgPool, log_in};

    async fn sessions(pool: &PgPool) -> PostgresSessions {
        let settings = SessionSettings {
            idle: Duration::from_hours(1),
            longest: Duration::from_hours(2),
        };
        let app = AppPool::new(log_in(pool, "paysplit_app").await);
        PostgresSessions::new(app, SystemPool::for_tests(pool).await, settings)
    }

    fn caller() -> Caller {
        Caller {
            ip: Some([127, 0, 0, 1].into()),
            user_agent: None,
            request_id: Uuid::new_v4(),
        }
    }

    async fn sign_in(pool: &PgPool, email: &str) -> Identity {
        let user: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, first_name, last_name, status, email_verified_at)
             VALUES ($1, 'Ada', 'Obi', 'active', now()) RETURNING id",
        )
        .bind(email)
        .fetch_one(pool)
        .await
        .expect("added");
        let (user, email) = (UserId(user), Email::parse(email).expect("valid"));
        let session = sessions(pool).await.start(user, &email, &caller()).await;
        Identity {
            user,
            session: session.expect("answered").expect("started"),
        }
    }

    /// With the real logins, so row-level security applies.
    #[sqlx::test(migrations = "../../migrations")]
    async fn a_session_belongs_to_one_user(pool: PgPool) {
        let (ada, obi) = (
            sign_in(&pool, "ada@x.com").await,
            sign_in(&pool, "obi@x.com").await,
        );
        let sessions = sessions(&pool).await;

        for (user, session, live) in [
            (ada.user, ada.session, true),
            (ada.user, obi.session, false),
            (ada.user, SessionId(Uuid::new_v4()), false),
            (UserId(Uuid::new_v4()), ada.session, false),
        ] {
            let found = sessions.is_live(Identity { user, session }).await;
            assert_eq!(found.expect("answered"), live);
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn ending_one_session_leaves_the_others(pool: PgPool) {
        let first = sign_in(&pool, "ada@x.com").await;
        let sessions = sessions(&pool).await;
        let email = Email::parse("ada@x.com").expect("valid");
        let second = sessions.start(first.user, &email, &caller()).await;
        let second = Identity {
            session: second.expect("answered").expect("started"),
            ..first
        };

        let reason = EndReason::LoggedOut;
        for _ in 0..2 {
            let ended = sessions.end(first.session, reason, &caller()).await;
            ended.expect("safe to repeat");
        }

        assert!(!sessions.is_live(first).await.expect("answered"));
        assert!(sessions.is_live(second).await.expect("answered"));
        assert_eq!(
            sessions.extend(first.session).await.expect("answered"),
            None
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_session_never_outlasts_its_longest_life(pool: PgPool) {
        let ada = sign_in(&pool, "ada@x.com").await;
        let sessions = sessions(&pool).await;
        sqlx::query(
            "UPDATE sessions SET absolute_expires_at = now() + interval '5 minutes',
                                 expires_at = now() + interval '4 minutes'",
        )
        .execute(&pool)
        .await
        .expect("changed");

        let user = sessions.extend(ada.session).await.expect("answered");

        assert_eq!(user, Some(ada.user));
        let capped: bool =
            sqlx::query_scalar("SELECT expires_at = absolute_expires_at FROM sessions")
                .fetch_one(&pool)
                .await
                .expect("one session");
        assert!(capped);
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn only_active_users_get_a_session(pool: PgPool) {
        let ada = sign_in(&pool, "ada@x.com").await;
        let suspend = sqlx::query("UPDATE users SET status = 'suspended'");
        suspend.execute(&pool).await.expect("suspended");
        let email = Email::parse("ada@x.com").expect("valid");

        let sessions = sessions(&pool).await;
        let started = sessions.start(ada.user, &email, &caller()).await;

        assert_eq!(started.expect("answered"), None);
        assert!(!sessions.is_live(ada).await.expect("answered"));
        assert_eq!(sessions.extend(ada.session).await.expect("answered"), None);
    }
}
