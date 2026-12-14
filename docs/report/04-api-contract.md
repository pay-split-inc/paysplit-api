# 4. The API contract: one source of truth

[Report index](README.md) · Previous: [Tool choices](03-tool-choices.md) · Next: [Money correctness](05-money-correctness.md)

## The rule
[`api/openapi.yaml`](../../api/openapi.yaml) (OpenAPI 3.1) is the **only** description of the API. It's written **by hand, before the handler**, and nothing else is allowed to disagree with it: not the Rust code, not the web app.

Each endpoint in it has an `operationId`, a summary, a description of the behaviour clients rely on (rate limits, what's the same for known and unknown accounts, what happens when it's repeated), a strict request schema (`additionalProperties: false`, formats, limits), and **every** status the handler or its middleware can return, with the error codes for each. Today: 40 paths, 51 operations.

## How the API is kept honest
| Check | Where | Fails when |
|---|---|---|
| The spec is valid OpenAPI 3.1 | [`crates/api/tests/openapi.rs`](../../crates/api/tests/openapi.rs) | The file doesn't parse or validate |
| The router's routes and the spec's paths match exactly | same file | A route exists without a spec entry, or the other way round |
| Every response matches the spec | `check_response` in [`crates/api/tests/common/mod.rs`](../../crates/api/tests/common/mod.rs), called by every handler test | A status isn't documented, or the body has a field or type the spec doesn't allow |
| Example requests match the spec | `check_request`, same file | The documented request shape is wrong |

So adding a route, a field, a status or an error code without updating the spec fails CI.

## How the web app is kept in step
```mermaid
flowchart LR
  S[paysplit-api/api/openapi.yaml] -->|pnpm api:sync: copy| C[paysplit-web/api/openapi.yaml]
  C -->|openapi-typescript| T[schema.gen.ts: types]
  T --> F[openapi-fetch client in each module's infrastructure/]
  F --> UI[hooks and pages]
```
- `pnpm api:sync` copies the spec into the web repo and generates [`schema.gen.ts`](https://github.com/pay-split-inc/paysplit-web/blob/main/src/shared/infrastructure/schema.gen.ts). Neither file is edited by hand.
- `pnpm lint` runs `api:check`, which fails if the copy or the generated types are out of date.
- Every call goes through the typed `openapi-fetch` client, so the path, the request body and the response are all checked by TypeScript. Calls are allowed only in a module's `infrastructure/` folder (dependency-cruiser).

**Result:** renaming a field or removing an endpoint breaks the API's tests, or the web app's typecheck, before it can ship.

## Breaking changes
A change that would break a documented field or error code is treated as a versioning decision and agreed first. Additions (a new field, a new endpoint) are made freely, in the same commit as the code.
