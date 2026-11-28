# Rust API health slice: topology phase

## Goal

Route exact `GET/HEAD /health` and `GET/HEAD /ready` through the Rust edge to the Rust `api-health` service in the disposable Compose topology. Keep all other routes on Node. Do not change production Compose, Caddy, deploy gates, or health checks.

Design: `rust/research/api-health-slice.md`.

## Global constraints

- Topology-only. No production traffic, health-check, deploy, updater, or Caddy change.
- Exact raw `GET`/`HEAD` paths only. Everything else, including `POST`, `OPTIONS`, `/%68ealth`, `/HEALTH`, `/health/`, `/health?x=1`, and `/internal/*`, stays on Node or is denied as today.
- Edge default upstream remains Node.
- The Rust service owns only `/health` and `/ready`.
- No change to Node `/internal/health`.
- Synthetic credentials only.
- Rust 1.100.0; edge remains edition 2024 and Rust 1.97 floor.

## Task 1: Edge upstreams and exact route modes

Extend `rust/edge` config:

```toml
[upstreams]
node = "http://api:3100"
health = "http://api-health:3110"

[routes]
"GET /health" = { mode = "on", upstream = "health" }
"GET /ready" = { mode = "on", upstream = "health" }
```

- `off` remains the default and proxies to `node`.
- Accept `on` only for exact `GET`/`HEAD` `/health` and `/ready` in this phase.
- Reject wildcards, `/internal*`, all other paths, unknown upstreams, duplicate routes, and unsupported modes.
- `HEAD` may use the GET route.
- Preserve the existing raw path/query, streaming, headers, XFF, cookies, and upgrade behavior for all non-matching requests.
- Add config/proxy tests for exact matching and fallback.

## Task 2: Images and topology

- Add an `api-health-build` stage on `rust:1.100-bookworm`, copying `rust/api` and running `cargo build --release --locked`.
- Add an `api-health` runtime stage on `debian:bookworm-slim`, copying `rakazo-api-health`, user `65532:65532`, `EXPOSE 3110`.
- Add topology services:
  - `api-health-image` one-shot build marker.
  - `api-health` with `RAKAZO_API_LISTEN=0.0.0.0:3110`, `DATABASE_URL` to Postgres, `RAKAZO_API_INTERNAL_URL=http://api:3100`, depends on Postgres/API health.
- Make the topology `edge` service mount a read-only routes file and point its health upstream at `api-health`.
- Add `infra/compose/edge-topology.toml`.
- Do not modify production Compose or Caddy.

## Task 3: Topology proof

- `packages/testkit/src/cli/edge-topology.ts` starts `api-health` and the edge.
- Wait for Rust `/health` and `/ready` through the edge.
- Extend `scripts/edge/topology-proof.mjs` with:
  - `/health` exact body/status through the edge
  - `/ready` exact body/status through the edge, healthy and (if feasible) DB-unreachable
  - direct Node `/health` still 200
  - fallback routes still hit Node
  - `/internal/*` remains 404 at the edge
- Keep the existing signup/RPC/SSE/ZIP/device proof.
- If full Compose images cannot be built locally, still add the wiring and run static/tests; report the blocked live run honestly.

## Task 4: Verification and docs

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo build --manifest-path rust/edge/Cargo.toml --release --locked
cargo test --manifest-path rust/api/Cargo.toml --locked
rtk pnpm --filter @rakazo/testkit check
rtk pnpm checks
git diff --check
```

Update `rust/MAP.md`, `rust/HANDOFF.md`, the plan, and the topology proof report. Commit only intended files. Do not push. Return status, commit SHA, test summary, and concerns.

## Status

Implemented 2026-11-28.

- Task 1: `rust/edge` has named upstreams, exact raw `GET`/`HEAD` `/health` and `/ready` `on` routes, `HEAD` to `GET` fallback, and startup rejection for every other `on` target or malformed route.
- Task 2: the Dockerfile has `api-health-build` and `api-health`; the topology Compose stack has `api-health-image`, `api-health`, and a read-only `infra/compose/edge-topology.toml` on `edge`. Production Compose and Caddy are untouched.
- Task 3: testkit starts `api-health`, waits for Rust `/health` and `/ready` through the edge, and the proof checks both targets, `HEAD`, direct Node health, Node fallback, and `/internal/*` denial.
- Task 4: every non-Docker verification command passed, `pnpm test:edge-topology` passed with the full production-shaped images, and the database-unreachable readiness case passed in a separate slice run. Results are in `.superpowers/sdd/api-health-topology/task-1-report.md` and `rust/edge/report/topology-proof.json`.
