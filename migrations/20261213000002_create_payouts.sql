-- Transfers to beneficiaries' banks, one for each split step that pays one. Each keeps a
-- copy of where it went, so the history stays the same if the beneficiary is changed.
CREATE TABLE payouts (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id        uuid NOT NULL,
    run_id         uuid NOT NULL,
    position       smallint NOT NULL,
    beneficiary_id uuid NOT NULL,
    -- Ours, sent to the provider. The same payout always has the same one, so it can
    -- never be paid twice.
    reference      text NOT NULL UNIQUE CHECK (length(reference) BETWEEN 1 AND 100),
    amount_kobo    bigint NOT NULL CHECK (amount_kobo > 0),
    bank_code      text NOT NULL,
    bank_name      text NOT NULL,
    account_number text NOT NULL,
    account_name   text NOT NULL,
    narration      text NOT NULL CHECK (length(narration) BETWEEN 1 AND 100),
    status         text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'sent', 'failed')),
    -- The provider's own name for it, once it has one.
    provider_id    text UNIQUE CHECK (length(provider_id) BETWEEN 1 AND 100),
    -- What the provider charged us for it: our cost, not the user's.
    fee_kobo       bigint CHECK (fee_kobo >= 0),
    -- How it ended: the money leaving, or going back to the salary account.
    ledger_transaction_id uuid UNIQUE REFERENCES ledger_transactions (id),
    created_at     timestamptz NOT NULL DEFAULT now(),
    finished_at    timestamptz,
    UNIQUE (run_id, position),
    FOREIGN KEY (run_id, position) REFERENCES split_steps (run_id, position),
    FOREIGN KEY (run_id, user_id) REFERENCES split_runs (id, user_id),
    FOREIGN KEY (beneficiary_id, user_id) REFERENCES beneficiaries (id, user_id),
    CONSTRAINT payouts_finished CHECK (
        (status = 'pending') = (finished_at IS NULL AND ledger_transaction_id IS NULL)
    ),
    CONSTRAINT payouts_sent CHECK (
        (status = 'sent') = (provider_id IS NOT NULL AND fee_kobo IS NOT NULL)
    )
);
CREATE INDEX payouts_by_user ON payouts (user_id, created_at DESC);

ALTER TABLE payouts ENABLE ROW LEVEL SECURITY;

-- Users can see their own. Only the system sends them.
GRANT SELECT ON payouts TO paysplit_app, paysplit_system;
GRANT INSERT ON payouts TO paysplit_system;
GRANT UPDATE (status, provider_id, fee_kobo, ledger_transaction_id, finished_at)
    ON payouts TO paysplit_system;

CREATE POLICY own_rows ON payouts TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY everyone ON payouts TO paysplit_system USING (true);
