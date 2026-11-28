# Rust auth verifier and source presets

## Goal

Add the Rust client for the guarded Node auth sidecar and one authenticated route: `POST /rpc/capabilities/sourcePresets`. Prove the session/refusal mapping and exact preset response offline. No edge route, topology, or production change in this phase.

Design: `rust/research/auth-boundary.md`.

Status 2026-11-28: Tasks 1-3 are implemented in `rust/api` (verifier, exact presets
route, config and conditional mount). Task 4 passed: fmt, clippy with `-D warnings`,
locked tests, locked release build, the Node/Rust parity script, `pnpm checks`, and
`git diff --check`. The Rust route is offline-only; no edge, topology, Compose,
Caddy, deploy, Node auth, or production behavior changed. Full evidence is in
`.superpowers/sdd/rust-auth-presets/task-1-report.md`.

## Global constraints

- Better Auth remains the auth authority.
- Rust never parses cookies, decodes bearers, reads auth tables, or decides identity.
- The route is mounted only when `RAKAZO_AUTH_SIDECAR_TOKEN` is configured.
- No vendor-specific auth code.
- No edge route, Compose, Caddy, deploy, or production change.
- Rust 1.100.0, edition 2024, no unsafe, no reachable panics.
- Synthetic headers/cookies only.

## Task 1: Auth client

Add `rust/api/src/auth.rs`.

Config:

```text
RAKAZO_AUTH_SIDECAR_TOKEN=<32+ chars>
RAKAZO_API_INTERNAL_URL=http://api:3100
```

- Validate token length at startup; redact.
- Reqwest client: `.no_proxy()`, no redirects, 3s timeout, bounded response body.
- `POST {internal}/internal/auth/session`.
- Copy only:
  - `cookie`
  - `authorization`
  - `origin`
  - `x-rakazo-space-id`
  - `x-rakazo-client-build`
- Add `x-rakazo-sidecar-token` from config.
- Empty body.
- Do not forward `forwarded`, `x-forwarded-*`, `x-real-ip`, `host`, `sec-fetch-*`, or other client headers.
- Collect every `set-cookie` in order.

Response mapping:

| Sidecar | Rust |
| --- | --- |
| 200 actor | continue |
| 200 null | 401 |
| 403 | 403 |
| 426 | 426 |
| 404 | 503 + Retry-After |
| 401 | 503 + Retry-After |
| 5xx | 503 + Retry-After |
| 500 | 500 |
| malformed/oversized/timeout/refused | 503 + Retry-After |

Preserve sidecar `set-cookie` values, `x-rakazo-build`, and no-store.

Unit tests with a local stub server:

- exact header allowlist and no forwarding
- actor/null/403/426/404/401/500/503/timeout/malformed/oversized
- multiple Set-Cookie order
- no cookie/bearer parsing
- secret redaction

## Task 2: Presets route

Add `POST /rpc/capabilities/sourcePresets`.

- No input.
- Requires a valid actor.
- Returns the four `MCP_SOURCE_PRESETS` in exact Node order and field order.
- Body: `{"json":[...]}`
- Headers: `content-type: application/json`, `cache-control: no-store`, CORS for the configured web origin, `x-rakazo-build` when present, renewal cookies.
- Refusals match Node: 401, 403, 426, 413, 500, 503.
- Unknown path/method 404.

Create a Node/Rust parity fixture:

- Export the exact JSON from `MCP_SOURCE_PRESETS`.
- A Node test asserts the fixture equals the source constant.
- A Rust test asserts the route body equals the fixture.
- A small script can spawn the Rust binary with a stub sidecar and compare bytes.

## Task 3: Config and mounting

- Extend `rust/api` config with the sidecar token and internal URL.
- `--check` validates both when the route is enabled.
- Mount the auth client and presets route only when configured.
- `/health` and `/ready` remain unchanged.

## Task 4: Verification

```sh
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
cargo build --manifest-path rust/api/Cargo.toml --release --locked
node --import=tsx --test apps/api/scripts/auth-presets-parity.test.mjs
rtk pnpm checks
git diff --check
```

Update `rust/MAP.md`, `rust/HANDOFF.md`, and the plan. Commit only intended files. Do not push. Return status, commit SHA, test summary, and concerns.

## Round 2 (2026-11-28)

- A sidecar/session 503, malformed reply, oversized reply, timeout, or refused connection is outside oRPC in Node, so Hono's `handleHttpError` answers `text/plain; charset=UTF-8` `Service Unavailable` with `Retry-After: 5`. The Rust route now returns that through the shared `rpc::refusal` instead of the oRPC JSON 503.
- The sidecar's own 500 stays Node's JSON 500 envelope.
- `apps/api/scripts/auth-presets-parity.test.mjs` now captures success, 401, the session outage, and the internal failure through a real Hono app with `mountRpcRoute`, `handleHttpError`, request logging, CORS, and the no-store middleware. It compares the text outage status, content type, body, `Retry-After`, and no-store headers.
- The same script runs in the `rust-api-postgres` CI job after the release build; it needs the binary and Node but no database.
