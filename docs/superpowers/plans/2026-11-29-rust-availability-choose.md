# Rust `availability.chooseForSpace`

## Goal

Port the last availability RPC, `availability.chooseForSpace`, so the availability family (items, set, choose) runs in Rust for the disposable topology with Node parity. This is the batch write used when a space is created. No production traffic change.

## Global constraints

- Better Auth remains the sole identity authority through the guarded sidecar.
- Topology/proof only; no production Compose, Caddy, deploy, health-check, updater, or traffic change.
- RLS reads are tenant-local, owner writes system-local, all inside one transaction; never session-level settings.
- Reuse the existing SQLx pool, `rls` key, `rpc` decorator, and availability modules. No new secret or vendor code.
- Synthetic data only; public-safe evidence.
- Rust 1.100.0, edition 2024, no unsafe, no reachable panics.

## Contract

- Exact raw route: `POST /rpc/availability/chooseForSpace`.
- Input: `{"json":{"spaceId":string,"items":[{"kind":"skill"|"mcpServer"|"install","id":string}, ...]}}`, `items` max 500.
- Output: `{"json":{"ok":true}}`.
- Exact invalid-input, 401, 403, 404, 409, 413, 426, 500, 503 envelopes match Node, including the shared plain-text session outage and JSON handler outage with `Retry-After: 5`.
- Headers: content type, no-store, CORS, build, renewal, as the other authed routes.
- Other paths/methods/trailing slash/query/encoded forms stay on Node.

## Behavior

Match `chooseForSpace` in `apps/api/src/spaces/name-claims.ts`:

1. Open one transaction.
2. `assertOwnSpaces(tx, actor, [spaceId])`: the space is the actor's and not deleting.
3. Read the actor's memberships (`spaceId` where the user is a member and the space is not deleting), in Node's order.
4. Read `ownItems` across all the actor's spaces in system context: installs, servers, skills with `spaceId`, `allSpaces`, and availability rows.
5. Build `chosen` from the input items (`kind:id`, deduped).
6. For each owned item in Node's order:
   - `here = allSpaces || spaceIds.includes(spaceId)`
   - `want = chosen.has(kind:id)`
   - skip when `want === here`
   - `next = want ? {allSpaces:false, spaceIds:[...spaceIds, spaceId]} : {allSpaces:false, spaceIds: allSpaces ? others : spaceIds.filter(id => id !== spaceId)}`
   - skip when `next.spaceIds` is empty
   - `place` the item (reuse the exact `availability.set` write logic: advisory locks, name checks, home/dedupe, availability rows, secrets, plugin cascade).
7. Return `{ok:true}`; any conflict or error rolls back every item.

Refactor `ownItems` and `place` into shared modules if needed so both routes use one implementation. Do not change the read/write route behavior; their tests and parity scripts must stay green.

## Tests

- Stub-sidecar route tests: exact success, invalid input, non-member space, 401/403/404/413, name-conflict rollback, no session-level settings leak.
- Real-PostgreSQL parity script `apps/api/scripts/availability-choose-parity.test.mjs`: separate fresh states for Node and Rust; seed two users, several spaces, all kinds, plugin with children, name conflicts, and `allSpaces`; compare returned JSON and every affected table after the full batch, including a conflict that must roll back every item. Cover duplicates, 500-item cap, empty items, invisible items, and second-user isolation. Skip without a local DB; never touch a non-local one.
- Topology: exact edge route; Rust choose -> Node read and Node choose -> Rust read for a skill and an install; exact availability; conflict/no-member leave rows unchanged; 401/403; fallbacks stay on Node with `x-voice-id`; preserve every existing step.
- Public-safe artifact: no emails, user/space/item IDs, cookie names/values, tokens, bodies, or long hex.

## Verification

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
node --import=tsx --test apps/api/scripts/availability-choose-parity.test.mjs
cargo test --manifest-path rust/api/Cargo.toml --test availability_choose_postgres --locked
node --import=tsx --test apps/api/scripts/availability-parity.test.mjs
node --import=tsx --test apps/api/scripts/availability-set-parity.test.mjs
node --import=tsx --test apps/api/scripts/auth-presets-parity.test.mjs
pnpm test:edge-topology
pnpm test:edge-topology --skip-build --report rust/edge/report/topology-proof.json
rtk pnpm --filter @rakazo/testkit check
rtk pnpm checks
git diff --check
```

Update `rust/MAP.md`, `rust/HANDOFF.md`, and this plan. Commit only intended files. Do not push.

## Status (2026-11-29)

Done. Everything below is implemented and verified.

- New `rust/api/src/availability_choose.rs` owns the exact route, validation, transaction, and response. `rust/api/src/availability_place.rs` is the shared `place` implementation; `availability_set` and `availability_choose` both call it. `availability.rs` now exposes one `load_owned` used by the items route and the batch route; its row carries the slug and secret placement needs.
- The oRPC body decoder and validation issue shapes moved from `availability_set.rs` to `rpc.rs`, with the route-specific issue builders left in their routes.
- Reality checks against Node:
  - A non-object input to `chooseForSpace` reports **one** `expected object` issue, because the contract is a plain object rather than the set route's intersection.
  - Zod checks `items.max(500)` before parsing entries, so 501 entries report only `too_big`, even when an entry would otherwise be invalid.
  - Both Node's `chooseForSpace` and the Rust batch route now take `plugin:<userId>` at the start of the batch transaction, before membership or item reads, matching `setAvailability` and closing the plugin-parts race. A Node real-PostgreSQL test holds the same lock in a competing transaction and proves the batch waits on it; the Rust real-PostgreSQL test does the same with the future pending until the lock is released.
  - The batch transaction's initial tenant context uses the actor's session space (`actor.spaceId`), because Node opens the transaction under `runAsTenant(actor)`; the target space is passed as `input.spaceId`. RLS does not cover `space_members` or `spaces`, so the explicit membership filter is what matters, but the settings still match Node.
- Tests:
  - `rust/api/tests/availability_choose.rs` covers the stub-sidecar route matrix.
  - `rust/api/tests/availability_choose_postgres.rs` proves the no-settings-leak, whole-batch rollback, and plugin-lock wait cases against real PostgreSQL. `apps/api/src/spaces/space-availability.postgres.test.ts` proves the Node batch waits on the same plugin lock.
  - `apps/api/scripts/availability-choose-parity.test.mjs` compares Node and Rust bytes and rows across 16 seeded cases plus validation, content-type, and both outage paths.
- Topology: the batch proof lives in `scripts/edge/topology-choose.mjs` (the file-size check rejects a single proof module over 1,000 lines). It is called from `scripts/edge/topology-proof.mjs` after `availabilitySet`, creates a third space, and reseeds before each direction. `scripts/edge/topology-availability.mjs` exports the shared seed and row reader and adds a fifth seeded skill (`chooseSkill`).
- CI: both workflow copies run the new parity script in `rust-api-postgres` after the set script, and run `availability_choose_postgres` alongside `availability_set_postgres` with the same `RAKAZO_API_TEST_DATABASE_URL` and `DATABASE_URL` job environment.
- Results: `rust/api` 133 tests with the local database, `rust/edge` 102 tests, every parity script green, full and `--skip-build --report` topology gates `"ok": true`, `pnpm checks` 173/173 on Linux (the POSIX-shell guard and preflight cases skip on Windows), and `git diff --check` clean. The added real-PostgreSQL case proves the batch waits on `plugin:<userId>`.
