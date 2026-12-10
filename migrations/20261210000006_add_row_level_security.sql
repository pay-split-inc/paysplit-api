-- Two database logins, each allowed as little as possible:
--   paysplit_app:    requests from a signed-in user. Sees only that user's rows.
--   paysplit_system: signing in, background jobs and admin. Sees everyone's.
-- A new table is invisible to both until a migration says otherwise.
--
-- They can't log in until someone gives them a password outside of git.
DO $$
DECLARE
    login text;
BEGIN
    FOREACH login IN ARRAY ARRAY['paysplit_app', 'paysplit_system'] LOOP
        IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = login) THEN
            EXECUTE format('CREATE ROLE %I NOLOGIN', login);
        END IF;
    END LOOP;
EXCEPTION
    -- Logins belong to the whole server, so another database may have just added them.
    WHEN duplicate_object OR unique_violation THEN NULL;
END;
$$;

-- Who this transaction is for. NULL matches no rows.
CREATE FUNCTION current_app_user() RETURNS uuid LANGUAGE sql STABLE AS $$
    SELECT NULLIF(current_setting('app.user_id', true), '')::uuid
$$;

ALTER TABLE users ENABLE ROW LEVEL SECURITY;
ALTER TABLE user_credentials ENABLE ROW LEVEL SECURITY;
ALTER TABLE sessions ENABLE ROW LEVEL SECURITY;
ALTER TABLE auth_events ENABLE ROW LEVEL SECURITY;

-- A user's own rows. Not user_credentials: no request needs to read a password hash.
-- `(SELECT ...)` makes Postgres look up the user once, instead of once for each row.
GRANT SELECT ON users, sessions, auth_events TO paysplit_app;
-- Only these columns, so nobody can make themselves an admin.
GRANT UPDATE (first_name, last_name, country, phone, updated_at) ON users TO paysplit_app;

CREATE POLICY own_row ON users TO paysplit_app
    USING (id = (SELECT current_app_user()));
CREATE POLICY own_rows ON sessions TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY own_rows ON auth_events TO paysplit_app
    USING (subject_user_id = (SELECT current_app_user()));

-- Everyone's rows. Nothing is ever deleted.
GRANT SELECT, INSERT, UPDATE ON users, user_credentials, sessions TO paysplit_system;
GRANT SELECT, INSERT ON auth_events TO paysplit_system;

CREATE POLICY everyone ON users TO paysplit_system USING (true);
CREATE POLICY everyone ON user_credentials TO paysplit_system USING (true);
CREATE POLICY everyone ON sessions TO paysplit_system USING (true);
CREATE POLICY everyone ON auth_events TO paysplit_system USING (true);
