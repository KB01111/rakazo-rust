# Guarded Node auth sidecar

## Status

Task 1 is implemented on `rust-migration`: the dedicated token, shared private-peer guard, guarded
`/internal/auth/session` handler (the path is registered for every method, so a non-POST enters the
guard and gets the same empty 404; the app-wide CORS middleware still answers `OPTIONS` with 204
before the route), environment mount, `ALL /internal/auth/session` raw-route review entry, and the
`/internal` publication check. No Rust code, edge route, topology wiring, production
Compose/Caddy/deploy/health change, or vendor-specific auth code was added. Evidence is in
`.superpowers/sdd/auth-sidecar/task-1-report.md`.

## Goal

Add a private Node endpoint that lets the Rust API verify an existing Better Auth session without reimplementing auth. No Rust route uses it yet, no edge route changes, and no production traffic moves.

Design source: `rust/research/auth-boundary.md` and `apps/api/src/auth/request-session.ts`.

## Global constraints

- Better Auth remains the only auth authority.
- Rust will never parse cookies, decode bearers, read auth tables, or decide identity.
- Any optional identity provider remains optional through the existing generic OIDC path.
- No vendor-specific code, config name, route, or copy.
- Sidecar is private-network-only, secret-guarded, and mounted only when configured.
- The sidecar never answers 401. A guard or transport failure is 404 to Rust, which maps it to 503.
- No production Compose, Caddy, edge, deploy, or health-check change in this phase.
- No secrets in logs or response bodies.

## Endpoint

`POST /internal/auth/session`

Request from Rust:

```text
x-rakazo-sidecar-token: <RAKAZO_AUTH_SIDECAR_TOKEN>
content-type: application/json
content-length: 0
cookie: <client Cookie, verbatim, optional>
authorization: <client Authorization, verbatim, optional>
origin: <client Origin, verbatim, optional>
x-rakazo-space-id: <client header, optional>
x-rakazo-client-build: <client header, optional>
```

No forwarded headers, `host` override, `sec-fetch-*`, body, or proxy headers.

Responses:

| Status | Body                                      | Meaning                   |
| ------ | ----------------------------------------- | ------------------------- |
| 200    | `{"actor":{...},"sessionId":"..."}`       | authenticated             |
| 200    | `{"actor":null}`                          | no session/membership     |
| 403    | `{"refusal":"origin"}`                    | cross-site cookie refusal |
| 426    | `{"refusal":"client_update"}`             | client build refused      |
| 503    | `{"refusal":"outage"}` + `Retry-After: 5` | database/internal outage  |
| 500    | `{"refusal":"error"}`                     | other failure             |
| 404    | none                                      | guard refused             |

Every response gets `cache-control: no-store`, global CORS headers, `x-rakazo-build` when available, and any renewed `set-cookie` values.

## Task 1: Secret and env

- Add `resolveAuthSidecarToken` to `packages/core/src/node/secrets-guard.ts`.
- Use `resolveDedicatedSecret`; minimum 32 characters.
- Reject reuse of `BETTER_AUTH_SECRET`, `ENCRYPTION_KEY`, `SANDBOX_SUPERVISOR_TOKEN`, `SCREEN_PROXY_SECRET`, `RAKAZO_UPDATER_TOKEN`.
- Add `authSidecarToken?: string` to `apps/api/src/env.ts`; only mount when set.
- Dev fallback only outside production.
- Never log the token.

Tests: valid, short, reused, absent, production-absent.

## Task 2: Shared private-peer guard

Extract the `/internal/health` peer rule into a helper:

- Reuse `socketPeer`.
- Unmap IPv4-mapped addresses.
- Allow in-process (no peer).
- Reject public peers.
- Reject forwarded headers: `forwarded`, `x-forwarded-for`, `x-real-ip`, `x-forwarded-host`, `x-forwarded-proto`.
- Reject `sec-fetch-*`.

Use it in both `/internal/health` and the sidecar.

## Task 3: Sidecar handler

Create `apps/api/src/auth/auth-sidecar.ts`.

Order:

1. Guard: method POST, empty body, valid token, private peer, no forwarding/browser headers. Failure -> 404.
2. `clientUpdateRequired` -> 426.
3. `crossSiteCookieRequest` -> 403.
4. `requestSession(c.req.raw)`.
5. Return `{actor, sessionId}` or `{actor:null}`.
6. Let errors propagate to the HTTP error handler; do not catch into 401.

Mount in `app.ts` after `sendRenewedCookies`, before RPC.

Add `POST /internal/auth/session` to `SESSIONLESS_ROUTES` with the sidecar-token reason.

Tests no DB:

- missing/wrong token -> 404
- forwarded header -> 404
- browser-shaped request -> 404
- non-private peer helper
- wrong method -> 404
- malformed body -> 404
- mount absent without token

Tests with Postgres:

- cookie actor
- bearer actor
- foreign Space -> `actor:null`
- no membership -> null
- signed out -> null
- deactivated -> null
- renewed cookie only for incoming names
- renewal present on `actor:null`
- no token in body
- `cache-control: no-store`
- 426
- 403
- DB outage 503 + `Retry-After: 5`
- `/rpc/me` and sidecar renewal parity

## Task 4: Mechanical checks

- Add a check that no Caddyfile or edge route publishes `/internal`.
- Ensure `raw-routes.postgres.test.ts` still passes with the new `SESSIONLESS_ROUTES` entry.

## Verification

```sh
rtk pnpm --filter @rakazo/api check
rtk pnpm exec vitest run apps/api/src/auth/auth-sidecar.test.ts apps/api/src/auth/auth-sidecar.postgres.test.ts apps/api/src/auth/session-cookie-renewal.postgres.test.ts apps/api/src/http/raw-routes.postgres.test.ts
rtk pnpm checks
git diff --check
```

Postgres tests use the existing local test harness. If no database is available, run non-DB tests and report the blocked subset; do not fake evidence.

## Out of scope

- Rust verifier, presets route, edge route, topology proof, preview, production.
- Better Auth replacement or vendor-specific OIDC code.

Update `rust/MAP.md`, `rust/HANDOFF.md`, and the plan. Commit only intended files. Do not push. Return status, commit SHA, test summary, and concerns.
