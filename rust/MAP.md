# Rust Migration Map

Updated: 2026-11-27

## Goal

A Rust-owned product runtime that preserves existing behavior and contracts, with the original implementation retained as reference and fallback until every proof gate passes.

## Current state

- Repository: `main` at `0b27f148b2274eb4ebc580923ed1a51f73a15157`.
- Analyzer: 566 units; 240 ready, 188 caution, 3 blocked, 135 keep, 1 parse error.
- Rust crates: three proof crates at `rust/units/contracts-text`, `rust/units/core-message-preview` and `rust/units/api-message-search`; no production unit enabled.
- First approved approach: Rust core plus compatibility islands.
- Current phase: API message-search projection is correctness-proven through a typed binary page call; every caller-level measurement is still slower than TypeScript, so the crate stays disabled and the API keeps its current JavaScript build.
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
| `packages/contracts/src/text/` | gate passed; performance-held (2026-11-27) | 1,323/1,323 recorded and 2,184/2,184 fresh cases match. Overall 0.16x across wasm; `httpUrl` stays TypeScript-only; not enabled. Revisit with callers. |
| `previewMessageText` plain-preview aggregate | gate passed; performance-held (2026-11-27) | 1,038/1,038 recorded and 1,410/1,410 fresh cases match. `plainTextFromMarkdown` is 1.79x faster, but `previewMessageText` is 0.23x across wasm; not enabled. Next port must batch or include callers. |
| `normalizeBotMessages` preview batch | gate passed; performance-held (2026-11-27) | 1,038/1,038 recorded and 1,410/1,410 fresh cases match through the compact bridge DTO. Caller-level speedup is 1.33x at 1 message, 1.03x at 6, 0.84x at 20 and 0.65x at 100; not enabled. |
| API message-search projection (`packages/core/src/primitives/search.ts`) | gate passed; performance-held (2026-11-27) | 315/315 recorded and 1,161/1,161 fresh cases match, seed `664917055`. The typed binary page call is 0.06x at 0 rows, 0.19x at 1, 0.77x at 20, 0.72x at 100 and 0.80x at 200. Not enabled; no API Wasm packaging change. |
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
- Ported exports: `linkLabel`, `droppedTableHtmlText`, `decodeHtmlEntities`, `trimEndChars`, `trimStartChars`.
- TypeScript-only: `httpUrl`; it is absent from crate metadata, bindings, port, tests and recordings.
- Recorded parity: 1,323/1,323, including 65 calls captured from the focused TypeScript tests.
- Fresh differential parity: 2,184/2,184, seed `912591266`.
- Gate: passed all 15 checks, including fmt, clippy, tests, build, API, unsafe, lockfile, advisories, size, error paths, panics, and behavior.
- Benchmark: overall 0.16x; `linkLabel` is 10.15x faster, the four small helpers are slower.
- Activation: none. The original TypeScript remains authoritative.
- Repository checks: 159/159 passed.

## Second-unit checkpoint

- Crate: `rust/units/core-message-preview`.
- Bridge surface: `packages/core/src/messages/preview-message-bridge.ts`, with an explicit compact input DTO; the public preview API is unchanged.
- Recorded parity: 1,038/1,038, including 374 test-derived inputs and the explicit UTF-16/parser regressions.
- Fresh differential parity: 1,410/1,410, seed `208829818`.
- Gate: passed all 15 checks; 22 native tests passed.
- Benchmark: `plainTextFromMarkdown` 1.79x faster; `previewMessageText` 0.23x; `normalizeBotMessages` 0.19x; overall 0.42x. The aggregate remains performance-held and disabled.
- Focused TypeScript tests: 523/523 passed; core typecheck passed.
- Repository checks: 159/159 passed.
- Activation: none. Do not enable this crate by itself.

## Preview-batch checkpoint

- Crate: `rust/units/core-message-preview`, extended with `normalizeBotMessages` and the compact bridge DTO.
- Recorded parity: 1,038/1,038; fresh differential parity: 1,410/1,410, seed `208829818`.
- Gate: passed all 15 checks; 22 native tests passed.
- Caller benchmark: `normalizeBotMessages` 1.33x at 1 message, 1.03x at 6, 0.84x at 20 and 0.65x at 100; `previewMessageText` 1.35x at one message. Projection, bridge and encoding are included. Results: `rust/units/core-message-preview/report/batch-benchmark.json`.
- Focused TypeScript tests: 523/523 passed; core typecheck passed; repository checks 159/159 passed.
- Activation: none. The TypeScript batch contract remains available, but no production caller uses the Rust batch.

## API message-search checkpoint

- Crate: `rust/units/api-message-search`; unit `packages/core/src/primitives/search.ts`.
- Boundary: `searchMessageTextRows` lives with the core search primitives and the API imports it through `@rakazo/core`; the Rust oracle receives only already-decrypted text rows and returns message/link candidates plus `needsSerializedFallback`. PostgreSQL, RLS, authorization, decryption, deduplication and `SearchHit` construction stay in TypeScript.
- Recorded parity: 315/315, including 37 test-derived calls from the focused suite and 52 explicit edge inputs (Unicode case folds, links, snippet boundaries, batch sizes 0/1/20/100/200, malformed arguments and non-text values); 17 recorded error cases.
- Fresh differential parity: 1,161/1,161, seed `664917055`.
- Caller coverage: the link hit and the serialized fallback hit are asserted as full `SearchHit` objects and order in `apps/api/src/content/search.test.ts`; focused TypeScript tests are 42/42.
- Gate source count: the gate sees the core search source and its markdown import, 522 lines of TypeScript/JavaScript (1.6x), because the bridge unit is `packages/core/src/primitives/search.ts`; no relative-import allowlist entry is needed.
- Gate: passed all 15 checks; 13 tracked Rust tests with 32 assertions.
- Typed binary path: `bench/typed-wire-differential.mjs` compares 83 valid corpus cases and rejects truncated input and unpaired surrogates. Complete-path speedup (encoding, wasm call and decoding included) is 0.06x at 0 rows, 0.19x at 1, 0.77x at 20, 0.72x at 100 and 0.80x at 200; the JSON oracle is about 12x slower per call. Evidence: `rust/units/api-message-search/report/typed-wire-differential.json`.
- Focused TypeScript tests: 42/42 passed; API typecheck passed; repository checks 159/159 passed; `git diff --check` clean.
- Activation: none. There is no API Wasm packaging change in this unit, so the crate has no production import and the TypeScript caller remains authoritative.

## Checkpoint review fixes

- Generated shadows import `@rakazo/contracts` and `@rakazo/core`; `scripts/checks/rust-shadow-imports.test.mjs` prevents a regeneration from restoring relative cross-package imports.
- Both bridge manifests resolve the repository root with `../../..`.
- `port.rs` is split into focused modules, each below the 1,000-line limit.
- Lone surrogates use a reversible escape with no finite sentinel capacity; recorded cases cover exhausted old capacity and lone-surrogate trims.
- The parser corpus covers multiline empty emphasis, JavaScript `maxSource` coercion and quoted attributes without separating whitespace.

## Open questions

None. Further questions are raised only when a unit exposes an unreachable proof boundary or a contract change.

## Out of scope

- Astro marketing/docs.
- Development, test, release, and exploratory tooling as product features.
- Silent protocol, auth, ORM, queue, browser-engine, or update-format upgrades.

## Checkpoint reporting

Every checkpoint reports units done, gate output, diff/replay counts, benchmark verdicts, fallback rate, known differences, and remaining work. `rust/PORT_MAP.md` is generated by `rust-anything map --write` and checked against this plan.
