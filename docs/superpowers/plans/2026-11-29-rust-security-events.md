# Rust security-event sidecar and approval-rule audit

## Status

Implemented 2026-11-29 in `apps/api/src/security/security-events-route.ts`, `apps/api/src/http/internal-bridges.ts`, `rust/api/src/security_events.rs`, `rust/api/src/approval_rules.rs`, and the topology proof. Node keeps every lookup and every sanitization rule; Rust sends only the event, the caller fields, and the same content-free metadata after a committed write. Approval rules mount only with both the auth and security-event tokens.

## Goal

Give Rust writes Node's exact `security_events` + `audit_events` behavior for approval-rule changes, including the caller's IP and user agent, without moving the audit logic out of Node. This removes the documented production blocker for `approvalRules.set`/`.remove`. Topology-only; no production route or traffic change.

## Contract

Private Node endpoint, mounted only with `RAKAZO_SECURITY_EVENTS_TOKEN` (32+ chars, dedicated, not another token):

- `POST /internal/security-events`
- Same private-peer + constant-time token guard as the auth and roster sidecars: any guard/transport failure is an empty 404, never 401.
- A dedicated body limit (64 KiB) before parsing; the guard runs first, so an unauthorized oversized body is still the empty 404.
- Body: `{"type","userId"?,"spaceId"?,"ip"?,"userAgent"?,"metadata"?}` using the existing `SecurityEventInput` shape. `type` must be one of the contract's security event types; every optional field is a string or null; metadata is a flat object of string, finite number, boolean, or null values.
- The endpoint calls the existing `recordSecurityEvent(input)` from `packages/db/src/account/security-events.ts`, which:
  - logs the `security.event` line,
  - writes the `security_events` row as system,
  - writes the `audit_events` row (`action = type`, user actor, actor label email, space name, organization, ip, user agent, metadata).
- Never throw for a failed audit write; return `{"ok":true}`. The write already happened and Node's audit path is best-effort too.
- Sanitization, key limits, content-key removal, bounded ip/user-agent, and actor/space/org lookups stay in the existing Node functions; none is duplicated.
- `apps/api/src/http/internal-bridges.ts` mounts this route and the roster bridge together in `app.ts`; each still mounts only with its own token.

## Rust

- `rust/api/src/security_events.rs` adds `SecurityEventsClient` with the dedicated token and `RAKAZO_API_INTERNAL_URL` (`/internal/security-events`), `no_proxy`, no redirects, a 2-second timeout, a 64 KiB bounded response read, and no body logging.
- After a committed `approvalRules.set` or `.remove` (not list), send:
  - `type: "approval.policy.changed"`;
  - the actor's `userId` and `spaceId`;
  - `ip` = the first `X-Forwarded-For` value, trimmed (the edge's client), else absent;
  - `userAgent` = the incoming `User-Agent`, bounded to Node's 512 UTF-16 units;
  - metadata `{procedure:"approvalRules.set",effect,matchKind}` or `{procedure:"approvalRules.remove",id}`.
- The audit call happens after commit. A failure must not fail or roll back the write. Match Node's middleware order: the write succeeds, then the audit is attempted.
- Mount approval rules only when the auth and security-events tokens are both set. Other auth routes may still mount with only the auth token.
- No session-level RLS changes.

## Topology

- Pass a synthetic `RAKAZO_SECURITY_EVENTS_TOKEN` to topology `api` and `api-health` only; never production, never worker.
- `scripts/edge/topology-approval-rules.mjs` performs Rust `approvalRules.set` and `.remove` through the edge with synthetic `X-Forwarded-For` and `User-Agent` values, and a Node control with its own caller fields, then reads the `security_events` and `audit_events` rows and asserts:
  - type/action `approval.policy.changed`;
  - the actor and Space;
  - the metadata procedure/effect/matchKind or procedure/id;
  - the exact ip and user-agent;
  - the audit actor label email, Space name, organization, outcome success, null target.
- Every existing topology step is preserved; the artifact stays public-safe (booleans, statuses, and counts only).
- The failed-sidecar case cannot be isolated inside the Compose proof without a second Rust instance or a wrong token that would fail the positive case too. It is proven instead by `rust/api/tests/security_events_postgres.rs` against real PostgreSQL: a closed sidecar port leaves the rule committed and the request at 200 with no audit rows, plus `rust/api/tests/security_events.rs` for the client's 503, timeout, and unreachable behavior.

## Production follow-up

After the sidecar is proven:

- Add `approvalRules.list/set/remove` to `Caddyfile.edge`, `edge-prod.toml`, the production overlay's audit token, and the deploy gate.
- The approval rules remain topology-only until then.
- Update the approval-rule plan/MAP/HANDOFF to point at this unit as the blocker.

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

Restore unrelated `pnpm-lock.yaml` churn. Update `rust/MAP.md`, `rust/HANDOFF.md`, the approval-rule plan, and this plan. Commit only intended files. Do not push.
