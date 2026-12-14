# PaySplit: project report

PaySplit gives a salaried person a salary account. When their pay lands, their own rules share it out at once: into wallets for their goals, and to the people they support.

This report explains what was built, how, and why. Read it in order, or jump to the part you're assessing.

| # | File | What it covers |
|---|---|---|
| 1 | [Summary](01-summary.md) | What PaySplit does, live links, what's done and what isn't |
| 2 | [Architecture](02-architecture.md) | The system, the code layout, how a request flows |
| 3 | [Tool choices](03-tool-choices.md) | Every tool, sandbox, platform, language and framework, and why (the required writeup) |
| 4 | [The API contract](04-api-contract.md) | Why the OpenAPI file is the single source of truth, and how that's enforced |
| 5 | [Money correctness](05-money-correctness.md) | Kobo, basis points, the split engine, the double-entry ledger |
| 6 | [Idempotency](06-idempotency.md) | How no money ever moves twice |
| 7 | [Integrations](07-integrations.md) | Flutterwave, Dojah and Brevo: reconciliation, retries, sandbox findings |
| 8 | [Security and privacy](08-security-privacy.md) | Auth, sessions, abuse limits, row-level security, personal data |
| 9 | [Quality and testing](09-quality-and-testing.md) | Tests, CI, linting, and the bugs the tests caught |
| 10 | [Trade-offs](10-trade-offs.md) | What was cut and why, known limits, what's next |
| 11 | [Running it](11-running-it.md) | Local setup, settings, deployment, running the tests |

**Live app:** https://paysplit-snowy.vercel.app · **API:** https://paysplit-api-k5gw.onrender.com · **Code:** [paysplit-api](https://github.com/pay-split-inc/paysplit-api), [paysplit-web](https://github.com/pay-split-inc/paysplit-web)
