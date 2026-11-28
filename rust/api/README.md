# rakazo-api-health

Standalone Rust service owning only `GET`/`HEAD` `/health` and `/ready` for the Rakazo Rust
migration. It is a proof crate: no production Compose, Caddy, deploy gate, health check, or edge
routing points at it.

## Endpoints

| Request | Response |
| --- | --- |
| `GET /health` | `200 {"ok":true}`, always constant |
| `HEAD /health` | `200`, JSON headers, no body |
| `GET /ready` | readiness matrix below |
| `HEAD /ready` | same status and headers, no body |
| anything else | `404` |

Readiness, with JSON field order `ok`, `degraded`, `database`:

| Degraded | Database | Status | Body |
| --- | --- | --- | --- |
| no | up | `200` | `{"ok":true,"degraded":false}` |
| yes | up | `503` | `{"ok":false,"degraded":true}` |
| no | down | `503` | `{"ok":false,"degraded":false,"database":"unreachable"}` |
| yes | down | `503` | `{"ok":false,"degraded":true,"database":"unreachable"}` |

`Content-Type` is exactly `application/json` and bodies are compact JSON.

## Configuration

| Variable | Required | Default |
| --- | --- | --- |
| `RAKAZO_API_LISTEN` | no | `127.0.0.1:3110` |
| `DATABASE_URL` | yes | |
| `RAKAZO_API_INTERNAL_URL` | yes | |
| `RAKAZO_API_DB_POOL_MAX` | no | `2` |

`RAKAZO_API_INTERNAL_URL` is the base URL of the Node API (for example `http://api:3100`). The
service asks `GET {base}/internal/health` for the `degraded` flag and sends no forwarding headers.
`--check` validates configuration and exits without binding or connecting. Missing or invalid
values stop startup. Errors never include the database URL or a password.

Constants: database probe budget `1500ms` (`SET LOCAL statement_timeout = 1500` plus a transaction
deadline), degraded budget `500ms`.

## Behavior

- The HTTP listener binds before PostgreSQL is contacted. `/health` answers `200` during a database
  outage or while Node is unreachable.
- The PostgreSQL pool is created with `connect_lazy_with`; the first `/ready` opens the connection.
- Concurrent `/ready` requests share one in-flight probe. The mutex is never held across an await.
- A failed, timed-out, non-200, or malformed Node health reply counts as degraded.
- SIGTERM stops accepting, finishes current requests, and exits.

## Commands

```sh
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
cargo build --manifest-path rust/api/Cargo.toml --release --locked
cargo run --manifest-path rust/api/Cargo.toml -- --check
```

Set `RAKAZO_API_TEST_DATABASE_URL` to a disposable PostgreSQL database to run the real-server probe
test. Without it that case reports skipped by returning after printing a notice.

Node parity, against a disposable local PostgreSQL 18:

```sh
HEALTH_PARITY=1 DATABASE_URL=postgres://... node --import=tsx --test apps/api/scripts/health-parity.test.mjs
```

The parity script skips unless `HEALTH_PARITY=1` is set, `DATABASE_URL` is provided, and the URL
points at localhost or loopback. It compares status, content type, and body bytes for healthy,
degraded, and database-unreachable readiness, plus `HEAD` and unknown paths, against the real Node
`healthRoutes`.

## Limits

- `degraded` is owned by Node, so this service's readiness depends on Node and cannot represent
  per-replica state.
- No edge route, Caddy handler, Compose service, updater entry, or deploy gate exists for this
  binary in Phase 0.
- Unknown paths return an empty `404`; Node's Hono app may describe its own `404`. The edge keeps
  every non-exact request on Node.
