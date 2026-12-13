-- Each user's salary account: a real account number at the payment provider, and the
-- ledger account that holds what's paid into it.
CREATE TABLE salary_accounts (
    user_id           uuid PRIMARY KEY REFERENCES users (id),
    ledger_account_id uuid NOT NULL UNIQUE,
    -- What we called it at the provider.
    provider_reference text NOT NULL UNIQUE
        CHECK (length(provider_reference) BETWEEN 1 AND 100),
    -- Not unique: in sandbox every account gets the same number.
    account_number    text NOT NULL CHECK (account_number ~ '^[0-9]{10}$'),
    bank_name         text NOT NULL CHECK (length(bank_name) BETWEEN 1 AND 100),
    created_at        timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (ledger_account_id, user_id) REFERENCES ledger_accounts (id, user_id)
);

-- Money paid into a salary account. A test payment is asked for first and waits as
-- `pending`; it's only `received` once the provider confirms it, and then the ledger
-- has it too.
CREATE TABLE salary_payments (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id         uuid NOT NULL REFERENCES users (id),
    -- What we called it at the provider.
    reference       text NOT NULL UNIQUE CHECK (length(reference) BETWEEN 1 AND 100),
    status          text NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'received', 'failed')),
    requested_kobo  bigint NOT NULL CHECK (requested_kobo > 0),
    -- Once received: what was paid, and what the provider kept of it.
    amount_kobo     bigint CHECK (amount_kobo > 0),
    fee_kobo        bigint CHECK (fee_kobo >= 0 AND fee_kobo <= amount_kobo),
    provider_id     text UNIQUE CHECK (length(provider_id) BETWEEN 1 AND 100),
    ledger_transaction_id uuid UNIQUE REFERENCES ledger_transactions (id),
    -- Given up on if it hasn't arrived by then.
    expires_at      timestamptz NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    finished_at     timestamptz,
    CONSTRAINT salary_payments_received_in_full CHECK (
        (status = 'received') = (amount_kobo IS NOT NULL AND fee_kobo IS NOT NULL
            AND provider_id IS NOT NULL AND ledger_transaction_id IS NOT NULL)
    ),
    CONSTRAINT salary_payments_finished CHECK ((status = 'pending') = (finished_at IS NULL))
);
CREATE INDEX salary_payments_by_user ON salary_payments (user_id, created_at DESC);

ALTER TABLE salary_accounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE salary_payments ENABLE ROW LEVEL SECURITY;

-- Users can see their own. Only the system opens accounts and records payments.
GRANT SELECT ON salary_accounts, salary_payments TO paysplit_app, paysplit_system;
GRANT INSERT ON salary_accounts, salary_payments TO paysplit_system;
GRANT UPDATE (status, amount_kobo, fee_kobo, provider_id, ledger_transaction_id, finished_at)
    ON salary_payments TO paysplit_system;

CREATE POLICY own_rows ON salary_accounts TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY own_rows ON salary_payments TO paysplit_app
    USING (user_id = (SELECT current_app_user()));

CREATE POLICY everyone ON salary_accounts TO paysplit_system USING (true);
CREATE POLICY everyone ON salary_payments TO paysplit_system USING (true);
