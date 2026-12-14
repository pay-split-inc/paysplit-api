# paysplit-api
PaySplit helps salaried users automatically distribute confirmed salary payments into purpose-based Wallets and external Beneficiaries using rules they configure. Each eligible user receives a dedicated salary collection account.

**Live:** https://paysplit-snowy.vercel.app (web) · https://paysplit-api-k5gw.onrender.com (API) · **Web app code:** [paysplit-web](https://github.com/pay-split-inc/paysplit-web)

## The report
The full writeup, including the required tool-choice section, is in [`docs/report/`](docs/report/README.md):
[summary](docs/report/01-summary.md) · [architecture](docs/report/02-architecture.md) · [tool choices](docs/report/03-tool-choices.md) · [API contract](docs/report/04-api-contract.md) · [money correctness](docs/report/05-money-correctness.md) · [idempotency](docs/report/06-idempotency.md) · [integrations](docs/report/07-integrations.md) · [security](docs/report/08-security-privacy.md) · [testing](docs/report/09-quality-and-testing.md) · [trade-offs](docs/report/10-trade-offs.md) · [running it](docs/report/11-running-it.md)

## Approach, in short
- **Rust** (Axum, sqlx) in four layers: `domain` (rules, no I/O), `application` (use cases), `infrastructure` (PostgreSQL, Redis, River jobs, Flutterwave, Dojah, Brevo), `api` (HTTP).
- **Money** in whole kobo, a **double-entry ledger** checked by the database, every money movement in **one transaction**, and no money ever moving twice.
- **[`api/openapi.yaml`](api/openapi.yaml)** is written first and is the single source of truth; tests check every response against it.
- **Row-level security** on every table with user data.

## Run it
```sh
cp .env.example .env   # fill in the sandbox keys; see the comments in the file
just dev               # PostgreSQL + Redis in Docker, database logins, API on :8090
just test              # all tests (needs Docker)
just check             # format and clippy
```
Without `just`: `docker compose up -d --wait`, then `cargo run -p api` or `cargo test --workspace`. Details and deployment: [running it](docs/report/11-running-it.md).
