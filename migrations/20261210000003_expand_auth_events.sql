-- Nothing writes to the old table yet, so it's replaced rather than converted.
DROP TABLE auth_events;

-- Never put passwords, codes, tokens or a full email in here.
CREATE TABLE auth_events (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    -- A new kind of event needs a migration.
    event_type        text NOT NULL CHECK (event_type IN (
        'registration_started', 'verification_sent', 'email_verified',
        'login_success', 'login_failure', 'lockout',
        'session_created', 'session_revoked', 'logout', 'logout_all',
        'refresh_reuse_detected',
        'password_changed', 'password_reset_requested', 'password_reset_completed',
        'user_status_changed')),
    outcome           text NOT NULL CHECK (outcome IN ('success', 'failure', 'denied')),
    reason            text CHECK (length(reason) <= 100),
    -- Who did it, and whose account it was done to.
    actor_type        text NOT NULL CHECK (actor_type IN ('user', 'admin', 'system', 'anonymous')),
    actor_user_id     uuid REFERENCES users (id),
    subject_user_id   uuid REFERENCES users (id), -- NULL: no account has that email
    session_id        uuid, -- no foreign key: old sessions may be deleted, history is kept
    identifier_masked text CHECK (length(identifier_masked) <= 100), -- such as a***@x.com
    ip                inet,
    user_agent        text CHECK (length(user_agent) <= 512),
    request_id        text CHECK (length(request_id) <= 100),
    metadata          jsonb NOT NULL DEFAULT '{}'
                      CHECK (jsonb_typeof(metadata) = 'object' AND pg_column_size(metadata) <= 4096),
    created_at        timestamptz NOT NULL DEFAULT now(),
    -- Only someone signed in can be named as the actor, and they must be.
    CONSTRAINT auth_events_actor_is_named
        CHECK ((actor_type IN ('user', 'admin')) = (actor_user_id IS NOT NULL))
);
CREATE INDEX auth_events_by_subject ON auth_events (subject_user_id, created_at DESC);

CREATE TRIGGER auth_events_append_only
    BEFORE UPDATE OR DELETE OR TRUNCATE ON auth_events
    FOR EACH STATEMENT EXECUTE FUNCTION reject_change();
