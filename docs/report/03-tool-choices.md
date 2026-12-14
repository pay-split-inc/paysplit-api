# 3. Tool choices, and why

[Report index](README.md) · Previous: [Architecture](02-architecture.md) · Next: [The API contract](04-api-contract.md)

The brief asks for every tool, sandbox, platform, language and framework, and the reason for each. The common thread: **PaySplit moves people's money, so every choice favours correctness you can check over speed of writing.**

## Languages and frameworks
| Choice | Used for | Why | Considered instead |
|---|---|---|---|
| **Rust** (1.100, edition 2024) | The API | The type system makes invalid money states hard to write: `Money` can't be negative or a float, a `Percentage` can't exceed 100%, every error must be handled. No garbage-collector pauses, small memory use on a free host. | Go (simpler, but nil and silent zero values are risky around money); Node (fast to write, weaker guarantees) |
| **Axum** 0.8 | HTTP | Built on Tokio and Tower, so timeouts, body limits, request ids and security headers are standard middleware. Extractors keep handlers small and typed. | Actix Web (fine too; Axum fits Tower better) |
| **sqlx** 0.9 | Database access | Plain SQL, so constraints, row locks (`FOR UPDATE`) and row-level security are visible and under control. No ORM hiding what runs. | Diesel, SeaORM |
| **React** 19 + **TypeScript** 6 | The web app | The team's strongest UI stack; strict TypeScript catches API mistakes at build time (see [The API contract](04-api-contract.md)). | — |
| **Vite** 8 | Web build and dev server | Fast, and its dev proxy gives the browser one origin, exactly as production does. | Next.js (server rendering isn't needed for a signed-in app) |
| **TanStack Query** and **TanStack Router** | Server data and routing | Query handles caching, refetching and polling (pending payments, notifications); Router gives typed links, so a broken path fails the build. | Redux, React Router |
| **Tailwind CSS** 4 | Styling | Fast to match the Figma design consistently, no CSS files to keep in step. | CSS modules |

## Data, jobs and caching
| Choice | Used for | Why |
|---|---|---|
| **PostgreSQL** (hosted on **Neon**) | All data, the ledger, job queue | Transactions, row locks, unique and CHECK constraints, and **row-level security**: the database itself refuses unbalanced ledger entries, negative balances, duplicate references and reading another user's rows. Neon: free, serverless, branchable. |
| **River** (`riverqueue` 0.6, pinned exactly) | Background jobs: confirming pay-ins, sending payouts, emails | Jobs are rows in PostgreSQL, so a job is saved **in the same transaction** as the money movement it belongs to: either both exist or neither. Retries with backoff, and "snooze" for waiting without using up retries. Pinned because the crate is young. |
| **Redis** (hosted on **Upstash**) | Rate limits, login lockout, one-time codes, refresh tokens, bank-list cache | Fast counters with expiry, and atomic Lua scripts. Nothing about money lives here: if Redis were wiped, no money record would be lost. Upstash: free, durable, TLS (`rediss://`). Render's free Redis loses data on restart, which would log everyone out. |

## Providers and sandboxes
| Choice | Used for | Why | Considered instead |
|---|---|---|---|
| **Flutterwave** (v3, test mode) | Salary accounts (virtual account numbers), pay-in confirmation, bank list, account-name lookup, transfers | One provider covers everything money needs to do outside our ledger, and its sandbox can pay a test account by itself, so the whole flow can be demonstrated. | **Paystack**: a starter business can't create virtual accounts. **Monnify**: sign-up needs a registered organisation. Both checked on day one. |
| **Dojah** (sandbox) | BVN and NIN lookups, selfie liveness, face match against the ID record | Covers both Nigerian IDs and liveness in one API, with a free sandbox. | — |
| **Brevo** | Email (codes, password recovery, notifications) | Free tier (300 emails a day), simple HTTP API, verified sender. | — |
| Our own **ledger** | Wallets, balances, history | Flutterwave holds the real money in one balance; wallets and splits are ours. Its payout subaccounts are deprecated. See [Money correctness](05-money-correctness.md). | Provider-side wallets |

## Hosting
| Choice | Used for | Why |
|---|---|---|
| **Render** (free web service, Docker) | The API | Builds the Dockerfile from GitHub on every merge to `main`. The Dockerfile uses cargo-chef, so dependencies are cached and a code change rebuilds in minutes. Migrations run when the API starts. |
| **Vercel** | The web app | Serves the built files, and **rewrites `/api/*` to Render**, so the browser sees one site. That keeps the login cookie `SameSite=Strict` and the API free of CORS. GitHub Pages was rejected: no rewrites, so the cookie would have to be weakened to `SameSite=None` with CSRF protection added. |
| Render's outbound IP ranges | Flutterwave's transfer allowlist | A fixed-IP proxy (Fixie) needs a card. The sandbox only checks that allowlisting is on; production would need dedicated IPs. See [Integrations](07-integrations.md). |

## Engineering tools
| Choice | Used for | Why |
|---|---|---|
| **OpenAPI 3.1**, hand-written | The API contract | Written before each handler; the single source of truth for both apps. See [The API contract](04-api-contract.md). |
| **openapi-typescript** + **openapi-fetch** | Web API types and calls | Types generated from the spec, so the web app can't call an endpoint or read a field that doesn't exist. |
| **cargo test**, `#[sqlx::test]`, **wiremock** | API tests | Each database test gets its own fresh database; wiremock stands in for Flutterwave, Dojah and Brevo, including their failures. |
| **Vitest** + Testing Library | Web tests | Tests drive the UI as a user would, against a fake API. |
| **Playwright** | Trying the real app in a browser | Screens were tried end to end against the real API and the sandboxes, not only in tests. |
| **clippy** (`-D warnings`, pedantic lints), **rustfmt** | Rust lint and format | Enforced in CI. |
| **oxlint**, **dependency-cruiser** | Web lint and architecture | dependency-cruiser enforces the module boundaries described in [Architecture](02-architecture.md). |
| **GitHub Actions** | CI | Format, clippy, all tests against real PostgreSQL and Redis (Docker Compose), and the Docker image build, on every push. |
| **Docker Compose** | Local PostgreSQL and Redis | The same services on a laptop and in CI. |
| **Argon2id**, **AES-256-GCM**, **HMAC-SHA256**, **JWT** | Passwords, ID numbers, codes and tokens, access tokens | Standard, well-reviewed primitives; see [Security and privacy](08-security-privacy.md). |
| **Figma** | Design | The provided design; screens were built to match it. |
| **Claude Code** | Pair programming | Used throughout for design discussion, code, tests and review. Every change was reviewed, and checked by the tests and linters above. |
