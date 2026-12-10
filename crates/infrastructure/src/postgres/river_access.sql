-- Only the system login works with jobs. River's own migrations make these tables, so
-- this runs after them, every time.
DO $$
DECLARE
    item record;
BEGIN
    FOR item IN
        SELECT relname, relkind FROM pg_class
        WHERE relnamespace = 'public'::regnamespace
          AND relname LIKE 'river\_%' AND relkind IN ('r', 'p', 'S')
    LOOP
        EXECUTE format(
            'GRANT ALL ON %s %I TO paysplit_system',
            CASE item.relkind WHEN 'S' THEN 'SEQUENCE' ELSE 'TABLE' END,
            item.relname
        );
    END LOOP;
END;
$$;
