# 11. Running it

[Report index](README.md) · Previous: [Trade-offs](10-trade-offs.md)

## What you need
Rust 1.100, Docker (for PostgreSQL 18 and Redis 8), Node with pnpm, and `just` (optional). Sandbox keys for Flutterwave (test mode), Dojah and Brevo.

## The API (`paysplit-api`)
```sh
cp .env.example .env     # fill in the keys; make secrets with: openssl rand -hex 32
just dev                 # starts PostgreSQL and Redis, sets up the database logins, runs the API on :8090
```
Without `just`: `docker compose up -d --wait`, then `cargo run -p api`. Migrations run by themselves when the API starts.

**Required settings:** `DATABASE_URL`, `DATABASE_APP_URL`, `DATABASE_SYSTEM_URL`, `REDIS_URL`, `OTP_SECRET`, `TOKEN_SECRET`, `ID_ENCRYPTION_KEY`, `BREVO_API_KEY`, `EMAIL_FROM`, `FLW_SECRET_KEY`, `DOJAH_APP_ID`, `DOJAH_SECRET_KEY`. Everything else has a safe default, listed with an explanation in [`.env.example`](../../.env.example).

**For the sandbox demo also set:** `TEST_PAYMENTS=true` (lets users ask the test bank for a salary) and `FLW_TRANSFER_REFERENCE_SUFFIX=_PMCK` (sandbox transfers succeed without a funded balance). Never set either with live keys.

## Making an administrator
There's no sign-up for admins. Sign up and verify an ordinary account, then run, with `DATABASE_URL` set to the owner's connection:
```sh
cargo run -p api -- make-admin someone@example.com     # locally
api make-admin someone@example.com                    # in the built image
```
On a host without a shell, the same can be done in the database console: `UPDATE users SET role = 'admin' WHERE email = '…' AND status = 'active';`. The admin area is at `/admin`; an **Admin** link appears in the header for administrators.

## The web app (`paysplit-web`)
```sh
pnpm install
pnpm dev                 # http://localhost:5173, with /api proxied to the API on :8090
pnpm api:sync            # after the API's openapi.yaml changes: copy it and regenerate the types
```

## Tests
```sh
# API: needs Docker for PostgreSQL and Redis
just test                # or: docker compose up -d --wait && cargo test --workspace
just check               # format and clippy

# Web
pnpm lint                # oxlint, module rules, API types up to date
pnpm typecheck
pnpm test
```
The API suite takes several minutes: each database test gets a fresh database.

## Deployment
| Part | Host | Notes |
|---|---|---|
| API | Render, free web service, Docker | Builds `main` from GitHub; health check `/healthz`; settings as above, with `LOG_FORMAT=json` and `TRUSTED_PROXIES=2` (Vercel, then Render) |
| Database | Neon PostgreSQL | Use the **direct** URL; [`docker/hosted_logins.sh`](../../docker/hosted_logins.sh) creates the two app logins and prints their URLs |
| Redis | Upstash | The URL must start with **`rediss://`** (TLS); `redis://` starts but every call fails |
| Web | Vercel | [`vercel.json`](https://github.com/pay-split-inc/paysplit-web/blob/main/vercel.json) rewrites `/api/*` to the Render API and everything else to `index.html`; no environment settings needed |
| Flutterwave | Dashboard | Turn on "Transfer via API" and the IP allowlist |

Merging `staging` into `main` deploys both apps.

## KYC Free SandBox Credentials
| NIN | BVN | Phone Number | Flutterwave Test Mode Account Number
|---| --- | --- | --- |
| 70123456789 | 22222222222 | 09011111111 | 0690000031 (Access Bank) -> For Beneficiary |

Use these credentials for the KYC check. The application runs on a sandbox that accepts only these credentials.