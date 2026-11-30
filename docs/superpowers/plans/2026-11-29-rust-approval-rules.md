# Rust approval rules CRUD

## Goal

Port `approvalRules.list`, `.set`, and `.remove` to Rust with Node's exact settings-scope resolution, account versus Space copies, per-match locks, replacement, DTO, and refusals. Topology-only; no production route or traffic change.

## Status

Implemented 2026-11-29 in `rust/api/src/approval_rules.rs`, with the shared `rust/api/src/js.rs` and `rust/api/src/ids.rs` helpers extracted from `bot_sections`. Node parity is byte- and row-for-row on PostgreSQL 18 for 23 fresh-state cases, then four JSON content-type probes and a mixed-case refusal, each on fresh identical Node/Rust states, then validation, the settings-lock 500, both outage paths, tenant isolation, and the per-match lock. The three edge routes are exact raw POSTs in the disposable topology only.

## Contract

- `POST /rpc/approvalRules/list`: input `{scope?: "account"|"space"}` or no input; output `[{"id","effect","matchKind","matchValue","createdAt"}]`, field order exactly, ordered `createdAt` asc.
- `POST /rpc/approvalRules/set`: input `{scope?, effect, matchKind, matchValue}`; `effect` is `always_allow|require_approval|deny`; `matchKind` input is `tool|connector|site`; `matchValue` is JS-trimmed and at least one character. Output one rule in the same DTO order.
- `POST /rpc/approvalRules/remove`: input `{scope?, id}`; output `{"ok":true}`; a missing row still returns ok.
- Dates are Prisma/JS ISO strings truncated to milliseconds.
- The stored output `matchKind` may also be `category` from legacy rows; the input never accepts it.
- Validation runs in the contract's key order: `scope`, `effect`, `matchKind`, `matchValue`; and `scope`, `id` for remove. The exact Zod issues were captured from Node and pinned in the route tests.

## Scope and ownership

- An explicit `scope` wins.
- Otherwise read `space_setting_overrides` for `spaceId`, `userId`, `setting='confirmations'`: present means `space`, absent means `account`.
- Account rules live in `user_action_approval_rules` and are filtered by `userId`.
- Space rules live in `action_approval_rules` and are filtered by `spaceId` and `createdByUserId`.
- Use tenant-local RLS settings for the actor's Space and user. No system bypass, no session-level settings.

## Behavior

- `list`: resolve the copy, query the owning table ordered by `createdAt` asc.
- `set` in one transaction:
  1. `lockSpaceSettings`: `SELECT 1 FROM space_members WHERE spaceId=$1 AND userId=$2 FOR UPDATE`; no row is Node's generic error (500).
  2. Resolve the copy after the lock.
  3. Take the per-match advisory lock `approval-rule:{owner}:{matchKind}:{lowercased matchValue}`, where owner is `account:{userId}` or `{spaceId}:{userId}`, using the same `hashtextextended`.
  4. Load rows for that owner and `matchKind` selecting id/effect/matchValue. Delete rows whose `lowercased matchValue` equals the new lowercased value and whose effect or exact spelling differs. This keeps one rule per case-insensitive match. The delete is Node's `deleteMany({ where: { id: { in: ids } } })`: its ids come only from that owner-filtered load and RLS narrows it to the tenant; `remove` keeps its explicit owner filter.
  5. Insert the exact rule, or return the existing exact row without changing `createdAt`. Match Node's `upsert(update: {})` result.
  6. Return the DTO.
- `remove` in one transaction: lock the settings row; resolve the copy; delete by `id` plus the owner columns; return ok even when nothing matched.
- Match JS `toLowerCase`/`trim` for the normal ASCII tool/connector/site values the product uses. `rust/api/src/js.rs` uses JS's exact trim set; Rust's `str::to_lowercase` also applies the Final_Sigma rule, so the only remaining difference is the Unicode table version (Node 24.15 uses Unicode 17, Rust 1.100 uses Unicode 18) for letters assigned in between. No product match value contains one.

## Known difference: audit rows

Node's `authed` RPC middleware records the change after a successful `set` or `remove`, outside the settings transaction. It appends:

- a `security_events` row with `type: "approval.policy.changed"`, the actor's `userId` and `spaceId`, the request `ip` and `userAgent`, and metadata `{procedure:"approvalRules.set",effect,matchKind}` or `{procedure:"approvalRules.remove",id}`, plus the matching `security.event` log line.
- an `audit_events` row with `action: "approval.policy.changed"`, `actorType` user, `actorId`, `actorLabel` (the user's email), `spaceId`, `spaceName`, `organizationId`, a null target, `outcome: "success"`, the request `ip` and `userAgent`, and the same metadata.

The Rust routes now record the same event after commit through Node's guarded private `POST /internal/security-events` sidecar. The sidecar calls the existing `recordSecurityEvent`, so sanitization, bounded fields, and every actor/Space/organization lookup stay in Node. The Rust client sends the actor, the first `X-Forwarded-For` value (trimmed), the incoming `User-Agent`, and the same metadata; a failed audit call never fails or rolls back the write. See `2026-11-29-rust-security-events.md`.

The routes mount only when **both** `RAKAZO_AUTH_SIDECAR_TOKEN` and `RAKAZO_SECURITY_EVENTS_TOKEN` are configured, so a deployment with only the auth token leaves approval rules off rather than writing changes with no audit trail. The disposable topology sets both; production does not yet. Approval rules stay topology-only until `Caddyfile.edge`, `edge-prod.toml`, the production overlay's audit token, and the deploy gate are added.

## Refusals

Exact status/body for:

- 401 no actor, 403 cross-site, 426 outdated client, 413 oversized, 400 validation, 500 internal/settings-lock failure, 503 handler outage with `Retry-After: 5`, plain-text 503 session/sidecar outage with `Retry-After: 5`.
- 404 other paths/methods only; the rule operations themselves never 404 for a missing rule.

## Tests

### Route/unit

`rust/api/tests/approval_rules.rs` (17 cases) pins exact DTO field order and dates, empty list, account/space copies, explicit and implicit scope, every effect and input match kind, legacy `category` in list, JS trim, unknown keys, the captured validation envelopes, all shared refusals, the signed-in body ceiling, CORS/build/renewal/no-store headers, exact path/method 404s, the token non-echo, and that the actor's ids reach only the store.

### Real PostgreSQL

- `rust/api/tests/approval_rules_postgres.rs` (4 cases): both copies resolve through the explicit scope and the override; replacement by effect and spelling; exact re-save keeps the id and timestamp; another creator's rule in the same Space survives a save and a remove; a missing membership is the generic error; a reused pool connection keeps no `app.*` setting; `set` waits on the membership row lock; two different-effect saves serialize on the per-match lock and leave one rule.
- `apps/api/scripts/approval-rules-parity.test.mjs`: 23 fresh-state cases, then four JSON content-type probes (missing, empty, `application/json-patch+json`, and `application/json; charset=utf-8`, each 200 with the returned rule) and a mixed-case `Application/JSON` refusal (400, no input), each on two fresh identical Node/Rust states. Raw responses are compared after replacing only generated ids and runtime timestamps, plus every `user_action_approval_rules` and `action_approval_rules` row for the cases. Covers account and Space copies, explicit and implicit scope, order, trim, case-insensitive replacement, exact re-save, another user's account match staying, another creator's same-Space rule staying through a save and a remove, legacy category, missing membership 500, missing remove ok, and wrong-copy remove. Also compares validation, both outage paths, tenant RLS isolation, and proves both implementations wait on the same advisory lock.

### Topology

- `infra/compose/edge-topology.toml` adds only the three exact POST routes.
- `scripts/edge/topology-approval-rules.mjs`: account and Space copies with the override row; Rust set then Node list, Node set then Rust list; replacement and exact re-save; both removals and a missing remove; validation bytes; a missing membership 500 proven by holding a membership delete open until both settings locks wait; 401/403; a list 200 and a remove 200 through the edge proven Rust by the `x-rakazo-build` expose header against direct Node's `x-rakazo-build,x-voice-id`; fallbacks (GET, OPTIONS, PUT, trailing slash, query, mixed case, encoded) with Node's `x-voice-id`. Public-safe report only.
- Both `rust-api-postgres` workflow copies run the parity script and `approval_rules_postgres`.

## Verification

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
node --import=tsx --test apps/api/scripts/approval-rules-parity.test.mjs
pnpm test:edge-topology
pnpm test:edge-topology --skip-build --report rust/edge/report/topology-proof.json
rtk pnpm --filter @rakazo/testkit check
rtk pnpm checks
git diff --check
```

Restore unrelated `pnpm-lock.yaml` churn. Update `rust/MAP.md`, `rust/HANDOFF.md`, and this plan. Commit only intended files. Do not push.
