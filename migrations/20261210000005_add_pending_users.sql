-- pending:   signed up, email not verified yet
-- active:    email verified; the only ones who may sign in
-- suspended: blocked by an admin
ALTER TABLE users DROP CONSTRAINT users_status_check;

UPDATE users SET status = 'pending'
WHERE status = 'active' AND email_verified_at IS NULL;

ALTER TABLE users
    ALTER COLUMN status SET DEFAULT 'pending',
    ADD CONSTRAINT users_status_check
        CHECK (status IN ('pending', 'active', 'suspended')),
    -- The status and the date can't disagree.
    ADD CONSTRAINT users_status_matches_verification CHECK (
        (status <> 'pending' OR email_verified_at IS NULL)
        AND (status <> 'active' OR email_verified_at IS NOT NULL)
    );
