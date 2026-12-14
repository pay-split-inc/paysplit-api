# 5. Money correctness

[Report index](README.md) · Previous: [The API contract](04-api-contract.md) · Next: [Idempotency](06-idempotency.md)

## Amounts are whole kobo
Every amount is an integer number of kobo (₦1 = 100 kobo), never a float: floats aren't exact (`0.1 + 0.2 = 0.30000000000000004`), and small errors add up into missing kobo. In Rust, `Money` and `Amount` (1 to 10¹³ kobo) can't hold anything else, and every sum is checked for overflow ([`crates/domain/src/shared/`](../../crates/domain/src/shared)). Naira from Flutterwave (`2500.5`) is converted to kobo **from the digits**, never through float maths; anything with more than two decimals is refused.

## Percentages are basis points
1 basis point = 0.01%, so 100 = 1% and 10,000 = 100%. Whole-number maths again, fine enough for salaries. A 12.5% rule on ₦250,000 is `25,000,000 × 1,250 ÷ 10,000 = 3,125,000` kobo (₦31,250.00). The web app takes `12.5` from the user and sends `1250`.

## The split engine
[`crates/domain/src/splitting/engine.rs`](../../crates/domain/src/splitting/engine.rs) is pure code: no database, no provider, so every rule is tested in microseconds. Given the salary, what's available and the rules, it returns a plan:

1. **Only active rules**; drafts and paused rules are left out.
2. **Priority 1 first**, then 2, and so on; a tie goes to the rule created first.
3. **Percentages are of the whole salary**, not of what's left after earlier rules.
4. **A rule is paid in full or skipped, never part-paid.** A skipped rule is recorded as *insufficient funds*, with what it asked for and what was left; later rules still get their turn.
5. **Rounding is always down** to the kobo; a share that rounds to nothing is recorded as *too small*.
6. **Whatever isn't sent stays in the salary account.**

One test checks, across many mixes of rules and amounts, that **what's sent plus what's left always equals the salary**: no kobo made up or lost. The tests were written before the engine.

## Double-entry ledger
Wallets and balances exist only in our ledger; the real money sits in one Flutterwave balance. Every movement is a transaction whose debits equal its credits ([`migrations/20261211000001_create_ledger.sql`](../../migrations/20261211000001_create_ledger.sql), [`crates/infrastructure/src/ledger/`](../../crates/infrastructure/src/ledger)).

| Movement | Debit | Credit |
|---|---|---|
| Salary received | provider (what Flutterwave holds for us), fees | user's salary account |
| Wallet allocation | salary | wallet |
| Wallet back to salary | wallet | salary |
| Transfer started | salary | user's payout account (on its way) |
| Transfer completed | payout, fees | provider |
| Transfer failed | payout | salary |

**Checked twice:** in Rust before saving, and again by PostgreSQL at commit, with deferred constraint triggers. The database refuses a transaction that doesn't balance, has the wrong number of entries, touches another user's account, or takes a user's balance below zero. Ledger rows can't be updated or deleted: a mistake is corrected with a new, opposite transaction, so history is never rewritten. Balances are always added up from the entries, never stored, so they can't drift.

**Never below zero, even under concurrency:** before checking a balance, `post` locks the user's accounts in a fixed order, so two movements can't both spend the same money and two can't deadlock waiting for each other.

## One transaction per money movement
Everything that belongs together commits together, or not at all. For example, a salary arriving: the salary credit, the split run and its steps, the wallet credits, the transfers held for beneficiaries, the payout jobs and the notifications are **one** database transaction ([`crates/infrastructure/src/salary/mod.rs`](../../crates/infrastructure/src/salary/mod.rs), [`splitting/runs.rs`](../../crates/infrastructure/src/splitting/runs.rs)).

## Statuses that tell the truth
A split is *pending* while a transfer is on its way, then *successful* (every step went through), *partially completed* (some did) or *failed* (none did). It's worked out again from its steps whenever a transfer ends, so it can't disagree with them. Pending money is never shown as arrived: the dashboard counts "on its way" separately.

## The fee decision
Flutterwave keeps a fee on pay-ins (₦35 on ₦2,500) and charges one per transfer (₦10.75). **The user is credited the full amount they were paid, and pays nothing on transfers;** the fees are recorded in our own `fees` account as PaySplit's cost. Users trust a balance that matches their payslip.
