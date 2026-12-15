# 2. Architecture

[Report index](README.md) · Previous: [Summary](01-summary.md) · Next: [Tool choices](03-tool-choices.md)

## The system
```mermaid
flowchart LR
  B[Browser] -->|pages| V[Vercel: React app]
  B -->|/api/*| V
  V -->|rewrite, same site| R[Render: Rust API]
  R --> P[(Neon PostgreSQL<br/>data, ledger, jobs)]
  R --> U[(Upstash Redis<br/>limits, lockout, codes, tokens, bank list)]
  R -->|River job workers| P
  R --> F[Flutterwave<br/>accounts, pay-ins, transfers, banks]
  R --> D[Dojah<br/>BVN, NIN, liveness, face match]
  R --> E[Brevo<br/>email]
```

- The browser only ever talks to the Vercel domain. Vercel forwards `/api/*` to the API, so the login cookie can be `SameSite=Strict` and the API needs no CORS.
- **PostgreSQL is the only record of money.** Redis holds only things that may expire: if Redis were wiped, no money record would be lost.
- **Background jobs** (River) are rows in the same PostgreSQL database, so a job is saved in the same transaction as the data it acts on.

## The API's code: four layers
The Rust workspace follows domain-driven design, one crate per layer:

| Crate | Holds | May use |
|---|---|---|
| [`domain`](../../crates/domain/src) | Rules and types with no I/O: `Money`, the split engine, ledger postings, statuses | nothing of ours |
| [`application`](../../crates/application/src) | Use cases, and the traits (ports) they need for storage and providers | `domain` |
| [`infrastructure`](../../crates/infrastructure/src) | PostgreSQL, Redis, River jobs, Flutterwave, Dojah, Brevo | `application`, `domain` |
| [`api`](../../crates/api/src) | HTTP handlers, settings, wiring in `main.rs` | all |

So the money rules can be tested without a database, and a provider could be swapped without touching them. Inside each crate, code is grouped by business area: `identity`, `verification`, `salary`, `destinations`, `splitting`, `payouts`, `ledger`, `notifications`.

## The web app's code
The React app uses the same business areas as modules (`src/modules/<area>/`), each with only the layers it needs: `domain/` (types and rules), `application/` (TanStack Query hooks), `infrastructure/` (API calls), `ui/` (pages). Other code may import a module only through its `index.ts`, and API calls live only in `infrastructure/`. [dependency-cruiser](https://github.com/pay-split-inc/paysplit-web/blob/main/.dependency-cruiser.cjs) fails the lint if either rule is broken.

## A salary, from arrival to payout
```mermaid
sequenceDiagram
  participant FW as Flutterwave
  participant J as River job
  participant DB as PostgreSQL
  J->>FW: Has payment <reference> arrived? (verify_by_reference)
  FW-->>J: Successful, amount, fee
  J->>DB: One transaction: credit salary, split by active rules,<br/>credit wallets, hold beneficiary shares, save every step,<br/>queue a payout job each, write notifications
  J->>FW: Payout job: is there a transfer <payout ref>? If not, send it
  FW-->>J: NEW → … → SUCCESSFUL or FAILED
  J->>DB: One transaction: money leaves (or returns to salary), step and split status, notification
```

## Data
17 migrations in [`migrations/`](../../migrations). Every table with user data has **row-level security**, and the API uses three PostgreSQL logins: the owner (migrations only), `paysplit_app` (one user's rows, for signed-in requests) and `paysplit_system` (jobs and sign-in). See [Security and privacy](08-security-privacy.md).
