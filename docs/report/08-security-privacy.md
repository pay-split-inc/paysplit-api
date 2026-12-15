# 8. Security and privacy

[Report index](README.md) · Previous: [Integrations](07-integrations.md) · Next: [Quality and testing](09-quality-and-testing.md)

Every number below is a setting with a safe default (see [Running it](11-running-it.md)).

## Accounts and sessions
- **Passwords:** at least 12 characters, up to 128, not the email's name or a common password; hashed with **Argon2id** (19 MiB, 2 passes). Long beats complicated.
- **Email verification and password recovery** use 6-digit codes, stored only as an HMAC, valid 10 minutes, 5 tries, one use. A code for one purpose can't be used for the other.
- **Access tokens** are 15-minute JWTs, but every request also checks that the session and the user are still live, so logging out or being suspended takes effect at once.
- **Refresh tokens** live in an `HttpOnly`, `Secure`, `SameSite=Strict` cookie that scripts can't read; they're replaced on every use, and **reuse of an old one ends the session** (a stolen token is caught). Sessions last 7 days unused, 30 days at most.
- **Password recovery ends every session,** in the same transaction as the new password.

## Abuse
- **Lockout:** 5 wrong passwords or codes in 15 minutes locks the address for 15 minutes, doubling up to 24 hours. Passwords and codes share one lock, so one can't be used to get extra guesses at the other.
- **Rate limits** per address and per IP on sign-up (5 / 30 an hour), log-in, code resends (one a minute), bank lookups (30 an hour), KYC checks (10 an hour), salary-account opening and test pay-ins.
- **Nobody can learn who has an account:** sign-up, resend-code and forgot-password answer the same for every address; a wrong password, a wrong code and an unknown address all get the same `incorrect_details`; password checks take as long when there's no account.

## Data access: row-level security
Every table with user data has PostgreSQL **row-level security**, and the API connects as three different logins:

| Login | Used for | Can see |
|---|---|---|
| owner | Migrations only | everything |
| `paysplit_app` | Signed-in requests | **only that user's rows**: the API sets the user for each transaction, and there's no way to query without one |
| `paysplit_system` | Jobs, sign-in | everyone's, with narrow grants |

Grants are column by column: a user can mark a notification read, but can't change its text; can set a pay day, but nothing else on the salary account; can't write to the ledger at all. A test fails if any table has no row-level security. The API refuses to start as a superuser, or as the wrong login.

## Personal data
- **ID numbers** (BVN, NIN) are encrypted with **AES-256-GCM**, with the user's id as associated data, so a number copied to another user's row won't decrypt. Only the last 4 digits are readable.
- **Selfies are never stored or logged**; only the result and the number of tries are kept.
- **Emails never contain text a user typed**, only our own words and amounts.
- **Logs** never include passwords, codes, tokens, full emails (they're masked, `a***@x.com`), ID numbers or photos.
- **CSV statements** guard against spreadsheet formula injection: a field starting with `=`, `+`, `-` or `@` is made plain text. Statements are sent with `Cache-Control: private, no-store`.

## The edge
- Security headers on every response: `Content-Security-Policy`, `Strict-Transport-Security`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`.
- A 15-second timeout on every request, a 64 KB body limit (3 MB for selfies), and every request gets an id for tracing.
- The caller's IP is taken from `X-Forwarded-For` only as far as our own proxies (Vercel, Render) are trusted (`TRUSTED_PROXIES`); anything further left may be forged.
- **Secrets** are only in the hosts' environment settings and a password manager, never in the repositories; `.env` is git-ignored, and the repositories are scanned before each push.
- Rust: `unsafe` code is forbidden in the whole workspace.

## Audit trail
Sign-ups, verifications, log-ins, failures, lockouts, sessions, password resets and refresh-token reuse are recorded in an **append-only** `auth_events` table: the database refuses updates and deletes, and only a migration can add a new kind of event. Each row has the outcome, a reason, the IP, the device, a request id and a masked email, never a password, code or token.

**Users can see their own.** The *Security activity* page (`/activity`, and the last five on Settings) lists the latest 50 events in plain words, such as "Failed log-in attempt · Chrome on Windows · 102.89.x.x", with failures, lockouts and caught stolen tokens shown in red, and advice to reset the password if something looks wrong. It's served by `GET /v1/me/activity`, which reads through the user-scoped database login, so **row-level security makes another user's events impossible to read**, not just filtered out ([`crates/infrastructure/src/identity/profiles.rs`](../../crates/infrastructure/src/identity/profiles.rs), test: [`crates/api/tests/activity.rs`](../../crates/api/tests/activity.rs)).

## Administrators
- **Nobody can become an admin through the API.** An admin is a user with `role = 'admin'`; the app's database login can't change that column, and no endpoint does. The operator runs `api make-admin <email>` (only an active account qualifies).
- **Checked on every request.** Admin endpoints take an `Admin` extractor that signs the caller in as usual, then reads the role from the database each time, so removing the role takes effect at once. Anyone else gets `403 admin_only`; a test checks every admin endpoint against a customer.
- **Admins use the same protections:** Argon2id passwords, lockout, sessions, password recovery.
- **Admin actions are audited.** Viewing a user (`admin_viewed_user`) and paying one in (`admin_test_payment`) are recorded with the admin as the actor, and the **customer sees them in their own security activity** ("An administrator viewed the account").
- **Admins see what the user sees, no more.** The user detail is read with the same user-scoped queries as the user's own screens, so ID and account numbers stay masked.
- **Admin pay-ins** work only in sandbox, only for a user with approved KYC and an open salary account (`409 not_eligible` otherwise), and go through the same confirm-then-split path as any salary.
- In the web app the admin area (`/admin`) is separate, with its own header, and a customer who opens it is told it isn't for them; its pages don't even request data unless the user is an admin (a web test checks this).
- **The audit log across all users** (`GET /v1/admin/audit`, the *Audit log* page) lists the latest 200 events, filterable by event type and by account email, with who did it, the outcome, the IP and the device.
