# rakazo-api-health

Standalone Rust service owning `GET`/`HEAD` `/health` and `/ready`, the public
`GET`/`HEAD` `/api/v1/integration-claims` route, and the guarded
`POST /rpc/capabilities/sourcePresets`, `POST /rpc/availability/items`,
`POST /rpc/availability/set`, and `POST /rpc/availability/chooseForSpace` routes for the Rakazo
Rust migration. It is a proof crate: production Compose, Caddy, deploy gates, health checks, and
production edge routing do not point at it; only the disposable topology routes those exact POSTs
to it.

## Endpoints

| Request | Response |
| --- | --- |
| `GET /health` | `200 {"ok":true}`, always constant |
| `HEAD /health` | `200`, JSON headers, no body |
| `GET /ready` | readiness matrix below |
| `HEAD /ready` | same status and headers, no body |
| `GET /api/v1/integration-claims` | approved claims, see below |
| `POST /rpc/capabilities/sourcePresets` | authenticated MCP source presets |
| `POST /rpc/capabilities/sourcePresets/` | same, matching oRPC's trailing-slash form |
| `POST /rpc/availability/items` | the actor's own items and availability |
| `POST /rpc/availability/set` | place one item in the chosen spaces |
| `POST /rpc/availability/chooseForSpace` | place a batch in a new space |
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
| `RAKAZO_AUTH_SIDECAR_TOKEN` | no | disabled |
| `WEB_ORIGIN` | no | `http://127.0.0.1:5173` |
| `MAX_UPLOAD_SIZE_MB` | no | `10` |

`RAKAZO_API_INTERNAL_URL` is the base URL of the Node API (for example `http://api:3100`). The
service asks `GET {base}/internal/health` for the `degraded` flag and sends no forwarding headers.
`--check` validates configuration and exits without binding or connecting. Missing or invalid
values stop startup. Errors never include the database URL, sidecar token, or a password.

`RAKAZO_AUTH_SIDECAR_TOKEN` enables the authenticated routes; without it they are not mounted and
answer `404`. The token must be at least 32 characters. The disposable topology sets it for
both the Node API (which mounts the sidecar) and this service; production Compose does not. The
routes forward only `cookie`, `authorization`, `origin`, `x-rakazo-space-id`, and
`x-rakazo-client-build` to `POST {base}/internal/auth/session` with the dedicated sidecar token, and
never parse a cookie or bearer. `WEB_ORIGIN` is the CORS origin and `MAX_UPLOAD_SIZE_MB` is the same
Node upload setting used to derive the signed-in RPC body limit.

The availability routes share one implementation of Node's `place` in
`rust/api/src/availability_place.rs`: requested spaces are deduplicated, the home space follows
Node's rule, availability rows are replaced, a secret moves to the account scope once the item
reaches more than one space, a plugin's child skills and servers follow its install, and skill names
conflict case-insensitively while MCP slugs conflict exactly, only where availability overlaps.
Both write routes run tenant-local membership and visibility reads, then switch transaction-locally
to the row-level-security system context for the owner's name checks and writes. The batch route
keeps every item in that one transaction, so a later conflict rolls all of them back.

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

Source presets parity, with no PostgreSQL:

```sh
node --import=tsx --test apps/api/scripts/auth-presets-parity.test.mjs
```

It starts a stub auth sidecar and the release binary, then compares the success body with Node's
real `capabilities.sourcePresets` envelope through the real Hono RPC route and pins the 401, 403, 413, 426, and 500 bodies plus Hono's plain-text 503 for a session outage.

## Limits

- `degraded` is owned by Node, so this service's readiness depends on Node and cannot represent
  per-replica state.
- No production Caddy handler, Compose service, updater entry, or deploy gate exists for this
  binary. The disposable topology routes only exact raw `GET`/`HEAD` `/health`, `/ready`,
  `/api/v1/integration-claims`, and exact `POST /rpc/capabilities/sourcePresets`,
  `/rpc/availability/items`, `/rpc/availability/set`, and `/rpc/availability/chooseForSpace`; every
  other method, path, query, trailing slash, or encoded target stays on Node.
- The Rust presets reply exposes only `x-rakazo-build`, while Node's global CORS middleware also
  exposes `x-voice-id`. The body, origin, credentials, and build header match.
- Unknown Rust paths return an empty `404`; Node's Hono app may describe its own `404`. The edge
  keeps every non-exact request on Node.
