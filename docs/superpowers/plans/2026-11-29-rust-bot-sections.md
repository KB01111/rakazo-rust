# Rust bot sections CRUD

## Goal

Port the four `botSections` RPCs to Rust with Node's exact DTOs, ordering, name validation, space lock, conflicts, deletes, and refusals. Topology-only; no production route or traffic change. This is the next tenant-RLS CRUD family after availability.

## Contract

- `botSections.list`: no input; `{"json":[{id,name,position,createdAt,updatedAt},...]}` for the actor's space, ordered by `position` asc then `createdAt` asc. No `spaceId` field.
- `botSections.create`: input `{botId?, groupId?, name}` with exactly one of `botId`/`groupId`; output one section. The target bot/group must be in the actor's space and not archived. The name is trimmed before use. A section with the exact same name in the space is reused (filed into), not a conflict: creation never answers 409.
- `botSections.update`: input `{sectionId, name}`; same name is a no-op; renaming onto another section in the space is `BotSectionNameConflictError` 409; output one section.
- `botSections.remove`: input `{sectionId}`; output `{id, releasedBots, releasedGroups}`; the section row is locked `FOR UPDATE`, counts are read, the section is deleted, and the bots/groups keep existing unsectioned through `SET NULL`.

Dates are Prisma/JS ISO strings: millisecond precision, `YYYY-MM-DDTHH:mm:ss.sssZ`. Node's Prisma client binds one client-side `Date` for both inserted timestamps and a fresh one on update, so Rust uses one `date_trunc('milliseconds', clock_timestamp())` value per write (truncated, not rounded, and not the transaction-start `now()`).

## Behavior

- `create` runs in one transaction: find the target, `lockSpaceForContentCreation` (`pg_advisory_xact_lock(hashtextextended(space_id, 0))` plus the membership and `deletingAt` check), find an existing section in the space by exact name ordered by position/createdAt, otherwise create at `max(position)+1`, set the target's `sectionId`, return the section.
- `update` runs in one transaction: find the section in the actor's space; return it unchanged when the name matches; otherwise take the same space lock, check another section with the exact new name, conflict 409, update, return.
- `remove` runs in one transaction: `SELECT id FROM bot_sections WHERE id=$1 AND "spaceId"=$2 FOR UPDATE`; count bots and chat groups with that section; delete; return the counts. The row lock makes a concurrent move into the section wait until the delete commits.
- After a committed `create`, `update` (including a same-name no-op), or `remove` (not `list`), Rust calls Node's private `POST /internal/notifications/roster` with the actor's Space, so the same `{spaceIds:[...]}` roster signal Node's authed middleware publishes still reaches `notifications.subscribe`. The call is bounded (2 seconds), happens after the commit, and never fails or rolls back the write. It sends only the dedicated token and a JSON body, and logs neither.
- Any error rolls back every write in the transaction. Every operation is tenant-scoped: transaction-local `app.space_id`/`app.user_id` with the bypass off. `bot_sections` and `chat_groups` have no row-level-security policies, and `bots` is read and written under its tenant policy, so no system context or bypass key is used, matching Node's `runAsTenant`.
- Stored names pass Node's write sanitization for name-like fields: NUL becomes U+FFFD and the bidirectional controls `stripDirectionalControls` names are removed. Lookups by name use the raw trimmed input, as Prisma filters are not sanitized.
- A lone-surrogate JSON escape (`"\ud800"`) is accepted, not rejected as malformed: Node's `JSON.parse` keeps it and its UTF-8 database encoding turns it into U+FFFD, so the shared oRPC body decoder repairs unpaired escapes to U+FFFD before parsing. A valid surrogate pair is untouched. The decoder records repaired strings with their JSON paths; the update route consults only `json.name`, so a repaired id, key, or ignored unknown-key value does not change Node's same-name no-op. A repaired `json.name` never matches a stored U+FFFD and takes the lock and conflict lookup, and the repaired name is used for the lookup and write, matching Node's driver.

## Validation parity

- `threadTarget`: exactly one of `botId`/`groupId`; the error path/message matches Node's superRefine. Zod runs the refinement only when every provided field had the right type, so a non-string id reports its type issue alone; an empty id reports `too_small` plus the refinement.
- `BotSectionName`: JS `trim()` then 1..60 **Unicode code points**, which is how Zod 4.6.7 measures strings (its `max`/`min` checks count code points, using a UTF-16 fast path only when the answer is already certain). The plan's first draft said UTF-16 code units; the real envelope allows 60 astral characters and rejects 61. The JS whitespace set is exact: BOM and the Zs/line terminators are trimmed, NEL (U+0085) and U+180E are not.
- `Id` is a non-empty string. Unknown keys are stripped by Zod and never reach the repository.
- Content-type and body decoding follow the shared `rpc` helper (missing = JSON, case-sensitive `application/json` prefix, `application/json-patch+json`, empty header = JSON).

## Refusals

Match Node's exact status/body for:

- 401 no actor, 403 cross-site, 426 outdated client, 413 oversized, 500 internal, 503 handler database outage with `Retry-After: 5`, text 503 session/sidecar outage with `Retry-After: 5`.
- 404 `IsolationError` for a missing/invisible/stranger target or section; Node's message is `Resource not found`, not the availability routes' `Not Found`.
- 409 space-deletion-in-progress and `BotSectionNameConflictError` ("Section name already used").
- Validation 400 envelopes, including the refinement's `code`/`message`/`path` key order.
- The private roster endpoint is Node's guarded bridge: a non-POST, wrong or missing token, forwarded/browser request, or non-private peer is the same empty 404; a malformed `{spaceIds}` body is 400; a publish failure is a sanitized 500. The guard runs before a dedicated 64 KiB body limit, so an unauthorized oversized body is still the empty 404 and an authorized one is a 413 with the auth routes' envelope. It mounts only when `RAKAZO_NOTIFICATIONS_TOKEN` (32+ characters) is set, and the topology passes that token to `api` and `api-health`; production Compose does not.
- The bot-section routes mount only when **both** `RAKAZO_AUTH_SIDECAR_TOKEN` and `RAKAZO_NOTIFICATIONS_TOKEN` are configured. Other auth routes still mount with the auth token alone; a self-host with only that token leaves bot sections off rather than restoring the stale-sidebar bug.

## Tests

### Route/unit

- Stub sidecar: exact success bytes and field order, empty list, conflicts, 404s, 409s, validation, headers, path/method 404, no session-level settings leak.
- Roster signal: create, rename, same-name rename, and remove publish exactly once with the actor's Space after success; list and refused writes publish nothing. The Rust client sends only the dedicated token and `{"spaceIds":[...]}`, and an unreachable Node never fails the caller. Node's route tests pin the guard's empty 404s, the 64 KiB limit after the guard, the body rules, and the publish call. Rust mounts these routes only with both tokens; only the auth token leaves bot sections 404 while presets and availability still serve.
- The update route carries whether the input name was repaired, so a raw lone surrogate never matches a stored U+FFFD as the same-name no-op.

### Real PostgreSQL parity

`apps/api/scripts/bot-sections-parity.test.mjs`:

- Separate fresh states for Node and Rust; two users and spaces; bots and groups (including archived and another user's); sections with positions and timestamps; exact-name conflicts; case-variant names allowed; target moves; removing a section releases bots/groups; stranger/non-member/deleting-space refusals.
- Compare every response as the raw body string after replacing only generated ids and runtime timestamps, so field order, escaping, and every other byte are proven, and compare every affected row (`bot_sections`, `bots.sectionId`, `chat_groups.sectionId`, counts).
- Cover the 60-code-point boundary (astral and ASCII), a leading BOM, NEL, empty names, unknown keys, duplicate keys, update same-name, a non-member actor, and lone-surrogate JSON escapes in create and update (Node stores U+FFFD; Rust matches), including a raw lone-surrogate update that conflicts with another U+FFFD section (409), one with no conflict (200, updatedAt bumped), a normal same name with an unrelated repaired unknown-key value that stays the no-op, duplicate `json.name` or outer `json` keys that follow the last occurrence, and a 65-level unknown sibling before a repaired name that still takes the update path.
- Prove a deeply nested body (10,000 levels) returns the malformed 400 without crashing the service. The repair walker parses up to `serde_json`'s 128-level recursion limit and skips deeper values with a bounded iterative scan, so the main parser still answers and no accepted body loses the `json.name` after a deep sibling. Unit cases cover the skip scanner's escaped quotes, backslashes, braces and brackets inside strings, numbers, booleans, null, an inner repaired `name` that is not recorded, the exact 128/129 container boundary, and malformed or unterminated skipped strings that still answer 400.
- Prove the Space advisory-lock waits for create and rename and the section row-lock waits for a remove and a move using `pg_blocking_pids` before releasing the holder, then let both complete.
- Skip without a local DB; never touch a non-local one.

### Topology

- Add exact edge routes for list/create/update/remove; all other methods/paths stay Node.
- After signup, create a section and move a bot with Rust, then read with Node; create with Node, then list/update with Rust; remove with each side and assert the response counts and the released rows; update conflict 409 and missing 404 leave every row in the Space unchanged across each table's applicable columns (ownership, names, section and bot positions, section links, archived flags, and creation/update timestamps); 401/403; fallbacks (GET, OPTIONS, PUT, trailing slash, query, mixed-case, encoded) with Node's `x-voice-id` marker.
- Subscribe to `notifications.subscribe` and assert a new `roster` frame arrives after each Rust create, rename, same-name rename, and remove, and after a Node create as the control. The signal is not synthesized.
- Preserve every existing proof step; keep the artifact public-safe (no emails, user/space/section IDs, cookie names/values, tokens, bodies, or long hex).

### CI

- Add the bot-sections PostgreSQL test and parity script to the `rust-api-postgres` job in both identical workflow copies.

## Verification

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
node --import=tsx --test apps/api/scripts/bot-sections-parity.test.mjs
pnpm test:edge-topology
pnpm test:edge-topology --skip-build --report rust/edge/report/topology-proof.json
rtk pnpm --filter @rakazo/testkit check
rtk pnpm checks
git diff --check
```

No production Compose, Caddy, deploy, health-check, updater, or traffic change. Update `rust/MAP.md`, `rust/HANDOFF.md`, and this plan.

## Result

Implemented on 2026-11-29 on `rust-migration`, then corrected for review on the same day.

- `rust/api/src/bot_sections.rs` owns the four exact routes and shares the sidecar verifier, `rpc` decorator/refusals, body ceiling, SQLx pool, and tenant-local settings. It adds no system context and no bypass key. `rust/api/src/roster.rs` publishes Node's roster signal through the guarded private endpoint after a committed write. The routes mount only when both `RAKAZO_AUTH_SIDECAR_TOKEN` and `RAKAZO_NOTIFICATIONS_TOKEN` are set.
- `rust/api/src/rpc.rs` repairs unpaired surrogate escapes to U+FFFD before parsing, matching Node's database encoding, and keeps Zod's per-variant issue key order. The update route records whether the input name was repaired, so a raw lone surrogate never matches a stored U+FFFD as the same-name no-op; the repaired name is used for the conflict lookup and write.
- `rust/edge/src/config.rs` and `infra/compose/edge-topology.toml` accept only the four exact `POST` targets; every other form stays on Node.
- `apps/api/src/notifications/roster-route.ts` adds the token-guarded, private-peer `POST /internal/notifications/roster`, mounted only when `RAKAZO_NOTIFICATIONS_TOKEN` is set. The guard runs before a dedicated 64 KiB body limit. `RAKAZO_NOTIFICATIONS_TOKEN` is validated at Node boot and in Rust, passed only to `api` and `api-health` in the topology, and absent from production Compose.
- Tests: 51 API unit tests, 23 bot-section HTTP tests, 15 config tests, 5 roster-bridge tests, 4 bot-section PostgreSQL tests, and 103 edge tests pass on Windows. The parity script passes 2/2 against a disposable PostgreSQL 18 with all 333 migrations, comparing raw bodies for 48 cases after normalizing only generated ids and runtime timestamps, plus validation, both outage paths, the lone-surrogate cases, and `pg_blocking_pids` proof of the Space advisory-lock and section row-lock waits.
- Topology: `pnpm test:edge-topology` and `pnpm test:edge-topology --skip-build --report rust/edge/report/topology-proof.json` pass with `"ok": true`; the new `botSections` step proves both write directions, counts, refusals with every Space row unchanged across each table's applicable columns, Node ownership of every fallback, and a real `roster` frame after each Rust write and a Node control write. Every prior step is unchanged.
- CI: both `test-suites.yml` copies run the parity script and `bot_sections_postgres` in `rust-api-postgres`.
- Known difference: none for the lone surrogate; it now matches Node's behavior for both create and update.
