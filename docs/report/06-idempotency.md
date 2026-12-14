# 6. Idempotency: no money moves twice

[Report index](README.md) · Previous: [Money correctness](05-money-correctness.md) · Next: [Integrations](07-integrations.md)

Requests get retried, users double-click, providers answer twice, and background jobs run again after a crash. None of that may move money twice. PaySplit doesn't rely on one generic mechanism for this. Instead, **every place where money could move is protected in the database itself**, where the guarantee can't be bypassed by a bug elsewhere.

## 1. The ledger: one reference, one movement
Every ledger transaction has a **reference**, and PostgreSQL keeps references unique. `ledger::post` ([`crates/infrastructure/src/ledger/mod.rs`](../../crates/infrastructure/src/ledger/mod.rs)) inserts with `ON CONFLICT (reference) DO NOTHING`:
- the same reference with **identical** entries returns the first transaction's id: a retry is harmless and gets the same answer;
- the same reference with **different** entries is refused (`ReferenceReused`).

References come from things that are naturally unique:

| Movement | Reference |
|---|---|
| Salary received | `salary:flw:<Flutterwave transaction id>` |
| One step of a split | `split:<run id>:<position>` |
| Transfer completed / returned | `payout:<payout id>:sent` / `payout:<payout id>:returned` |
| Wallet back to salary | `wallet-return:<request id from the client>` |

## 2. A salary is credited once
[`PostgresSalary::receive`](../../crates/infrastructure/src/salary/mod.rs):
- locks the payment row (`FOR UPDATE`) and acts only if it's still `pending`, so two checks at the same moment can't both credit it;
- `salary_payments.provider_id` is **unique**, so one Flutterwave payment can't be credited to two of our payments;
- the ledger reference above is built from Flutterwave's own id.

## 3. A salary is split once
- The automatic split runs **inside the same transaction** that credits the salary, so there's no moment where the money is in the account unsplit.
- `split_runs.salary_payment_id` is **unique**: the database refuses a second split of the same payment.
- **Run now** sends back the `expected_available_kobo` from the preview the user agreed to. If the balance has changed since, including because a double click already split it, the answer is `409 balance_changed` and nothing moves ([`crates/infrastructure/src/splitting/run_now.rs`](../../crates/infrastructure/src/splitting/run_now.rs)).

## 4. A beneficiary is never paid twice
This is where money leaves for good, so it has the most care ([`crates/application/src/payouts/mod.rs`](../../crates/application/src/payouts/mod.rs)):
1. Each payout gets **our own reference** (`payout-<uuid>`, unique), saved **before anything is sent**, in the same transaction as the split.
2. Every attempt of the payout job **first looks the transfer up at Flutterwave by that reference**, and only sends it if Flutterwave has none. So if a send timed out after Flutterwave had accepted it, the retry finds the transfer instead of sending another.
3. Flutterwave itself refuses a second transfer with the same reference. Both behaviours were tested against the sandbox: a repeat send got `400 Payout with this ref already exists`, and `GET /v3/transfers?reference=` found the first.
4. Finishing a payout locks its row and acts only if it's still `pending`, so a late or repeated answer changes nothing ([`crates/infrastructure/src/payouts/mod.rs`](../../crates/infrastructure/src/payouts/mod.rs)).

## 5. Moving money back from a wallet
The web app creates a `request_id` when the dialog opens and sends it with the amount. It becomes the ledger reference (`wallet-return:<request_id>`), so:
- sending it again moves nothing more and returns the same wallet;
- the same id with a different amount is refused with `409 request_reused`.

This is a true idempotency key, scoped to the one endpoint that needed it.

## 6. Background jobs
Jobs are rows in PostgreSQL, inserted **in the same transaction** as the data they act on, so a crash can't leave a split without its payout job, or a payout job without its split. Every job checks state before acting (is the payment, or the payout, still `pending`?), so River running a job a second time is harmless.

## 7. Creating things twice
| Request sent twice | Result |
|---|---|
| Create a wallet | One wallet: names are unique per user (the second gets field code `taken`) |
| Add a beneficiary | One: the same bank account can't be added twice |
| Create a rule | One: one rule per wallet or beneficiary |
| Open the salary account | The existing account is returned |
| Sign up | Safe: the second attempt with the same email is handled without revealing anything |
| Mark notifications read, set pay day, pause or activate a rule | Same result the second time |

## Where it's weaker, honestly
- **Test pay-in** (`POST /v1/salary-payments/test`, sandbox only): each click asks the sandbox bank for a new payment. It's rate-limited and only test money, but not idempotent.
- **Notification emails** are sent *at least* once: if the server crashed between Brevo accepting an email and us recording that, the retry would send it again. A duplicate email, never duplicate money.
- **No general `Idempotency-Key` header** on every POST. The clean way to add one is a table keyed by (user, key) that stores the first response and replays it, about half a day's work. It wasn't needed for correctness, because every money path above already holds without it.
