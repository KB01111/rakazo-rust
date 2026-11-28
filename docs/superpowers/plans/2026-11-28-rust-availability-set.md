# Rust `availability.set` write path

## Goal

Port the authenticated `availability.set` RPC to Rust on the same item tables as `availability.items`. Prove tenant-context reads, system-context writes, advisory locks, case-insensitive name conflicts, secret placement, and plugin cascades against Node with byte- and row-level parity. Topology-only; no production traffic change.

## Global constraints

- Better Auth remains the sole identity authority through the existing sidecar.
- Rust never parses cookies, bearers, auth tables, or decides identity.
- One transaction per request. Tenant settings (`app.space_id`, `app.user_id`, bypass off) are transaction-local for the visibility read; system settings (empty space/user, bypass on with the derived key, vault version 1) are transaction-local for the owner writes. No session-level settings.
- Reuse the derived RLS key, the shared `rpc` decorator, the SQLx pool, and the existing `availability` item helpers. No Prisma, no second DB stack.
- No production Compose, Caddy, deploy, health-check, updater, or traffic change.
- Synthetic data only. No vendor-specific auth code.
- Rust 1.100.0, edition 2024, no unsafe, no reachable panics.

## Contract

- Exact raw route: `POST /rpc/availability/set`.
- Input: `{kind:"skill"|"mcpServer"|"install", id:string, allSpaces:boolean, spaceIds:string[]}` with at least one space id.
- Output: `{"json":{"allSpaces":boolean,"spaceIds":[string,...]}}`.
- Empty `spaceIds` is rejected by the contract's `SpaceAvailabilitySchema` (`.min(1)`) before the handler runs, so the route answers Node's `400 Input validation failed` envelope with the captured `too_small` issue. `setAvailability`'s own `Choose a space` guard is unreachable through this RPC and is not duplicated in Rust.
- Invalid input uses Node's oRPC validation envelope; capture it from Node for a missing field, a bad kind, an empty array, and a non-string id, and match status and bytes.
- A space id the actor is not a live member of, or an item that is not visible in the actor's current space, is Node's `NOT_FOUND` envelope.
- A case-insensitive skill name collision or an exact MCP server slug collision where the new availability overlaps an existing item is Node's `CONFLICT` with the exact message. Installs check every plugin skill and server.
- Other refusals (401/403/426/413/500/503) match the items route. Database outages match Node's envelope for this route.
- Exact raw path/method only; other paths and methods stay on Node. Mount only when the sidecar token is configured.

## Transaction

1. Begin one transaction. Set tenant settings locally: `app.space_id=actor.spaceId`, `app.user_id=actor.userId`, bypass off, empty key, vault version 1.
2. For an `install`, take `pg_advisory_xact_lock(hashtextextended('plugin:<userId>', 0))`. This serializes plugin writes for the owner.
3. `assertOwnSpaces`: every distinct requested space id must be a live membership (`space_members.userId`, `spaceId IN (...)`, `spaces.deletingAt IS NULL`). A shortfall is NOT_FOUND.
4. Read the item visible in the actor's current space:
   - skill: `agent_skills` where id, `userId`, and (`spaceId=actor.spaceId` OR `allSpaces` OR an `agent_skill_spaces` row for `actor.spaceId`).
   - MCP server: same shape on `mcp_servers` and `mcp_server_spaces`.
   - install: same shape on `capability_installs` and `capability_install_spaces`.
   The RLS tenant policies already enforce this; keep the explicit owner/space filter so the intended result does not depend on policy shape. No row is NOT_FOUND.
5. Switch the transaction to system settings: empty space/user, bypass on, derived key, vault version 1.
6. Compute the placement exactly as Node's `place`:
   - `requested = distinct(spaceIds)`.
   - `home = item.spaceId` when `allSpaces` or the requested set contains the item's home; else `actor.spaceId` when requested contains it; else the first requested.
   - result `spaceIds = [home, ...requested without home]`.
7. Name checks before any write, under system context:
   - skill: advisory lock `names:skill:<userId>`; every other owner skill whose `ILIKE` match against the raw target name has overlapping availability is CONFLICT with the skill message. A skill with the same name but no overlapping space is allowed.
   - MCP server: advisory lock `names:mcpServer:<userId>`; exact `slug` equality, same overlap rule, server message.
   - install: check every `agent_skills` and `mcp_servers` row with `installId` and `userId` before changing the install or its parts.
8. Writes, under system context:
   - skill: update `spaceId=home`, `allSpaces`; delete all `agent_skill_spaces` rows for the skill; insert one row per result space other than home with `userId`.
   - MCP server: the same on `mcp_servers`/`mcp_server_spaces`; then move its secret: `spaceId=NULL` when allSpaces or more than one space, otherwise `home`, updating only the owner's secret id.
   - install: the same on `capability_installs`/`capability_install_spaces`; move the install secret; then for every plugin skill and MCP server, run the same name check, update its availability to the install's placement, and move its secret.
9. Commit and return the computed availability.

Use `ILIKE` with the raw target name, matching Prisma's `mode: "insensitive"`; do not escape `_`, `%`, or `\` or rely on client-side case folding.

## Tests

### Route/unit (stub sidecar)

- Input parsing and every error envelope above, including exact bytes and status for empty spaces, bad kind, missing id, non-string id, non-member space, invisible item, name conflict, and DB outage.
- A fixed three-kind fixture proving the output availability, field order, headers, CORS, build, renewal, no-store, and 404 matching.
- Advisory-lock SQL is issued for install and name checks (statement-shape test or a real-PostgreSQL concurrency test).
- No session-level settings leak on a reused connection.

### Node parity with disposable PostgreSQL 18

Add `apps/api/scripts/availability-set-parity.test.mjs`:

- Run the repository migrations.
- Seed two users, multiple spaces, all three kinds, `allSpaces` rows, availability rows, secrets, and a plugin with child skills and servers.
- For each case, run Node's real `setAvailability` against a fresh clone/schema and the Rust route/binary against another, then compare the returned JSON and the resulting rows in `agent_skills`, `mcp_servers`, `capability_installs`, the three availability tables, and `secrets`.
- Cases: move home space; the actor-space home branch with duplicate and reordered ids; add a second space; switch to allSpaces; remove the home space and move to another; same availability no-op; name collision in an overlapping space; the same name in a non-overlapping space; skill case-insensitive collision; `_`, `%`, and `\` name patterns; MCP slug collision and an exact slug in a non-overlapping space; plugin cascade with child skill and child server name collisions; secret moved to account scope and back; non-member space; invisible item; second user cannot mutate the first user's item; and the missing, empty, mixed-case, and `application/json-patch+json` content types.
- Capture handler and session outages through the real Hono app (`mountRpcRoute` and `handleHttpError`) and compare status, content type, body, and `Retry-After`.
- Skip clearly without a local database; never touch a non-local database.

### Topology proof

- Add exact edge route `POST /rpc/availability/set`; every other path/method stays Node.
- After the items proof:
  1. Set the seeded install to `allSpaces` through Rust; read it through Node and assert the availability and child skill/server placement.
  2. Set it back through Node; read it through Rust and assert parity.
  3. Change a skill's availability through Rust and verify the returned value, the row, and the availability table through a direct Node read.
  4. Attempt a name collision and a non-member space through the edge; assert Node's exact error bytes and that no rows changed.
  5. Assert 401, 403, and the fallback forms (GET, OPTIONS, PUT, trailing slash, query, mixed-case, encoded) with Node's `x-voice-id` expose marker.
- Preserve every existing proof step.

## Implementation notes (2026-11-28)

- `rust/api/src/availability_set.rs` owns exactly `POST /rpc/availability/set`. It reuses the sidecar client, the shared `rpc` decorator and body ceiling, the SQLx pool, and the derived bypass key; it adds `rpc::read_limited_body` for the request body.
- Input decoding matches oRPC's `toStandardBody`: a missing `Content-Type` is JSON, a value starting with `application/json` is JSON with a case-sensitive prefix, other media types are no input, an empty body or a non-object document is no input, and a JSON `null` or unparseable body is Node's `Malformed request` envelope. Validation reproduces the intersection of `{kind,id}` and `SpaceAvailability` issue by issue, including the duplicated `expected object` issue for a non-object input and the `later` issue order. Captured Node bytes are pinned for a missing field, bad kind, empty array, non-string id, missing envelope, and the combined case.
- One transaction sets tenant settings for `assertOwnSpaces` and the visible-item read, then switches transaction-locally to the system settings for the name checks, writes, secret moves, and plugin cascade. No `set_config(..., false)`.
- Advisory locks use `pg_advisory_xact_lock(hashtextextended($1, 0))` with `plugin:<userId>`, `names:skill:<userId>`, and `names:mcpServer:<userId>`.
- Name checks use `ILIKE` with the raw name for skills and exact `slug` for MCP servers, and only an overlapping availability conflicts. A plugin checks every child skill and server before writing anything.
- Placement mirrors `place`: deduplicated requested spaces, Node's home rule, `[home, ...requested without home]`, the item's home/allSpaces update, delete-then-insert availability rows, account-scope secret when the item reaches more than one space, and child skill/server placement for an install. Agent skills and MCP servers also set `updatedAt = now()`, as Prisma's update does.
- The route mounts only when `RAKAZO_AUTH_SIDECAR_TOKEN` is set. A handler database outage answers Node's captured oRPC JSON 503 with `Retry-After: 5` (added by Node's `mountRpcRoute`); other database failures are a sanitized 500.
- A sidecar/session outage is outside oRPC in Node, so Hono answers `text/plain; charset=UTF-8` `Service Unavailable` with `Retry-After: 5`. The shared `rpc::refusal` uses that for every authenticated Rust route.
- Request body decoding matches oRPC's `toStandardBody`: a missing `Content-Type` is JSON, a value starting with `application/json` (case-sensitive prefix) is JSON, and other media types are no input.
- Skill name checks use `ILIKE` with the raw name, matching Prisma's `mode: "insensitive"`; `_`, `%`, and `\` remain pattern characters.
- `rust/api/tests/availability_set.rs` proves the route with a stub sidecar and an injected placement. `rust/api/tests/availability_set_postgres.rs` proves a successful write leaves no `app.*` setting on the reused backend and that the route blocks on the exact `names:skill:<userId>` and `plugin:<userId>` locks held by another connection.
- `apps/api/scripts/availability-set-parity.test.mjs` builds each case twice, runs Node's real oRPC handler and `setAvailability` against the first state and the Rust binary against the second, compares the bytes, and compares `agent_skills`, `mcp_servers`, `capability_installs`, the three availability tables, and `secrets` row for row. Error cases additionally prove neither side changed a row.
- Topology: `infra/compose/edge-topology.toml` adds only the exact POST. The seed now resets the proof's items and adds a child skill, a child server with a secret, and two case-insensitive same-named skills in different spaces. The proof writes the install through Rust and reads it through Node, writes it back through Node and reads it through Rust, moves the skill through Rust and reads the row through Node, writes it back through Node and reads it through Rust, and proves the conflict and non-member bytes with unchanged rows plus 401/403 and every fallback.

## Round 2 (2026-11-28)

- Handler outages now match Node's real route: the oRPC JSON 503 with `Retry-After: 5`. The parity scripts capture them through `mountRpcRoute` with request logging, CORS, and the no-store middleware; the bare `RPCHandler` had missed the header.
- Sidecar/session outages now match Hono's `handleHttpError`: `text/plain; charset=UTF-8`, body `Service Unavailable`, `Retry-After: 5`. The shared `rpc.rs` refusal applies it to presets, items, and set.
- Body decoding now models `toStandardBody`: missing `Content-Type` is JSON; the prefix check is case-sensitive `application/json`; `application/json-patch+json` is JSON; `Application/JSON` and other media types are no input.
- Skill names now use `ILIKE` with the raw parameter, so `_`, `%`, and `\` are patterns exactly as Prisma's insensitive mode sends them.
- Parity fixtures now use the same name for the overlapping and non-overlapping skill checks, add an exact non-overlapping MCP slug, add `_` and `%` name cases, and add the actor-space home branch with duplicate and reordered space ids.
- A CI job (`rust-api-postgres`) in both workflow copies migrates a service-backed Postgres with a runtime login, builds the release binary, and runs both Node parity scripts and the real-PostgreSQL write tests on pull requests and main. It does not run the manual topology gate.

## Round 3 (2026-11-28)

- Added the backslash ILIKE proof: an existing `ab` and a moved `a\b` in an overlapping space conflict through both Node's Prisma filter and the Rust `ILIKE` with the raw parameter.
- An empty `Content-Type` header value is now JSON, matching oRPC's `!contentType` check; a unit test and a parity case cover it.
- Known difference: oRPC parses `multipart/form-data` into a `FormData` body, while Rust treats it as no input. The contract input is a JSON object, and no client sends a multipart envelope to `availability.set`; the web, desktop, mobile and script callers all send `application/json`. Revisit only if a real caller starts sending multipart.
- The presets parity script now captures the real Hono route and expects Hono's plain-text 503 for session outages; it runs in the `rust-api-postgres` CI job after the release build.

## Verification

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
node --import=tsx --test apps/api/scripts/availability-parity.test.mjs
node --import=tsx --test apps/api/scripts/availability-set-parity.test.mjs
pnpm test:edge-topology
pnpm test:edge-topology --skip-build --report rust/edge/report/topology-proof.json
rtk pnpm --filter @rakazo/testkit check
rtk pnpm checks
git diff --check
```

Rebuild only what changed. If the live gate cannot run, report it blocked. Update `rust/MAP.md`, `rust/HANDOFF.md`, and the plan. Commit only intended files. Do not push.
