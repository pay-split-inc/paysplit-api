# 1. Summary

[Report index](README.md) · Next: [Architecture](02-architecture.md)

## What PaySplit does
1. A user signs up, verifies their email and passes **KYC** (BVN or NIN, then a live selfie matched against the ID record).
2. They get a **salary account**: a real account number at Flutterwave that their employer can pay into.
3. They create **wallets** (pots for goals, such as rent or savings) and **beneficiaries** (bank accounts of people they support, with the account holder's name checked with the bank).
4. They write **split rules**: send a fixed amount or a percentage to a wallet or beneficiary, in priority order.
5. When salary lands, PaySplit **splits it at once**, in one database transaction: wallets are credited in our ledger, and beneficiaries are paid by bank transfer. Whatever the rules don't take stays in the salary account.
6. Later, the user can **Run now** on what's left (after a preview), move money **back from a wallet**, and see every movement, receipt and split, step by step.

## Links
| | |
|---|---|
| Live app | https://paysplit-snowy.vercel.app |
| API | https://paysplit-api-k5gw.onrender.com (health: `/healthz`) |
| API reference | [`api/openapi.yaml`](../../api/openapi.yaml): 47 paths, 58 operations |
| Code | [paysplit-api](https://github.com/pay-split-inc/paysplit-api) (Rust), [paysplit-web](https://github.com/pay-split-inc/paysplit-web) (React) |
| Demo video | *Link to be added* |

Everything runs against **sandboxes** (Flutterwave, Dojah): no real money moves.

## What's done
| Area | Built |
|---|---|
| Accounts | Sign-up, email verification by code, log in, refresh, log out, password recovery by code, lockout, rate limits, a **security activity** page (the account's own audit trail) |
| KYC | Profile, BVN or NIN check, selfie liveness and match (Dojah), encrypted ID numbers |
| Salary account | Flutterwave virtual account, test pay-ins (sandbox), payments confirmed with Flutterwave before they count, expected pay day |
| Destinations | Wallets (with targets) and beneficiaries (bank list, account-name check), edit and remove |
| Split rules | Fixed or percentage, priority 1–10, draft / active / paused, edit, history kept after deletion |
| Splitting | Automatic on salary arrival, Run now with preview, every step recorded (including skipped ones) |
| Payouts | Flutterwave transfers that can never be paid twice; failed ones returned to the salary account |
| Money history | Double-entry ledger, transactions list with filters and search, receipts, CSV statement, cash-flow chart |
| Notifications | In the app (bell, dashboard) and by email, for salary, splits and transfers |
| Admin | A separate admin area: platform overview, user search and full user detail, test salary pay-ins for eligible users, salary payments across the platform, and the audit log across all users |
| Quality | OpenAPI-first contract, 317 API tests, 26 web tests, CI, lint and architecture rules |

## What isn't
Admin profile editing and suspending users, notification preferences, the Flutterwave webhook (polling does its job), analytics, and identity checks outside Nigeria. The reasons are in [Trade-offs](10-trade-offs.md).
