-- Bank accounts a user sends money to.
CREATE TABLE beneficiaries (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id        uuid NOT NULL REFERENCES users (id),
    name           text NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    category       text NOT NULL CHECK (category IN (
        'family', 'personal', 'rent', 'utilities', 'education', 'bills', 'other')),
    bank_code      text NOT NULL CHECK (bank_code ~ '^[0-9A-Za-z]{1,20}$'),
    bank_name      text NOT NULL CHECK (length(bank_name) BETWEEN 1 AND 200),
    account_number text NOT NULL CHECK (account_number ~ '^[0-9]{10}$'),
    -- Who the bank says owns it.
    account_name   text NOT NULL CHECK (length(account_name) BETWEEN 1 AND 200),
    narration      text CHECK (length(narration) BETWEEN 1 AND 50),
    created_at     timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    removed_at     timestamptz, -- the row stays, for the history
    UNIQUE (id, user_id)
);
CREATE UNIQUE INDEX beneficiaries_one_account
    ON beneficiaries (user_id, bank_code, account_number) WHERE removed_at IS NULL;

ALTER TABLE beneficiaries ENABLE ROW LEVEL SECURITY;

GRANT SELECT, INSERT ON beneficiaries TO paysplit_app;
GRANT UPDATE (name, category, bank_code, bank_name, account_number, account_name, narration,
              updated_at, removed_at) ON beneficiaries TO paysplit_app;
GRANT SELECT ON beneficiaries TO paysplit_system;

CREATE POLICY own_rows ON beneficiaries TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY everyone ON beneficiaries TO paysplit_system USING (true);
