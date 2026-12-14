# 10. Trade-offs, limits and what's next

[Report index](README.md) · Previous: [Quality and testing](09-quality-and-testing.md) · Next: [Running it](11-running-it.md)

The brief says a smaller, correct slice beats a larger, broken one. When time forced a cut, a **whole feature** was left out rather than shipping something half-safe.

## Not built
| Feature | Why it was left out | What it would take |
|---|---|---|
| Admin login and screens | Every user-facing money path came first; admin is a separate set of routes and permissions | Admin role, its own login, read-only views over the existing tables |
| Audit-log screen | Events are already recorded (append-only `auth_events`); only the screen is missing | One read endpoint and a table view |
| Notification preferences | Notifications are about money moving, which users should see; opting out is optional per the PRD | A preferences table, checked before the email job sends |
| Flutterwave webhook | Polling already confirms every pay-in and transfer; a webhook would only trigger the same check sooner | An endpoint that verifies Flutterwave's signature, then queues the existing check |
| Analytics page | Not core to splitting a salary | Reports over the ledger |
| Identity checks outside Nigeria | The sandbox and the PRD's first market are Nigeria (BVN, NIN) | Another provider route per country |
| PDF statements | CSV covers reconciliation; PDF is presentation | A PDF renderer over the same query |
| A general `Idempotency-Key` header | Every money path is already idempotent at the database (see [Idempotency](06-idempotency.md)) | A table storing the first response per key |

## Known limits
- **Sandbox only.** No real money moves. Holding customers' money for real in Nigeria needs a licence, or a licensed partner holding it.
- **Transfer allowlist.** Production would need dedicated outbound IPs for Flutterwave; the sandbox doesn't check them.
- **Polling delay.** A pay-in is noticed within the check interval (30 seconds by default), and sandbox transfers can take a long time to be marked successful.
- **Balances are summed from entries** on every read. Fine at this size; at scale, add periodic balance snapshots.
- **One currency** (NGN).
- **Free hosting.** Render's free service sleeps when idle, and Neon's free compute hours are limited, so the first request after a while is slow.
- **The test suite is slow** (over 7 minutes for the API), because every database test gets its own fresh database with all migrations.
- **Sandbox quirks** limit what can be shown: every test account has the same number, Dojah passes every check, and names differ between Dojah calls.

## What we'd do next
1. The Flutterwave webhook, to react to pay-ins in seconds.
2. Admin screens and the audit-log view.
3. Notification preferences, and SMS for transfers.
4. Dedicated IPs and a production Flutterwave account behind a licensed partner.
5. Balance snapshots and pagination for long histories.
