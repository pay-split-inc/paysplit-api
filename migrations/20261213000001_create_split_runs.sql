-- Splits that were carried out. Each keeps a copy of what its rules said at the time, so
-- the history stays the same when a rule or destination is later changed or removed.

-- Lets a run insist that its salary payment belongs to the same user.
ALTER TABLE salary_payments ADD CONSTRAINT salary_payments_id_and_user UNIQUE (id, user_id);

CREATE TABLE split_runs (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id           uuid NOT NULL REFERENCES users (id),
    trigger           text NOT NULL CHECK (trigger IN ('salary', 'manual')),
    -- Unique, so a payment is split at most once.
    salary_payment_id uuid UNIQUE,
    -- Percentages are of `base_kobo`; `available_kobo` is what could be shared out.
    base_kobo         bigint NOT NULL CHECK (base_kobo > 0),
    available_kobo    bigint NOT NULL CHECK (available_kobo > 0),
    -- What stayed in the salary account.
    remainder_kobo    bigint NOT NULL CHECK (remainder_kobo BETWEEN 0 AND available_kobo),
    status            text NOT NULL
        CHECK (status IN ('pending', 'successful', 'partially_completed', 'failed')),
    created_at        timestamptz NOT NULL DEFAULT now(),
    finished_at       timestamptz,
    CONSTRAINT split_runs_payment CHECK ((trigger = 'salary') = (salary_payment_id IS NOT NULL)),
    CONSTRAINT split_runs_finished CHECK ((status = 'pending') = (finished_at IS NULL)),
    FOREIGN KEY (salary_payment_id, user_id) REFERENCES salary_payments (id, user_id),
    UNIQUE (id, user_id)
);
CREATE INDEX split_runs_by_user ON split_runs (user_id, created_at DESC);

-- One per active rule, in the order they ran.
CREATE TABLE split_steps (
    run_id         uuid NOT NULL,
    position       smallint NOT NULL CHECK (position >= 1),
    user_id        uuid NOT NULL,
    rule_id        uuid NOT NULL,
    rule_name      text NOT NULL CHECK (length(rule_name) BETWEEN 1 AND 100),
    priority       smallint NOT NULL CHECK (priority BETWEEN 1 AND 10),
    wallet_id      uuid,
    beneficiary_id uuid,
    -- What the rule asked for: zero when its share rounds down to nothing.
    requested_kobo bigint NOT NULL CHECK (requested_kobo >= 0),
    -- When skipped for lack of money: what was left when its turn came.
    available_kobo bigint CHECK (available_kobo >= 0 AND available_kobo < requested_kobo),
    status         text NOT NULL CHECK (status IN (
        'allocated', 'pending', 'sent', 'failed', 'insufficient_funds', 'too_small')),
    -- The movement out of the salary account, when the rule's share was taken.
    ledger_transaction_id uuid UNIQUE REFERENCES ledger_transactions (id),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (run_id, position),
    FOREIGN KEY (run_id, user_id) REFERENCES split_runs (id, user_id),
    FOREIGN KEY (rule_id, user_id) REFERENCES split_rules (id, user_id),
    FOREIGN KEY (wallet_id, user_id) REFERENCES wallets (id, user_id),
    FOREIGN KEY (beneficiary_id, user_id) REFERENCES beneficiaries (id, user_id),
    CONSTRAINT split_steps_one_destination CHECK (num_nonnulls(wallet_id, beneficiary_id) = 1),
    CONSTRAINT split_steps_moved CHECK (
        (status IN ('allocated', 'pending', 'sent', 'failed'))
            = (ledger_transaction_id IS NOT NULL AND requested_kobo > 0)
    ),
    CONSTRAINT split_steps_skipped CHECK (
        (status = 'insufficient_funds') = (available_kobo IS NOT NULL)
    ),
    CONSTRAINT split_steps_too_small CHECK ((status = 'too_small') = (requested_kobo = 0)),
    -- Wallets are filled at once; only a transfer to a beneficiary can wait or fail.
    CONSTRAINT split_steps_wallet CHECK (status <> 'allocated' OR wallet_id IS NOT NULL),
    CONSTRAINT split_steps_transfer CHECK (
        status NOT IN ('pending', 'sent', 'failed') OR beneficiary_id IS NOT NULL
    )
);
CREATE INDEX split_steps_by_rule ON split_steps (rule_id);

ALTER TABLE split_runs ENABLE ROW LEVEL SECURITY;
ALTER TABLE split_steps ENABLE ROW LEVEL SECURITY;

-- Users can see their own. Only the system carries out a split.
GRANT SELECT ON split_runs, split_steps TO paysplit_app, paysplit_system;
GRANT INSERT ON split_runs, split_steps TO paysplit_system;
GRANT UPDATE (status, finished_at) ON split_runs TO paysplit_system;
GRANT UPDATE (status, updated_at) ON split_steps TO paysplit_system;

CREATE POLICY own_rows ON split_runs TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY own_rows ON split_steps TO paysplit_app
    USING (user_id = (SELECT current_app_user()));

CREATE POLICY everyone ON split_runs TO paysplit_system USING (true);
CREATE POLICY everyone ON split_steps TO paysplit_system USING (true);
