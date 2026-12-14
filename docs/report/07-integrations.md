# 7. Integrations

[Report index](README.md) · Previous: [Idempotency](06-idempotency.md) · Next: [Security and privacy](08-security-privacy.md)

All three providers run against their **sandboxes**, with real API calls; tests use [wiremock](https://github.com/LukeMathWalker/wiremock-rs) stand-ins so failures can be tested too. Every call has a timeout, never follows a redirect (our key mustn't be sent elsewhere), and keeps the provider's raw message out of logs when it might repeat someone's details.

## Flutterwave (v3)
| Need | Endpoint | Code |
|---|---|---|
| Salary account | `POST /v3/virtual-account-numbers` (permanent, needs the BVN) | [`flutterwave/collections.rs`](../../crates/infrastructure/src/flutterwave/collections.rs) |
| Test pay-in (sandbox) | One-time account with an amount, which the sandbox pays by itself | same |
| Confirming a pay-in | `GET /v3/transactions/verify_by_reference` | same |
| Bank list | `GET /v3/banks/NG`, cached in Redis | [`flutterwave/banks.rs`](../../crates/infrastructure/src/flutterwave/banks.rs) |
| Who owns an account | `POST /v3/accounts/resolve` | same |
| Payouts | `POST /v3/transfers`, `GET /v3/transfers?reference=` | [`flutterwave/transfers.rs`](../../crates/infrastructure/src/flutterwave/transfers.rs) |

### Reconciliation: never trust, always confirm
- **Pay-ins.** We save the pending payment and its job *before* asking Flutterwave, so a payment that arrives is never lost track of. The job asks Flutterwave whether that exact reference was paid; only Flutterwave's answer credits the user. While nothing has arrived, the job *snoozes* (which doesn't use up retries); real errors retry with backoff; after an hour it gives up and marks the payment failed. A webhook, when added, would only trigger this same check.
- **Payouts.** Look up by our reference, send only if not found (see [Idempotency](06-idempotency.md)). `NEW` and `PENDING` mean wait; `SUCCESSFUL` completes it, recording Flutterwave's fee; `FAILED` returns the money to the salary account **with a new ledger entry**, never by editing the old one. A 4xx refusal is looked up once more before it counts as "never made"; 401, 403, 429 and 5xx are treated as uncertain and retried.
- **Amounts.** Naira numbers are converted to kobo from their digits, and the currency must be NGN.

### What the sandbox taught us (tested, not assumed)
- **Every virtual account in test mode has the same number** (`0067100155`), and the payer's name is replaced, so payments are matched by our reference only, and account numbers aren't unique in our database.
- A permanent account isn't paid in test mode, but a **one-time account with an amount is paid automatically** about ten seconds later: that's how test pay-ins work.
- **Transfers with a reference ending `_PMCK` succeed even with an empty balance**; others fail with "Insufficient funds". We add the suffix only in sandbox (`FLW_TRANSFER_REFERENCE_SUFFIX`), so live references are untouched.
- **Transfers need an IP allowlist.** Flutterwave refuses CIDR ranges, and Render's outbound addresses are shared ranges. The sandbox only checks that the allowlist is switched on, not the caller's IP, so the demo works; production would need dedicated IPs. The secret key, not the allowlist, is the real protection.
- **The bank list repeats some bank codes** under different names; the web app handles that.
- Payout subaccounts are deprecated, which confirmed keeping wallets in our own ledger.

## Dojah (KYC)
BVN and NIN lookups, liveness and face match against the ID record ([`crates/infrastructure/src/dojah/mod.rs`](../../crates/infrastructure/src/dojah/mod.rs)). Liveness is checked first, so a face match isn't paid for when the photo isn't live. The sandbox passes everything (even a blank image) and returns different names for the same ID, so failed and pending cases are tested against our own fake provider. A cold sandbox call took about 20 seconds, so its timeout is a setting (`DOJAH_TIMEOUT`). Each check costs money, so they're limited (10 an hour per person).

## Brevo (email)
Codes, password recovery and notifications ([`crates/infrastructure/src/email.rs`](../../crates/infrastructure/src/email.rs)). Emails are sent by background jobs, never inside a request, and **never contain anything a user typed** (a name, a wallet name): otherwise a stranger could sign up with someone else's address and make us deliver their text.
