-- Pots a user saves into. How much is in one is its ledger account's balance.

-- Lets another table insist that an account belongs to the same user as its row.
ALTER TABLE ledger_accounts ADD CONSTRAINT ledger_accounts_id_and_user UNIQUE (id, user_id);

CREATE TABLE wallets (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id     uuid NOT NULL REFERENCES users (id),
    account_id  uuid NOT NULL UNIQUE,
    name        text NOT NULL CHECK (length(name) BETWEEN 1 AND 50),
    category    text NOT NULL CHECK (category IN (
        'savings', 'emergency', 'rent', 'bills', 'education', 'travel', 'investment', 'other')),
    target_kobo bigint CHECK (target_kobo > 0), -- only a goal: it limits nothing
    description text CHECK (length(description) BETWEEN 1 AND 200),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    removed_at  timestamptz, -- the row stays, for the history
    FOREIGN KEY (account_id, user_id) REFERENCES ledger_accounts (id, user_id),
    UNIQUE (id, user_id)
);
CREATE UNIQUE INDEX wallets_one_name ON wallets (user_id, lower(name))
    WHERE removed_at IS NULL;

ALTER TABLE wallets ENABLE ROW LEVEL SECURITY;

-- Adding or removing one also opens or closes its account, so only the system does that.
GRANT SELECT ON wallets TO paysplit_app;
GRANT UPDATE (name, category, target_kobo, description, updated_at) ON wallets TO paysplit_app;
GRANT SELECT, INSERT, UPDATE (removed_at) ON wallets TO paysplit_system;

CREATE POLICY own_rows ON wallets TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY everyone ON wallets TO paysplit_system USING (true);
