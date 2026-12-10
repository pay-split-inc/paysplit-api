-- Local development only: lets the API's two logins in. Real passwords never go in git.
DO $$
DECLARE
    login text;
BEGIN
    FOREACH login IN ARRAY ARRAY['paysplit_app', 'paysplit_system'] LOOP
        IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = login) THEN
            EXECUTE format('CREATE ROLE %I', login);
        END IF;
        EXECUTE format('ALTER ROLE %I LOGIN PASSWORD %L', login, 'paysplit');
    END LOOP;
END;
$$;
