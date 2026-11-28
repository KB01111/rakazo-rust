# Rust `availability.items` with RLS system context

## Goal

Port the authenticated `availability.items` RPC to Rust with Node's exact DTO, ordering, and refusal envelopes, using a real PostgreSQL transaction under the app's row-level-security system context. This is the first DB-backed Rust route and the caller-level proof for the RLS contract. Topology-only; no production traffic change.

## Global constraints

- Better Auth remains the sole identity authority through the existing Node sidecar.
- Rust never parses cookies, bearers, auth tables, or decides identity.
- Rust never sets session-level `app.*` settings on a pooled connection. Every setting is `set_config(..., true)` inside the route's transaction and disappears at commit or rollback.
- Reuse the existing SQLx pool and the guarded sidecar client; do not add Prisma or a second database stack.
- No production Compose, Caddy, deploy, health-check, updater, or traffic change.
- No vendor-specific auth code. Synthetic data only.
- Rust 1.100.0, edition 2024, no unsafe, no reachable panics.

## Contract

- Exact raw route: `POST /rpc/availability/items`. No trailing-slash form: the edge and the Rust router answer only the exact path, and the trailing slash, query, encoded path, and other methods stay on Node.
- No input. An empty body and the oRPC no-input form both work, matching Node.
- Requires an actor from `POST /internal/auth/session`.
- Success body: `{"json":[...]}` where each item is exactly:
  `{"kind":"install"|"mcpServer"|"skill","id":string,"name":string,"availability":{"allSpaces":boolean,"spaceIds":[string,...]}}`.
- Array order: all installs, then MCP servers, then skills; each group ordered by `name` ascending under the database collation.
- `availability.spaceIds` starts with the item's home `spaceId`, then the `availableIn` rows' `spaceId` values in Node's observed order, excluding duplicates of the home space. Node returns the rows' own order (Prisma emits no `ORDER BY` for the relation and the plan is a small-table scan); the parity fixture pins that order by inserting availability rows out of space order, and Rust emits one `IN` query per table with the same shape.
- Headers: `content-type: application/json`, `cache-control: no-store`, the configured CORS origin with credentials, `x-rakazo-build` when present, and renewal `set-cookie` values.
- Refusals: 401, 403, 426, 413, 500, 503 exactly as the presets route. An unreachable sidecar is 503, never 401.
- Database outage: captured from Node's real Hono route. `handleRpcError` turns a recognised outage into `ORPCError("SERVICE_UNAVAILABLE")` and marks it, then `mountRpcRoute` answers `503` with `{"json":{"defined":false,"code":"SERVICE_UNAVAILABLE","status":503,"message":"Service Unavailable"}}`, `cache-control: no-store`, and `Retry-After: 5`. The sidecar/session outage is outside oRPC, so Hono answers `text/plain; charset=UTF-8` `Service Unavailable` with `Retry-After: 5`. The parity script captures both through `mountRpcRoute` and the real error handlers; never expose SQL, connection text, or driver detail.
- Unknown paths and methods are 404. Exact raw path only; trailing slash, query, encoded path, and other methods stay on Node.

## RLS context

In one transaction on the existing pool:

```sql
SELECT set_config('app.space_id', '', true),
       set_config('app.user_id', '', true),
       set_config('app.rls_bypass', 'on', true),
       set_config('app.rls_bypass_key', $1, true),
       set_config('app.vault_access_version', '1', true)
```

- Derive the key as `hex(HMAC-SHA256(runtime_password, "rakazo rls bypass"))`, reading the runtime password from `DATABASE_URL` with query-parameter precedence and percent decoding like `rlsBypassKey` in `packages/db/src/database/row-security.ts`.
- Add `hmac` and `sha2`; do not hand-roll the MAC.
- This works whether or not the deferred `20261114120100_rls_bypass_key_required` migration has applied: with the digest table empty the key is unused; with it populated the derived key matches.
- Every query still filters by the actor's `userId`. The bypass widens visibility, not the intended result.
- No `SET` or `set_config(..., false)` outside the transaction. Add a test that a second request on a reused pool connection does not inherit the bypass.

## Queries

Match `ownItems` in `apps/api/src/spaces/name-claims.ts`:

- `agent_skills`: `userId = actor.userId`, `source = 'user'`, order `name` asc, with its `agent_skill_spaces` rows.
- `mcp_servers`: `userId = actor.userId`, `installId IS NULL`, order `name` asc, with its `mcp_server_spaces` rows.
- `capability_installs`: `userId = actor.userId`, `kind IN ('plugin','mcp','api','graphql')`, order `name` asc, with its `capability_install_spaces` rows.

Field/table names are camel-case quoted (`"spaceId"`, `"allSpaces"`, `"userId"`, `"skillId"`, `"serverId"`, `"installId"`). Prefer three queries with a correlated/`LEFT JOIN` availability read, or one query per table plus one availability query per table; do not N+1 per row.

`availability` comes from the shared rule:

```
allSpaces: row.allSpaces,
spaceIds: [row.spaceId, ...availableIn.spaceId.filter(id => id !== row.spaceId)]
```

## Tests

### Unit / route (stub sidecar, no PostgreSQL required)

- Header allowlist and no forwarding, actor/null/403/426/404/401/500/503 mapping as for presets.
- Exact success bytes and field order for a fixed three-item fixture (install, MCP server, skill) including `allSpaces` true/false and an availability row in a further space.
- Empty result is `{"json":[]}`.
- CORS normalized origin, build header, renewal cookies, no-store.
- Exact path/method matching; fallbacks are handled by the edge, and unknown paths are 404.
- Database outage maps to Node's captured 503 envelope with `Retry-After: 5`; the sidecar outage is Node's plain-text 503 with `Retry-After: 5`; other errors 500; no SQL or connection detail.
- No session-level settings leak across a reused connection; the real-PostgreSQL test proves the settings reset after commit and runs on the same backend.

### Node parity with a disposable PostgreSQL 18

Add `apps/api/scripts/availability-parity.test.mjs`, in the same package as the existing claims parity script:

- Run the repository migrations.
- Seed one user with skills, MCP servers, and installs across two spaces, including `allSpaces` and `availableIn` rows, duplicate home entries, empty names, and rows for another user.
- Call `listOwnItems(prisma, actor)` directly and compare its JSON byte-for-byte with the Rust route/binary for the same actor and database.
- Capture Node's database-outage envelope for the same procedure through the real oRPC handler and error interceptor, and compare it with the Rust 503.
- Assert the other user's rows never appear, and that a tenant-context query without the bypass sees only the home-space rows (proves the context actually matters).
- Skip with a clear reason when no local `DATABASE_URL` is set; never touch a non-local database.

### Topology proof

- Add exact edge route `POST /rpc/availability/items` to `edge-topology.toml`; every other path/method stays Node.
- Pass the sidecar token to `api-health` as today.
- In the topology proof, after signup:
  1. Create a second space through `spaces.create`, then seed two owned items for the signup user (one user skill available everywhere and one plugin install available in the signup space and the second space) with a direct system-context SQL seed in the disposable database, using the derived bypass key. This is simpler than a network-bound plugin install or an admin-only stdio MCP create and still proves the real query; a wrong key fails as a row-level-security violation.
  2. Call `availability.items` direct to Node and through the edge; assert byte-equal bodies, 200, content type, no-store, CORS, build header, renewal behavior.
  3. Assert the created items appear with the expected `kind`, `name`, and availability.
  4. Sign up a second user and assert that user's `availability.items` does not contain the first user's items.
  5. No session through the edge -> 401; untrusted Origin -> 403.
  6. GET, OPTIONS, PUT, trailing slash, query, encoded path, and mixed-case RPC stay on Node; require Node's `x-voice-id` expose header on fallbacks.
  7. Write the proof's JSON to `rust/edge/report/topology-proof.json` with `--report`. The artifact records statuses, booleans, labels, and timing only: no emails, user IDs, space IDs, item IDs, cookie values or names, tokens, or response bodies.
- Preserve every existing health, claims, presets, signup, RPC, SSE, export, device, and `/internal` denial step.

## Implementation notes (2026-11-28)

- Added `hmac`, `sha2`, and `hex` to `rust/api`; all three were already in its lockfile as transitive packages.
- `rust/api/src/rls.rs` derives the key with Node's exact `credentials` behavior: `encodeURI` normalization only when the string contains a space or a malformed escape, `%25` unwrapped only before two decimal digits, a `password` query parameter winning over userinfo, and `decodeURIComponent` semantics (malformed escapes and invalid UTF-8 yield no key). Node-generated vectors are pinned in its tests, including a space or malformed escape before `%2F`, `%2A`, `%c3%a9`, and `%25ab`; only decimal digits after `%25` are unwrapped, so hex letters stay double-encoded as Node leaves them.
- The shared oRPC behavior (exact refusal envelopes, CORS, no-store, build, renewal, body ceiling) moved to `rust/api/src/rpc.rs`; the presets route keeps its behavior and its tests still pass.
- `SessionOutcome::Actor` now carries the actor's `userId` in addition to the session id; the sidecar parser already required a non-empty `userId`.
- The database-outage classifier moved to `rust/api/src/db.rs` so claims and availability share one list of recognised SQLSTATEs.
- After a transaction-local `set_config`, PostgreSQL resets a custom GUC that only existed in that transaction to an empty string, not NULL. The real-PostgreSQL test therefore asserts every `app.*` value is empty after commit on the same backend, which still proves no `'on'` bypass and no key survives.
- The Rust item read issues the same three parent queries and three `IN (...)` availability queries Prisma emits, with no `ORDER BY` on the availability rows. Byte parity against Node passed on PostgreSQL 18, including multiple availability rows inserted out of space order, a duplicate home entry, empty names, mixed case, and another user's rows.
- The topology report is public-safe: the RPC step records only `emailMatches`, `userIdPresent`, and `spaceIdPresent`, and the availability step records only `itemKinds`, `installAvailableInTwoSpaces`, `skillAllSpaces`, and `renewalCookiesMatch`. Raw health and claims bodies and cookie names were replaced by booleans.

## Round 2 (2026-11-28)

- Spec fix: `%25` is unwrapped only before two ASCII decimal digits, matching Node's `/%25(\d\d)/g`. Node vectors cover a space or malformed escape before `%2F`, `%2A`, `%c3%a9`, and `%25ab`; `%25ab` stays double-encoded.
- Evidence fix: identifiers and raw bodies were removed from the topology report, and `--report <path>` writes the proof JSON to a reproducible artifact.
- Verification: the API image was rebuilt with the key fix; the full gate and the `--skip-build --report` gate both passed with `"ok": true`.

## Round 2 (2026-11-28)

- The outage capture now runs through the real Hono app: `mountRpcRoute`, `handleHttpError`, request logging, CORS, and the no-store middleware. The bare `RPCHandler` missed the route's `Retry-After: 5` on a handler outage.
- A sidecar/session outage is Node's Hono `text/plain; charset=UTF-8` 503 `Service Unavailable` with `Retry-After: 5`, not the oRPC JSON envelope. The shared Rust `rpc::refusal` now matches it for every authenticated route.
- A recognised handler outage now answers Node's oRPC JSON 503 with `Retry-After: 5`.

## Verification

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
node --import=tsx --test apps/api/scripts/availability-parity.test.mjs
pnpm test:edge-topology
pnpm test:edge-topology --skip-build --report rust/edge/report/topology-proof.json
rtk pnpm --filter @rakazo/testkit check
rtk pnpm checks
git diff --check
```

Rebuild only what changed. If the live gate cannot run, report it blocked; do not fake it. Update `rust/MAP.md`, `rust/HANDOFF.md`, the auth boundary research if it changes, and this plan. Commit only intended files. Do not push.
