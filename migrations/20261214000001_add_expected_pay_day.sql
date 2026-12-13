-- The day of the month a user expects their salary, to show when the next split should
-- run. Only a guide: a split still runs when money actually arrives.
ALTER TABLE salary_accounts
    ADD COLUMN expected_pay_day smallint CHECK (expected_pay_day BETWEEN 1 AND 31);

-- The user sets it themselves; nothing else about the account is theirs to change.
GRANT UPDATE (expected_pay_day) ON salary_accounts TO paysplit_app;
