# Rust Migration Map

Updated: 2026-11-26

## Goal

A Rust-owned product runtime that preserves existing behavior and contracts, with the original implementation retained as reference and fallback until every proof gate passes.

## Current state

- Repository: `main` at `0b27f148b2274eb4ebc580923ed1a51f73a15157`.
- Analyzer: 566 units; 240 ready, 188 caution, 3 blocked, 135 keep, 1 parse error.
- Rust crates: two proof crates at `rust/units/contracts-text` and `rust/units/core-message-preview`; no production unit enabled.
- First approved approach: Rust core plus compatibility islands.
- Current phase: preview-batch checkpoint complete; correctness is proven, but JSON-heavy batching remains slower and no production unit is enabled. The next unit must reduce bridge traffic or include a larger server-side caller loop.
- Whole-app HTTP recording: pending a reproducible local API/database harness.
- Front door: pending whole-app recording; no production route has moved.

## Decision index

- ADR-001 through ADR-016: see `DECISIONS.md`.
- Port rules: see `RULES.md`.
- Domain names: see `GLOSSARY.md`.
- Research: see `research/`.

## Waves and units

### Wave 0: Foundation and characterization

| Unit | State | Notes |
| --- | --- | --- |
| Migration spec, plan, decisions, glossary, rules | done (2026-11-26) | Foundation documents written; first-unit plan is executable. |
| Rust toolchain | done (2026-11-26) | `rust/rust-toolchain.toml` pins Rust 1.100.0; wasm target installed. |
| Rust workspace | open | Add workspace metadata when the API front door is scaffolded. |
| Whole-app behavior corpus | open | Split API, worker, desktop, web, and mobile by process/topology. |
| Rust API edge and fallback | open | Proxy all routes first; preserve streaming and WebSocket upgrades. |

### Wave 1: Pure leaf units

| Unit | State | Notes |
| --- | --- | --- |
| `packages/contracts/src/text/` | gate passed; performance-held (2026-11-26) | 1,505/1,505 recorded and 974/974 fresh cases match. Overall 2.7x slower across wasm; not enabled. Revisit with callers. |
| `previewMessageText` plain-preview aggregate | gate passed; performance-held (2026-11-26) | 807/807 recorded and 900/900 fresh cases match. `plainTextFromMarkdown` is 2.06x faster, but `previewMessageText` is 0.37x across wasm; not enabled. Next port must batch or include callers. |
| `normalizeBotMessages` preview batch | gate passed; performance-held (2026-11-26) | 1,029/1,029 recorded and 1,394/1,394 fresh cases match. Caller-level speedup is 0.37x at 6 messages and about 0.41x at 20/100; not enabled. JSON/bridge overhead exceeds saved Markdown work. |
| `packages/logging/src/bounded-event.ts` | open | Analyzer start-here. |
| `packages/i18n/src/cron.ts` | open | Timezone and scheduling traps require recorded cases. |
| `packages/i18n/src/meeting.ts` | open | Locale and formatting parity. |
| `infra/sandboxes/supervisor/src/readiness.ts` | open | Pure readiness/parser behavior. |
| `packages/adapter-kit/src/model-errors.ts` | open | Provider-neutral error contracts. |
| `packages/core/src/asks/` | open | Domain state and validation. |

### Wave 2: Data and crypto compatibility

| Unit | State | Notes |
| --- | --- | --- |
| Content crypto and key wrapping | open | Golden vectors and tamper cases. |
| Secret store and wrapped environment values | open | Preserve legacy and current formats. |
| Screen capabilities and user-device credentials | open | Exact AAD, nonce, and token rules. |
| Archives and account import/export | open | Cross-compatible Node/Rust ZIP and path rules. |
| RLS, repositories, and PostgreSQL 16/18 | open | Whole-transaction ownership and runtime-role checks. |

### Wave 3: Server foundations

| Unit | State | Notes |
| --- | --- | --- |
| Realtime LISTEN/NOTIFY and SSE | open | Node remains authorization authority initially. |
| Graphile boundary and job semantics | open | Keep Node host until conformance passes. |
| Better Auth/SCIM boundary | open | Keep Node until auth parity passes. |
| Storage, secrets, and provider-neutral interfaces | open | Capability-scoped sidecars. |

### Wave 4: Runtime and providers

| Unit | State | Notes |
| --- | --- | --- |
| Pi runtime boundary | open | Node sidecar; Rust owns policy and state. |
| MCP protocol and npm boundary | open | Rust client where proven; npm/Node sidecar remains. |
| Tools, context, checkpoints, cancellation | open | Port tangled run engine together. |
| Provider adapters, voice, meetings | open | Temporary provider sidecars allowed. |

### Wave 5: Composition roots

| Unit | State | Notes |
| --- | --- | --- |
| API routes and RPC | open | Route-by-route after edge and auth gates. |
| Worker and task executors | open | Preserve direct start plus durable backup. |
| Web server and static/PWA policy | open | Service worker remains browser JavaScript. |
| Supervisor, updater, and CLIs | open | Platform and artifact contracts remain exact. |

### Wave 6: UI and native integration

| Unit | State | Notes |
| --- | --- | --- |
| Shared UI tokens and navigation contracts | open | Behavior and accessibility proof. |
| Selected feasible screens | open | Per-screen gate; dynamic features remain islands. |
| Windows desktop Rust sidecar | open | Electron shell remains initially. |
| macOS desktop and mobile FFI | open | Later milestone with signing/store/extension gates. |

### Wave 7: Lift and cutover

| Unit | State | Notes |
| --- | --- | --- |
| Remove fallback and lift | open | Requires 100 percent replay, zero fallback, and every unit gate passing. |
| Production cutover and rollback | open | User decision after proof report. |

## Blocked and kept units

- Blocked by dynamic execution: `apps/mobile/metro-transformer.js`, `scripts/checks/`, `scripts/exploratory-qa/`.
- Kept as browser/native islands: service workers, JSX/React execution, MCP Apps, sandboxed HTML, Mermaid, Observable Plot, noVNC, media/call UI, and platform extensions.
- Kept as temporary sidecars: Pi, npm MCP servers, Better Auth/SCIM, Graphile, Prisma extensions.

## First-unit checkpoint

- Crate: `rust/units/contracts-text`.
- Recorded parity: 1,505/1,505.
- Fresh differential parity: 974/974, seed `437734048`.
- Gate: passed, including fmt, clippy, tests, build, API, unsafe, lockfile, advisories, size, literals, error paths, panics, and behavior.
- Benchmark: 2.7x slower overall; `httpUrl` and `linkLabel` faster, the four small string helpers slower.
- Activation: none. The original TypeScript remains authoritative.
- Repository checks: 158/158 passed.

## Second-unit checkpoint

- Crate: `rust/units/core-message-preview`.
- Recorded parity: 807/807.
- Fresh differential parity: 900/900, seed `661295116`.
- Gate: passed all 15 checks.
- Benchmark: `plainTextFromMarkdown` 2.06x faster; `previewMessageText` 0.37x; overall 0.87x. The aggregate remains performance-held and disabled.
- Focused TypeScript tests: 230/230 passed; core typecheck passed.
- Repository checks: 158/158 passed.
- Activation: none. Do not enable this crate by itself.

## Preview-batch checkpoint

- Crate: `rust/units/core-message-preview`, extended with `normalizeBotMessages`.
- Recorded parity: 1,029/1,029; fresh differential parity: 1,394/1,394, seed `846982861`.
- Gate: passed all 15 checks; 17 native tests passed.
- Benchmark: 0.37x at 6 messages, 0.41x at 20, 0.41x at 100; standard report 0.41x for the batch.
- Focused TypeScript tests: 234/234 passed; core typecheck passed; repository checks 158/158 passed.
- Activation: none. The TypeScript batch contract remains available, but no production caller uses the Rust batch.

## Open questions

None. Further questions are raised only when a unit exposes an unreachable proof boundary or a contract change.

## Out of scope

- Astro marketing/docs.
- Development, test, release, and exploratory tooling as product features.
- Silent protocol, auth, ORM, queue, browser-engine, or update-format upgrades.

## Checkpoint reporting

Every checkpoint reports units done, gate output, diff/replay counts, benchmark verdicts, fallback rate, known differences, and remaining work. `rust/PORT_MAP.md` is generated by `rust-anything map --write` and checked against this plan.
