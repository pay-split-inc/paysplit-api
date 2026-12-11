-- Each user's KYC: who they proved to be, and how far they got.
CREATE TABLE identity_verifications (
    user_id      uuid PRIMARY KEY REFERENCES users (id),
    -- not_started is the lack of a row.
    status       text NOT NULL CHECK (status IN (
        'in_progress', 'action_required', 'approved', 'rejected')),
    id_type      text NOT NULL CHECK (id_type IN ('bvn', 'nin')),
    -- Encrypted by the API, which alone has the key. The last digits are for showing.
    id_number    bytea NOT NULL,
    id_last4     text NOT NULL CHECK (id_last4 ~ '^[0-9]{4}$'),
    -- The name the provider has for the number, for an admin to compare with the user's.
    provider_name text CHECK (length(provider_name) <= 300),
    selfie_tries integer NOT NULL DEFAULT 0 CHECK (selfie_tries >= 0),
    -- Why the last selfie wasn't accepted.
    reason       text CHECK (reason IN ('not_live', 'no_match')),
    approved_at  timestamptz,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    CHECK ((status = 'approved') = (approved_at IS NOT NULL))
);

ALTER TABLE identity_verifications ENABLE ROW LEVEL SECURITY;

-- Users may read how they're doing, but not the number, and may change nothing: only the
-- provider's answers move them on.
GRANT SELECT (user_id, status, id_type, id_last4, selfie_tries, reason, approved_at, updated_at)
    ON identity_verifications TO paysplit_app;
GRANT SELECT, INSERT, UPDATE ON identity_verifications TO paysplit_system;

CREATE POLICY own_row ON identity_verifications TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY everyone ON identity_verifications TO paysplit_system USING (true);
