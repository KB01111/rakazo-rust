# Rust API health slice

## Verdict

| Scope | Verdict |
| --- | --- |
| `rust/api` crate, offline tests, local Postgres proof | GO |
| Topology-only edge proof routing `/health` and `/ready` to Rust | GO |
| Production cutover of both endpoints | NO-GO |
| Production `/health` only, with safeguards | CONDITIONAL GO |
| Production `/ready` as scoped | NO-GO |
| Global production edge for this slice | NO-GO |

The blockers are ownership of `degraded`, per-replica readiness, public liveness semantics, and deployment wiring. This is an operational beachhead, not a performance win.

## Node contract

`GET /health`:

- `200 {"ok":true}`.
- Constant; no database or secret-store access.

`GET /ready`:

- `200 {"ok":true,"degraded":false}` healthy.
- `503 {"ok":false,"degraded":true}` secret store degraded.
- `503 {"ok":false,"degraded":false,"database":"unreachable"}` database probe failed.
- `503 {"ok":false,"degraded":true,"database":"unreachable"}` both.

`DATABASE_CHECK_TIMEOUT_MS = 1500`. One in-flight probe is shared. The probe runs `SET LOCAL statement_timeout = 1500` and `SELECT 1` in one Prisma transaction.

`degraded` is `secrets.describe().capabilities.degraded`, dynamic and per-process.

`/internal/health` stays Node, private-peer only.

Hono emits exactly `Content-Type: application/json`; `HEAD` dispatches GET without a body. CORS `OPTIONS` is middleware.

## Rust service

`rust/api`, package/binary `rakazo-api-health`, isolated `[workspace]`, edition 2024, `rust-version = "1.97"`, built with 1.100.0.

Endpoints:

| Request | Response |
| --- | --- |
| `GET /health` | `200`, JSON, exactly `{"ok":true}` |
| `HEAD /health` | `200`, no body, JSON headers |
| `GET /ready` | matrix above |
| `HEAD /ready` | same status/headers, no body |
| anything else | `404` |

Any method/path other than these must not accidentally inherit Hono behavior; the edge keeps non-GET/HEAD requests on Node.

Typed JSON:

```rust
#[derive(Serialize)]
struct Ready<'a> {
    ok: bool,
    degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    database: Option<&'a str>,
}
```

Field order: `ok`, `degraded`, `database`.

### Database probe

SQLx pool, runtime queries, no compile-time DB:

```rust
PgPoolOptions::new()
    .max_connections(2)
    .acquire_timeout(Duration::from_millis(1500))
    .connect_lazy_with(PgConnectOptions::from_str(&config.database_url)?);
```

Probe:

1. Begin transaction.
2. `SET LOCAL statement_timeout = 1500`.
3. `SELECT 1`.
4. Commit.
5. Wrap the job in `tokio::time::timeout(1500ms, ...)`.
6. Any failure or timeout means `database_up = false`.

`connect_lazy` is required: DB outage must not stop `/health`, and `/ready` must return 503 rather than crash.

Coalesce one probe at a time with a mutex + `Notify`; never hold the mutex across an await.

### `degraded`

Fetch `GET {RAKAZO_API_INTERNAL_URL}/internal/health` with no forwarding headers. Read only `degraded`. 500ms budget. On failure/timeout/non-200/malformed, return `degraded:true` and 503. Do not branch on a provider id.

This means Rust `/ready` depends on Node and cannot represent per-replica state.

### Config

```text
RAKAZO_API_LISTEN=127.0.0.1:3110
DATABASE_URL=postgres://...
RAKAZO_API_INTERNAL_URL=http://api:3100
RAKAZO_API_DB_POOL_MAX=2
```

Fixed constants:

```text
DATABASE_CHECK_TIMEOUT_MS=1500
DEGRADED_CHECK_TIMEOUT_MS=500
```

Validate at startup, `--check` supported. Never log secrets.

### Startup

- Bind immediately.
- `/health` is 200 before any DB connection.
- `/ready` is 503 until Postgres and Node are reachable.
- SIGTERM stops accepting and exits promptly.

## Edge split

Do not put the edge in front of all production API traffic. Caddy sends only `/health` to the edge; the edge routes exact raw `GET/HEAD /health` and `/ready` to `api-health`, everything else to Node.

Routes TOML:

```toml
[upstreams]
health = "http://api-health:3110"

[routes]
"GET /health" = { mode = "on", upstream = "health" }
"GET /ready"  = { mode = "on", upstream = "health" }
```

Changes:

- `rust/edge/src/config.rs`: `[upstreams]`; accept `on` only for exact `GET`/`HEAD`, no wildcard; reject `/internal`, wildcard `on`, and paths outside `/health` and `/ready` in this slice.
- `rust/edge/src/proxy.rs`: route by raw method/path; `HEAD` falls back to `GET`; default Node upstream; use selected upstream.
- `rust/edge/src/shutdown.rs`: pass the route table.
- Tests: exact GET/HEAD health; POST/OPTIONS `/%68ealth`, `/HEALTH`, `/health/`, `/health?x=1`, `/api/*` stay Node; `/internal/*` 404.

Caddy: add a health handler before API. Do not add `/ready` publicly unless wanted.

Startup ordering: Postgres -> migrate -> api-health -> api -> edge -> Caddy -> worker.

## Health-check safety

Keep:

- API container healthcheck on Node `127.0.0.1:3100/health`.
- Worker dependency on Node API health.
- Kubernetes/Railway/preview readiness on Node.

Change only if production `/health` moves:

- Deploy gate must check both Rust `/health` and Node `POST /rpc/health`.
- Add `api-health` and health edge to `RECREATED_SERVICES`, deploy ordering, updater, both Caddy files, tests.
- External monitors must move to a Node-owned path or accept Rust-only liveness.
- Do not let public `/health` mask a dead Node.

## Rollback

No data/schema changes.

- Caddy: point `@health` back to Node; recreate Caddy.
- Compose: remove `api-health`/edge.
- Updater: revert `RECREATED_SERVICES`; do not leave service names in `.env`.
- Deploy gate: revert the extra Node check.

## Blockers

P0:

- `degraded` has no Rust source; delegating to Node makes Rust readiness dependent and non-per-replica.
- One Rust readiness endpoint cannot represent per-API-replica readiness.
- Public `/health` can mask a dead Node if probes/monitors are not changed.
- Edge cannot split today: `RouteMode::On` rejected, one upstream.
- Caddy path matcher is not Hono-exact.

P1:

- New service lifecycle, updater, both Caddy files, both Compose files.
- SQLx TLS parity for external Postgres.
- Two trivial endpoints add a process and failure mode without product value.

## Phases

0. Build `rust/api`, tests, parity script, local Postgres proof, CI. No deployment.
1. Topology only: app image, `api-health`, health edge, route mode, proof.
2. Production `/health` only, if approved.
3. `/ready` only after a per-replica/global-degraded decision.

## Sources

- `apps/api/src/http/health.ts`
- `apps/api/src/app.ts`
- `apps/api/src/index.ts`
- `apps/api/src/env.ts`
- `rust/edge/src/{config,proxy,shutdown}.rs`
- `infra/compose/{Caddyfile.prod,docker-compose.prod.yml,deploy-main.sh}`
- `packages/core/src/deployment/compose-update.ts`
- `packages/testkit/src/infra/deploy-script.test.ts`
