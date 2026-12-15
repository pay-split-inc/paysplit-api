# 9. Quality and testing

[Report index](README.md) · Previous: [Security and privacy](08-security-privacy.md) · Next: [Trade-offs](10-trade-offs.md)

## Tests
| Where | How many | What they prove |
|---|---|---|
| API: `domain` | Unit tests | Money and percentage rules, the split engine (15 rule-by-rule tests plus a check over many mixes that nothing is made up or lost), ledger postings, statuses, pay-day dates |
| API: `application` | Unit tests with fakes | Use cases such as "look a transfer up before sending it" |
| API: `infrastructure` | Against **real PostgreSQL and Redis**, each test with its own fresh database (`#[sqlx::test]`); providers stood in by wiremock | Row-level security, ledger constraints, locking, jobs really running in River, provider calls and their failures |
| API: HTTP (`crates/api/tests/`) | Full requests through the router | Every response **checked against the OpenAPI spec**, and every flow end to end: sign-up to log in, KYC, salary to split to payout, Run now, receipts, export, password recovery |
| **API total** | **317** | |
| Web | **26** (Vitest + Testing Library) | Sign-up, log-in, KYC and password-recovery screens driven as a user would, against a fake API; money parsing; naming devices for the activity page; the admin area turning customers away |

Tests describe behaviour, so their names read as rules: `a_payment_is_split_only_once`, `a_rule_that_does_not_fit_is_skipped_and_later_ones_still_run`, `nobody_learns_which_addresses_have_accounts`, `a_notification_is_emailed_once_without_what_the_user_typed`.

**Tried in a real browser too.** Each screen was used against the real API and the sandboxes (Playwright), including a full split with a real sandbox transfer that went from `NEW` to `SUCCESSFUL`.

## Automatic checks
| Check | Runs in |
|---|---|
| `cargo fmt --check`, `cargo clippy -D warnings` with pedantic lints, `unsafe` forbidden | CI on every push |
| All API tests against PostgreSQL 18 and Redis 8 (Docker Compose) | CI |
| The production Docker image builds | CI |
| Web: `tsc` strict, oxlint, dependency-cruiser module rules, `api:check` (types match the spec), Vitest | `pnpm lint`, `pnpm test` |

## Bugs the tests and checks caught
- **Midnight in Lagos.** A day filter written as `date AT TIME ZONE 'Africa/Lagos'` went through UTC first, so Nigerian days started at 01:00 UTC instead of 23:00 UTC the day before. Activity between midnight and 2am went on the wrong day, in the chart and the CSV statement. A chart test happened to run at 00:49 Lagos time and failed. Fixed, with a test pinned to 00:30.
- **The split engine,** written test-first: the first version passed 4 of 15 tests (shares were recorded as what was left, and the running total never went down). The tests pointed to both mistakes.
- **A discarded result:** a later version called `checked_sub` but threw its result away, so nothing was ever taken from the balance. 11 tests failed at once.
- **The admin area asked for data too early.** The first version of the admin overview fetched its figures before the page checked the user's role. The API refused it, so nothing leaked, but a web test written to check that a customer triggers no admin request failed, and the pages were changed to render their contents only for an admin.
- **Duplicate bank codes** from Flutterwave broke the bank dropdown; found by trying it in the browser.
- **Redis on the host:** every request that needed Redis failed with 503 because the URL used `redis://` where Upstash needs `rediss://`. Found in the first live check; now in the deployment notes.

## Code quality habits
- One spec, written first ([The API contract](04-api-contract.md)).
- Layers that can't be crossed: domain code can't touch the database; web pages can't call the API directly. Both enforced by the build.
- Money only in whole kobo, through types that can't hold anything else.
- Settings for every limit, timeout and lifetime, each with a default and a line in `.env.example` (a test checks they match).
- Comments explain why, not what.
- Small commits, each with a one-line message saying what changed, merged from `staging` to `main` by pull request.
