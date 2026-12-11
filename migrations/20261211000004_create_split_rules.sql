-- How a user's salary is shared out. Each rule sends part of it to one place.
CREATE TABLE split_rules (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id        uuid NOT NULL REFERENCES users (id),
    name           text NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    -- Where to: one or the other.
    wallet_id      uuid,
    beneficiary_id uuid,
    -- How much: one or the other.
    fixed_kobo     bigint CHECK (fixed_kobo > 0),
    basis_points   integer CHECK (basis_points BETWEEN 1 AND 10000), -- 100 is 1%
    priority       smallint NOT NULL CHECK (priority BETWEEN 1 AND 10), -- 1 goes first
    status         text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'active', 'paused')),
    created_at     timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    removed_at     timestamptz, -- the row stays, for the history
    CONSTRAINT split_rules_one_destination CHECK (num_nonnulls(wallet_id, beneficiary_id) = 1),
    CONSTRAINT split_rules_one_amount CHECK (num_nonnulls(fixed_kobo, basis_points) = 1),
    -- Their own, and nobody else's.
    FOREIGN KEY (wallet_id, user_id) REFERENCES wallets (id, user_id),
    FOREIGN KEY (beneficiary_id, user_id) REFERENCES beneficiaries (id, user_id),
    UNIQUE (id, user_id)
);
CREATE INDEX split_rules_by_user ON split_rules (user_id);
CREATE UNIQUE INDEX split_rules_one_per_wallet ON split_rules (wallet_id)
    WHERE removed_at IS NULL;
CREATE UNIQUE INDEX split_rules_one_per_beneficiary ON split_rules (beneficiary_id)
    WHERE removed_at IS NULL;

ALTER TABLE split_rules ENABLE ROW LEVEL SECURITY;

GRANT SELECT, INSERT ON split_rules TO paysplit_app;
GRANT UPDATE (name, fixed_kobo, basis_points, priority, status, updated_at, removed_at)
    ON split_rules TO paysplit_app;
GRANT SELECT ON split_rules TO paysplit_system;

CREATE POLICY own_rows ON split_rules TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY everyone ON split_rules TO paysplit_system USING (true);
