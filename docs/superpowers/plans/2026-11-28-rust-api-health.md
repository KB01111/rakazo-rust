# Rust API health slice: Phase 0

## Goal

Build `rust/api`, a standalone Rust HTTP service owning exactly `GET/HEAD /health` and `GET/HEAD /ready`, with exact Node JSON/status/timeout behavior. Prove it offline and against local PostgreSQL. Do not change production Compose, Caddy, deploy gates, or edge routing.

Design: `rust/research/api-health-slice.md`.

## Global constraints

- No production deployment or traffic change.
- No edge `RouteMode::On` change in this phase.
- Rust 1.100.0, edition 2024, `rust-version = "1.97"`.
- No unsafe, no reachable panics, no secrets in logs.
- `/health` must never touch the database.
- `/ready` must lazily connect and return 503, never crash, during DB outage.
- `degraded` comes from Node `/internal/health`; failure means degraded.
- Synthetic credentials only in tests.

## Crate

Create `rust/api/` with `[workspace]`.

```text
Cargo.toml
Cargo.lock
src/main.rs
src/config.rs
src/health.rs
src/db.rs
src/degraded.rs
src/lib.rs
tests/http.rs
tests/postgres.rs
README.md
```

Dependencies: axum, tokio, sqlx (`postgres`, `runtime-tokio`, rustls), serde, serde_json, url, tracing, thiserror or a small error enum.

## Task 1: Config and app skeleton

Config:

```text
RAKAZO_API_LISTEN=127.0.0.1:3110
DATABASE_URL=postgres://...
RAKAZO_API_INTERNAL_URL=http://api:3100
RAKAZO_API_DB_POOL_MAX=2
```

- `--check` validates and exits.
- Invalid listen URL, database URL, internal URL, or pool size fails startup.
- Missing `DATABASE_URL` fails startup for the binary; tests may construct config directly.
- Never log the URL or password.

Tests:

- valid config
- invalid listen
- invalid database URL
- invalid internal URL
- pool 0 and non-numeric
- no secret in error text
- `--check` success/failure

## Task 2: Health and readiness

Typed JSON field order: `ok`, `degraded`, `database`.

- `/health`: 200 `{"ok":true}` for GET; HEAD 200 with no body.
- `/ready`: 200/503 matrix from the design.
- Unknown route: 404.
- JSON content type exactly `application/json`; no pretty printing.
- Startup binds before DB connection.

DB probe:

1. Begin transaction.
2. `SET LOCAL statement_timeout = 1500`.
3. `SELECT 1`.
4. Commit.
5. Wrap in 1500ms timeout.
6. Any failure means `database_up = false`.

Coalesce one probe at a time; do not hold a lock across await.

Degraded probe:

- `GET {internal}/internal/health`, no forwarding headers.
- 500ms budget.
- Read only `degraded`.
- Failure, timeout, non-200, or malformed -> `degraded:true`.

Tests first:

- every readiness matrix row
- field order and exact JSON
- HEAD parity
- 404 routes
- `/health` works with unreachable DB
- `/ready` lazy connect
- DB failure/timeout
- degraded failure/timeout
- concurrent probes share one in-flight check
- SIGTERM exits promptly

## Task 3: Local PostgreSQL proof

Add `apps/api/scripts/health-parity.test.mjs`:

- starts Node `healthRoutes` with a stub details/database function on a random port
- starts the Rust binary with `DATABASE_URL` and `RAKAZO_API_INTERNAL_URL`
- compares `/health`, `/ready` healthy, degraded, and DB-unreachable responses
- checks HEAD, unknown paths, content type, and body bytes
- uses only synthetic data
- skips with a clear message unless `HEALTH_PARITY=1` and `DATABASE_URL` are set

Record the exact local Postgres commands and results in the report; do not commit credentials.

## Task 4: CI

Add `rust-api` to both `.github/workflows/test-suites.yml` and `.depot/workflows/test-suites.yml`:

- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test --locked`
- `cargo build --release --locked`
- no PostgreSQL service required for this phase

Add `--check` smoke output.

## Task 5: Docs and checkpoint

Run:

```sh
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
cargo build --manifest-path rust/api/Cargo.toml --release --locked
HEALTH_PARITY=1 DATABASE_URL=<local test URL> node --import=tsx --test apps/api/scripts/health-parity.test.mjs
rtk pnpm checks
git diff --check
```

Update `rust/MAP.md` and `rust/HANDOFF.md` with Phase 0 evidence and the remaining Phase 1/2 gates. Commit only intended files, no push. Return status, commit SHA, test summary, and concerns.
