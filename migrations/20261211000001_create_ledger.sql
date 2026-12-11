-- Double-entry bookkeeping: every movement of money is a transaction whose debits and
-- credits match. Balances are added up from the entries, never stored.

CREATE TABLE ledger_accounts (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    -- A user's money, which can't go below zero:
    --   salary:   in their salary account
    --   wallet:   in one of their wallets
    --   payout:   on its way to a beneficiary
    -- Ours:
    --   provider: what the payment provider holds for us
    --   fees:     what the provider charged us
    kind       text NOT NULL CHECK (kind IN ('salary', 'wallet', 'payout', 'provider', 'fees')),
    user_id    uuid REFERENCES users (id), -- NULL: ours
    created_at timestamptz NOT NULL DEFAULT now(),
    closed_at  timestamptz,
    CONSTRAINT ledger_accounts_owner
        CHECK ((kind IN ('salary', 'wallet', 'payout')) = (user_id IS NOT NULL))
);
CREATE INDEX ledger_accounts_by_user ON ledger_accounts (user_id);
-- Many wallets, but one of everything else.
CREATE UNIQUE INDEX ledger_accounts_one_per_user ON ledger_accounts (user_id, kind)
    WHERE user_id IS NOT NULL AND kind <> 'wallet';
CREATE UNIQUE INDEX ledger_accounts_one_of_ours ON ledger_accounts (kind)
    WHERE user_id IS NULL;

INSERT INTO ledger_accounts (kind) VALUES ('provider'), ('fees');

CREATE TABLE ledger_transactions (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id     uuid NOT NULL REFERENCES users (id),
    kind        text NOT NULL CHECK (kind IN (
        'salary_received', 'wallet_allocation', 'wallet_return',
        'payout_started', 'payout_completed', 'payout_failed')),
    -- The same movement always has the same reference, so it can't be saved twice.
    reference   text NOT NULL UNIQUE CHECK (length(reference) BETWEEN 1 AND 100),
    -- Fixed from the start, so no entry can be added later.
    entry_count integer NOT NULL CHECK (entry_count >= 2),
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ledger_transactions_by_user ON ledger_transactions (user_id, created_at DESC);

CREATE TABLE ledger_entries (
    transaction_id uuid NOT NULL REFERENCES ledger_transactions (id),
    account_id     uuid NOT NULL REFERENCES ledger_accounts (id),
    side           text NOT NULL CHECK (side IN ('debit', 'credit')),
    amount_kobo    bigint NOT NULL CHECK (amount_kobo > 0),
    PRIMARY KEY (transaction_id, account_id)
);
CREATE INDEX ledger_entries_by_account ON ledger_entries (account_id)
    INCLUDE (side, amount_kobo);

-- `security_invoker`: without it, the view would skip row-level security.
-- What we owe a user grows with credits; what we hold or spend grows with debits.
CREATE VIEW ledger_balances WITH (security_invoker = true) AS
SELECT a.id AS account_id, a.user_id,
       coalesce(sum(CASE WHEN (e.side = 'credit') = (a.user_id IS NOT NULL)
                         THEN e.amount_kobo ELSE -e.amount_kobo END), 0)::bigint AS balance_kobo
FROM ledger_accounts a LEFT JOIN ledger_entries e ON e.account_id = a.id
GROUP BY a.id;

-- The API checks these too. This makes sure no bug or stray query gets past them.
CREATE FUNCTION check_ledger_transaction() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    checked ledger_transactions;
    found_count integer;
    difference numeric;
BEGIN
    IF TG_TABLE_NAME = 'ledger_transactions' THEN
        checked := NEW;
    ELSE
        SELECT * INTO STRICT checked FROM ledger_transactions WHERE id = NEW.transaction_id;
    END IF;

    SELECT count(*), sum(CASE side WHEN 'debit' THEN amount_kobo ELSE -amount_kobo END)
    INTO found_count, difference
    FROM ledger_entries WHERE transaction_id = checked.id;

    IF found_count <> checked.entry_count THEN
        RAISE EXCEPTION 'ledger transaction % has the wrong number of entries', checked.id;
    ELSIF difference <> 0 THEN
        RAISE EXCEPTION 'ledger transaction % does not balance', checked.id;
    ELSIF EXISTS (
        SELECT FROM ledger_entries e JOIN ledger_accounts a ON a.id = e.account_id
        WHERE e.transaction_id = checked.id AND a.user_id <> checked.user_id
    ) THEN
        RAISE EXCEPTION 'ledger transaction % uses another user''s account', checked.id;
    ELSIF EXISTS (
        SELECT FROM ledger_entries e JOIN ledger_balances b ON b.account_id = e.account_id
        WHERE e.transaction_id = checked.id AND b.user_id IS NOT NULL AND b.balance_kobo < 0
    ) THEN
        RAISE EXCEPTION 'ledger transaction % spends more than there is', checked.id;
    END IF;
    RETURN NULL;
END;
$$;

-- Deferred: they run at commit, once every entry is in.
CREATE CONSTRAINT TRIGGER ledger_transactions_are_valid
    AFTER INSERT ON ledger_transactions DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION check_ledger_transaction();
CREATE CONSTRAINT TRIGGER ledger_entries_are_valid
    AFTER INSERT ON ledger_entries DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION check_ledger_transaction();

CREATE TRIGGER ledger_transactions_append_only
    BEFORE UPDATE OR DELETE OR TRUNCATE ON ledger_transactions
    FOR EACH STATEMENT EXECUTE FUNCTION reject_change();
CREATE TRIGGER ledger_entries_append_only
    BEFORE UPDATE OR DELETE OR TRUNCATE ON ledger_entries
    FOR EACH STATEMENT EXECUTE FUNCTION reject_change();

ALTER TABLE ledger_accounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE ledger_transactions ENABLE ROW LEVEL SECURITY;
ALTER TABLE ledger_entries ENABLE ROW LEVEL SECURITY;

-- Users can read their own money's history. Only the system moves money.
GRANT SELECT ON ledger_accounts, ledger_transactions, ledger_entries, ledger_balances
    TO paysplit_app, paysplit_system;
GRANT INSERT ON ledger_accounts, ledger_transactions, ledger_entries TO paysplit_system;
GRANT UPDATE (closed_at) ON ledger_accounts TO paysplit_system;

CREATE POLICY own_rows ON ledger_accounts TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY own_rows ON ledger_transactions TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY own_rows ON ledger_entries TO paysplit_app
    USING (account_id IN (
        SELECT id FROM ledger_accounts WHERE user_id = (SELECT current_app_user())
    ));

CREATE POLICY everyone ON ledger_accounts TO paysplit_system USING (true);
CREATE POLICY everyone ON ledger_transactions TO paysplit_system USING (true);
CREATE POLICY everyone ON ledger_entries TO paysplit_system USING (true);
