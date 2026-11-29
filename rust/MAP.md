# Rust Migration Map

Updated: 2026-11-29

## Goal

A Rust-owned product runtime that preserves existing behavior and contracts, with the original implementation retained as reference and fallback until every proof gate passes.

## Current state

- Repository: `main` at `0b27f148b2274eb4ebc580923ed1a51f73a15157`.
- Analyzer: 566 units; 240 ready, 188 caution, 3 blocked, 135 keep, 1 parse error.
- Rust crates: four proof crates at `rust/units/contracts-text`, `rust/units/core-message-preview`, `rust/units/api-message-search` and `rust/units/content-crypto`, the Wave 0 transport edge at `rust/edge`, and the Phase 0 health, claims, guarded source-presets, and DB-backed availability service at `rust/api`; no production unit enabled and no traffic routed.
- First approved approach: Rust core plus compatibility islands.
- Current phase: the `rkz1` text AEAD, local space-key wrap formats, and `RKZA\x01` artifact stream are byte- and error-proven against TypeScript through a test-only CLI, but the key ring, Prisma, artifact stores, policy and every caller stay TypeScript and no benchmark exists. API message-search projection is correctness-proven through a typed binary page call; every caller-level measurement is still slower than TypeScript, so the crate stays disabled and the API keeps its current JavaScript build. The Wave 0 API edge is built and conformance-tested behind no traffic path. The Phase 0 health service is built and Node-parity-proven against local PostgreSQL. The topology phase wires the edge to route exact raw `GET`/`HEAD` `/health` and `/ready` to that service in the disposable Compose stack, and the same service owns exact raw `GET`/`HEAD` `/api/v1/integration-claims` with Node's query, dedupe, JSON, and cache header. A guarded Node auth sidecar verifies Better Auth sessions, and the disposable topology now routes exact `POST /rpc/capabilities/sourcePresets` through the edge to the Rust verifier with Node as the only auth authority. The same service now owns exact `POST /rpc/availability/items`: one SQLx transaction under the row-level-security system context derives Node's bypass key, reads the actor's skills, MCP servers, and installs with their availability, and matches `listOwnItems` byte for byte against Node on PostgreSQL 18. It also owns exact `POST /rpc/availability/set`: one transaction runs the membership and visibility reads as the tenant, switches transaction-locally to the system context for Node's advisory locks, name checks, placement writes, secret moves, and plugin cascade, and matches `setAvailability` bytes and rows on PostgreSQL 18. It now also owns exact `POST /rpc/availability/chooseForSpace`: the same tenant-then-system transaction reads the actor's live memberships and every owned item once, then places the requested batch through one shared `place` implementation, so a later conflict rolls back earlier items, and the result matches `chooseForSpace` bytes and rows on PostgreSQL 18. A preview-only Caddy listener now proves the whole edge surface through the two-proxy chain with the API trusting `caddy,edge`, a one-config rollback that recreates only the edge, and an access log with production's redaction classes. Production routing is unchanged.
- Whole-app HTTP recording: pending a reproducible local API/database harness.
- Front door: the Wave 0 Rust edge has an opt-in production overlay but no default production route. The overlay routes only the six exact targets through the edge behind the unchanged production Caddy, falls back to Node when the edge refuses the connection, and has a one-config rollback. The base production stack, `Caddyfile.prod`, TLS, and default traffic are unchanged. The disposable Caddy-fronted preview still proves signup cookies, RPC, SSE, ZIP export, the device socket, health/readiness, claims, presets, and internal denial through Caddy.

## Decision index

- ADR-001 through ADR-020: see `DECISIONS.md`.
- Port rules: see `RULES.md`.
- Domain names: see `GLOSSARY.md`.
- Research: see `research/`.

## Waves and units

### Wave 0: Foundation and characterization

| Unit | State | Notes |
| --- | --- | --- |
| Migration spec, plan, decisions, glossary, rules | done (2026-11-26) | Foundation documents written; first-unit plan is executable. |
| Rust toolchain | done (2026-11-26) | `rust/rust-toolchain.toml` pins Rust 1.100.0; wasm target installed. |
| Rust workspace | scaffolded (2026-11-27) | `rust/edge` is an isolated package with `[workspace]`; a shared workspace is still open. |
| Whole-app behavior corpus | open | Split API, worker, desktop, web, and mobile by process/topology. |
| Rust API edge and fallback | host and Compose proof passed (2026-11-28) | `rust/edge` proxies HTTP/1.1 with raw path/query passthrough, streamed bodies, separate `Set-Cookie` lines, appended `X-Forwarded-For`, a device-upgrade tunnel, `/internal/*` denial, and SIGTERM drain. 99 native tests pass on Windows; 6 Node parity cases pass. A real API/PostgreSQL proof passed signup cookies, RPC, SSE, ZIP export, device WebSocket, revocation, and normalized internal denial through the edge. The topology Compose service has no published port and its full `test:edge-topology` proof passes; Caddy has no route. |
| API health and readiness slice | offline and local-PostgreSQL proven (2026-11-28) | `rust/api` owns only `GET`/`HEAD` `/health` and `/ready` with Node's exact matrix and field order. 68 native tests pass on Windows (69 on Unix, adding SIGTERM). 3 Node parity cases pass against a real Node `healthRoutes` and a disposable PostgreSQL 18. Phase 0 added no Compose, Caddy, deploy, health-check, or edge change; the topology row below covers Phase 1. |
| API health topology | topology-live proven (2026-11-28) | `rust/edge` accepts named upstreams and `on` only for exact raw `GET`/`HEAD` `/health` and `/ready`; everything else stays on Node. The topology Compose stack builds `api-health` and routes only those targets to it. `pnpm test:edge-topology` passed the health, signup, RPC, SSE, ZIP, device, and internal-denial proof, and a separate slice run covered database-unreachable readiness. Production Compose, Caddy, deploy, health checks, and routing are unchanged. |
| Public integration-claims route | topology-live proven (2026-11-28) | `rust/api` owns exact raw `GET`/`HEAD` `/api/v1/integration-claims` in the disposable topology. SQLx runs Node's approved-claim query; a pure dedupe keeps the newest row per truthy claim and skips a null or empty website. The body is exactly `{"claims":[{"slug","website"}]}` with `cache-control: public, max-age=300`; HEAD has no body; a recognised database outage is a sanitized 503 with `Retry-After: 5`, and other failures are a sanitized 500. The edge selects Rust only for the exact raw target, so a query, other method, trailing slash, or encoded path stays Node. |
| Authenticated presets topology | topology-live proven (2026-11-28) | The edge selects Rust only for exact raw `POST /rpc/capabilities/sourcePresets`; Node stays the auth authority through the guarded `/internal/auth/session` sidecar. The topology sets a dedicated synthetic sidecar token on both `api` and `api-health` and the same trusted `WEB_ORIGIN`, and `api-health` waits for Node API health. The proof compares 200 bytes and headers with Node, then proves no-session 401, untrusted-Origin 403, and that GET, OPTIONS, PUT, trailing slash, query, mixed-case, and encoded paths stay on Node. Production Compose, Caddy, deploy, health checks, and routing are unchanged. |
| Caddy-fronted edge preview | preview-live proven (2026-11-28) | A preview-only Compose overlay puts Caddy in front of the edge on its own project and default port 3200, with `TRUSTED_PROXIES=caddy,edge` on the API only. The proof covers exact health/ready, claims, presets 200/401/403, signup cookies, authenticated RPC, SSE, ZIP export compared with a direct Node export, device upgrade/ping/pong/revocation, `/internal/*` denial, and spoofed client identity (ten attempts, one bucket, 429, plus an eleven-attempt direct control that fails under trust-all and a second Caddy client that fails under no-trust). `EDGE_PREVIEW_ROUTES=/etc/rakazo/edge-preview-off.toml` recreates only the edge and sends every route to Node; the Caddy container and images stay unchanged, and the API is restarted after each edge recreate so its 30-second trusted-proxy cache names the new address. Caddy keeps the production access-log redaction classes. Production Compose, Caddy, deploy, health checks, updater, and traffic are unchanged. |
| Opt-in production edge cutover | preview-live proven (2026-11-29) | A production-only overlay (`docker-compose.prod.edge.yml`) adds the Rust `edge` and `api-health` services behind the existing Caddy and swaps only Caddy's Caddyfile for `Caddyfile.edge`. One exact raw-URI matcher sends only six targets to the edge first and retries Node only on a refused connection. `edge-prod.toml` owns the six routes with `/ready` off; `edge-prod-off.toml` is the one-config rollback. `scripts/deploy/edge-production-gate.mjs` and `pnpm test:edge-production` prove ownership, all Node fallback forms, `/internal` denial, stopped-edge fallback, restart, the all-off rollback, and access-log canaries. Caddy uses `dynamic multi` with `a edge 3100` and `a api 3100` refreshed every second, and the proof forces a new edge address for both rollbacks. The base production Compose, `Caddyfile.prod`, TLS, and default traffic are unchanged; the images are published and the overlay still builds from a checkout when absent. |

### Wave 1: Pure leaf units

| Unit | State | Notes |
| --- | --- | --- |
| `packages/contracts/src/text/` | gate passed; performance-held (2026-11-27) | 1,323/1,323 recorded and 2,184/2,184 fresh cases match. Overall 0.16x across wasm; `httpUrl` stays TypeScript-only; not enabled. Revisit with callers. |
| `previewMessageText` plain-preview aggregate | gate passed; performance-held (2026-11-27) | 1,038/1,038 recorded and 1,410/1,410 fresh cases match. `plainTextFromMarkdown` is 1.79x faster, but `previewMessageText` is 0.23x across wasm; not enabled. Next port must batch or include callers. |
| `normalizeBotMessages` preview batch | gate passed; performance-held (2026-11-27) | 1,038/1,038 recorded and 1,410/1,410 fresh cases match through the compact bridge DTO. Caller-level speedup is 1.33x at 1 message, 1.03x at 6, 0.84x at 20 and 0.65x at 100; not enabled. |
| API message-search projection (`packages/core/src/primitives/search.ts`) | gate passed; performance-held (2026-11-27) | 315/315 recorded and 1,161/1,161 fresh cases match, seed `664917055`. The typed binary page call is 0.06x at 0 rows, 0.19x at 1, 0.77x at 20, 0.72x at 100 and 0.80x at 200. Not enabled; no API Wasm packaging change. |
| `packages/logging/src/bounded-event.ts` | kept (2026-11-27) | NO-GO: depends on arbitrary `JSON.stringify`/`JSON.parse`, `toJSON`, getters, proxies, cycles, BigInt, Date, buffers, and lone surrogates; capture cannot record it and the wrapper changes semantics. Keep TypeScript. |
| `packages/i18n/src/cron.ts` | kept (2026-11-27) | NO-GO: Lingui macros need the build transform, the active catalog is global state, `cronLabels` returns functions and preserves object identity for `en`, and no deployable bridge exists for web/mobile. Keep TypeScript. |
| `packages/i18n/src/meeting.ts` | open | Locale and formatting parity. |
| `infra/sandboxes/supervisor/src/readiness.ts` | kept (2026-11-27) | NO-GO for wasm: async HTTP and live Docker readiness, loopback fixture servers, Docker.Container inputs, and long intentional timeouts. Port with the native supervisor in Wave 5. |
| `packages/adapter-kit/src/model-errors.ts` | kept (2026-11-27) | NO-GO for production: behavior depends on Error identity (`instanceof`), stacks, class rank, and `Date.now()`; JSON capture erases it. Keep TypeScript. |
| `packages/core/src/asks/` | kept (2026-11-27) | NO-GO: `separateAskAnswers` returns original block references consumed with `Set.has`, which JSON revive cannot preserve; the predicates are per-block render hot paths and the snapshot helpers receive whole snapshots. Keep TypeScript under ADR-017. |

### Wave 2: Data and crypto compatibility

| Unit | State | Notes |
| --- | --- | --- |
| Content crypto and key wrapping | primitive and artifact proof passed; production boundary TypeScript (2026-11-28) | `rust/units/content-crypto` proves `rkz1` text AES-256-GCM, local space-key wrap, and the `RKZA\x01` artifact stream in both directions against TypeScript with fixed synthetic vectors, tamper and wrong-context cases, and matching public error text. No `$sealed` JSON, blind index, key ring, artifact store, Prisma, caller, or benchmark; not enabled. |
| Blind-index search tokens | kept (2026-11-28) | NO-GO until token/Unicode versioning exists. Node 24.15 uses Unicode 17, Rust 1.100 uses Unicode 18, and stored tokens carry no version marker. See `research/blind-index.md`. |
| Secret store and wrapped environment values | open | Preserve legacy and current formats. |
| Screen capabilities and user-device credentials | open | Exact AAD, nonce, and token rules. |
| Archives and account import/export | kept (2026-11-27) | NO-GO as one crate. Conditional GO only for a narrow N-API account-ZIP container after error-identity, bidirectional corpus, equality policy, and caller benchmark gates; all orchestration and path policy stay TypeScript. See `research/account-zip.md`. |
| RLS, repositories, and PostgreSQL 16/18 | caller-level routes proven (2026-11-28) | `POST /rpc/availability/items` is the first DB-backed Rust route. One SQLx transaction on the shared pool sets only transaction-local `app.*` settings, derives Node's HMAC bypass key from `DATABASE_URL`, and reads the actor's skills, MCP servers, and installs with their availability. `POST /rpc/availability/set` adds the write path: tenant-local reads, system-local advisory locks and writes, Node's name-conflict rules, secret placement, and plugin cascade. `POST /rpc/availability/chooseForSpace` adds the batch path: one transaction, Node's own-item ordering and skip rules, and one shared `place` implementation, so any conflict rolls back the whole batch. Node parity is byte- and row-for-row on PostgreSQL 18, the other user never appears, and a tenant read without the bypass sees less. See `rust/api/src/availability.rs`, `rust/api/src/availability_place.rs`, `rust/api/src/availability_set.rs`, `rust/api/src/availability_choose.rs`, and the checkpoints below. |

### Wave 3: Server foundations

| Unit | State | Notes |
| --- | --- | --- |
| Realtime LISTEN/NOTIFY and SSE | open | Node remains authorization authority initially. |
| Graphile boundary and job semantics | open | Keep Node host until conformance passes. |
| Better Auth/SCIM boundary | open | Keep Node until auth parity passes. |
| Guarded auth session sidecar and presets verifier | topology-live proven (2026-11-28) | Private `POST /internal/auth/session` reuses `requestSession`, the dedicated sidecar token, the shared private-peer guard, `clientUpdateRequired`, `crossSiteCookieRequest`, and renewed-cookie forwarding. It never answers 401. The Rust client forwards only the allowed client headers, never parses a cookie or bearer, and maps every sidecar answer to Node's public envelope. `POST /rpc/capabilities/sourcePresets` is mounted only when `RAKAZO_AUTH_SIDECAR_TOKEN` is configured, and the disposable topology routes only its exact raw POST target through the edge to it. Production routing is unchanged. |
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
| Supervisor, updater, and CLIs | open | Platform and artifact contracts remain exact. Self-update URL/official-repo validation stays TypeScript under ADR-019; only branch, commit, and porcelain are future candidates. |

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

## Content crypto primitive checkpoint

- Crate: `rust/units/content-crypto`; isolated `[workspace]`; edition 2024; `rust-version = "1.100"`; built with Rust 1.100.0.
- Surface: `rkz1` text AES-256-GCM and local space-key wrap under a 32-byte master key. The production boundary remains `packages/db/src/encryption/content-crypto.ts` and `content-keys.ts`; neither file, Prisma, nor any caller changed.
- Native tests: 4 unit tests and 16 integration tests pass. They cover key-id parsing, ASCII/emoji/CJK/combining/NUL round trips, fresh IVs, byte-exact AAD, fixed Node AES-GCM vectors, wrong key id/space/location, tampered IV/ciphertext/tag, short bodies, wrong master key/space/version, authenticated non-32-byte wraps, and absence of key material in error text.
- Cross-language: 9 Node cases pass through the test-only CLI. Node encrypts and Rust decrypts, Rust encrypts and Node decrypts, both wrap directions succeed, and tamper/wrong-context cases return the same public name and message. Rust output is canonical unpadded base64url with the `rkz1:<id>:` header.
- Limits: the Rust decoder is strict about canonical base64url while Node is permissive; authenticated invalid UTF-8 is read lossily to match Node. Artifact streaming is proven in the content artifact checkpoint below; `$sealed` JSON, blind-index tokens, key-ring caching, master-key lookup, and error bridging stay open. There is no caller-level benchmark or performance claim.
- Activation: none. The crate has no production import, bridge, traffic, migration, or database change.

## Content artifact checkpoint

- Crate: `rust/units/content-crypto`, extended with `src/artifact.rs`. Format per `rust/research/content-artifact.md`: `"RKZA" 0x01`, key-id length and bytes, 8-byte nonce prefix, then 65,536-byte AES-256-GCM segments with a `prefix || u32be counter` nonce and AAD of header, space id, file id, and final flag.
- Surface: `is_sealed_artifact`, `artifact_key_id`, `parse_artifact_header`, incremental `Sealer` and `Opener`, and the test-only CLI operations `seal_artifact`, `open_artifact`, and `parse_artifact_head`. The explicit prefix is a test-only seam.
- Native tests: 41 pass (8 unit, 17 artifact integration, 16 existing text/wrap integration). Artifact coverage includes every header prefix length, empty/colon/NUL/multibyte/255-byte ids, invalid UTF-8, bad magic, the eight fixed sizes (0, 1, 31, 65,535, 65,536, 65,537, 131,072, 200,001), one/zero/1-byte/9,973-byte chunks, header and segment boundary splits, exact-multiple empty final segments, wrong key/space/file, tamper, drop, append, reorder, duplicate, cross-file splice, truncation, wrong key id before decrypt, the 255/256-byte limit, both counter limits, and secret-free errors.
- Fixed vectors: full hex for 0 and 1 bytes and all eight SHA-256 values match the research table. The Node oracle recomputes every sealed byte independently with `createCipheriv`.
- Cross-language: `CONTENT_CRYPTO_CLI=<absolute path> node --import=tsx --test packages/db/scripts/content-crypto-cross.test.mjs` passes 16/16 through `content-artifact-cross.test.mjs`, including 19 error-parity cases, the chunking matrix, random-prefix structure, and header helpers both ways.
- Known differences: Node decodes invalid UTF-8 key ids lossily while Rust reports malformed; the sealer's counter limit is a plain `Error` while the opener reports counter exhaustion as authentication like TypeScript; whole-segment splicing within one space/file id/key/prefix is accepted by design, while splicing between files fails because the file id is in the AAD.
- Verification: fmt, clippy with `-D warnings`, locked tests and build, Biome, repository checks, and `git diff --check` are clean. There is no caller-level benchmark or performance claim.
- Activation: none. Every key ring, Prisma, key-store, artifact-store, `AbortSignal`, bridge, packaging, and caller change stays TypeScript.

## API edge checkpoint

- Crate: `rust/edge`; binary `rakazo-edge`; isolated `[workspace]`; edition 2024; `rust-version = "1.97"`; built with Rust 1.100.0.
- Surface: HTTP/1.1 only behind Caddy. No TLS, compression, CORS, JSON parsing, or body buffering.
- Forwarding: one handler preserves the raw method, path, and query and streams both bodies. It strips hop-by-hop headers and `Connection` tokens, keeps `Host` (`set_host(false)`), keeps `Content-Length`, drops `Transfer-Encoding`, appends the TCP peer to `X-Forwarded-For`, and preserves every `Set-Cookie` value separately.
- Denial and tunnel: `/internal/*` returns 404 at the edge after normalizing dot segments and decoding unreserved percent encodings for the check only; the forwarded path stays raw. Only `GET /api/devices/connect` WebSocket upgrades tunnel through a dedicated `hyper::client::conn::http1` connection. Other upgrades return 404; a 401 response keeps `x-rakazo-device-revoked`.
- Shutdown: SIGTERM drops the listener first, stops keep-alive, lets in-flight requests finish, and aborts streams and upgrades at the 30-second grace deadline. Interrupted, aborted, reset, and would-block accepts continue, descriptor exhaustion backs off, and only fatal listener errors stop the loop. JSON logs carry only method, path without query, status, duration, and peer.
- Native tests: 94 pass on Windows (`cargo test --locked`); 95 on Unix, where the SIGTERM process test runs. Coverage includes 20 MiB request bodies, chunked bodies, SSE, NDJSON, and binary first chunks, client abort cancellation, two `Set-Cookie` lines with `Expires`, duplicate and case-preserved headers, spoofed `X-Forwarded-For` chains, 12 KiB cookies with 150 headers, raw paths (`%2F`, `//`, trailing `?`, encoded `..`), `HEAD`/204/304, `Expect: 100-continue`, extension methods, keep-alive reuse, 502 and mid-body truncation, 101/401 upgrade behavior, half-close, wrong-path denial, and shutdown drain.
- Node parity: `EDGE_BIN=<binary> node --test scripts/edge/parity.test.mjs` passes 6/6 cases: two cookies with `Expires`, SSE flush timing, `checkContinue`, upgrade echo, 401 upgrade with the revocation header, and slow headers with abrupt disconnect. Without `EDGE_BIN` the script skips.
- Mechanical checks: `scripts/checks/edge-no-body-buffering.test.mjs` rejects `collect`, `to_bytes`, `aggregate`, `serde_json`, `read_to_end`, `BytesMut`, and `Vec<u8>` in `src/proxy.rs`. Repository checks are 161/161.
- Build and packaging: `cargo fmt --check` and `clippy --all-targets -D warnings` are clean; `cargo build --release --locked` succeeds. The Dockerfile has a named `edge` stage on `rust:1.100-bookworm`; the topology Compose file has an `edge` service with no published port, `read_only`, `cap_drop: ALL`, and `no-new-privileges`. Production Compose and Caddy routing are unchanged.
- Dependency audit: `rust/edge/deny.toml` runs through `cargo-deny` in the `rust-edge` CI job and in the dependency-security workflow. Current warnings only: duplicate `winnow` versions from `toml`, and unused license allowances.
- Known difference: Hyper chooses chunked framing and removes `Content-Length` when a request carries both `Content-Length` and `Transfer-Encoding`; Node rejects the request. The edge never forwards both framings. Track this with the Node/hyper malformed-request risk.
- Topology-preview blocker: the edge has no production traffic path. The disposable Compose proof now passes; the next proof must run with Caddy in front of the edge (or one preview hostname) and verify signup cookies, RPC SSE, ZIP export, and the device socket. Production also needs the edge in `TRUSTED_PROXIES` and a one-config rollback. No traffic may move before that gate.

## Checkpoint review fixes

- Generated shadows import `@rakazo/contracts` and `@rakazo/core`; `scripts/checks/rust-shadow-imports.test.mjs` prevents a regeneration from restoring relative cross-package imports.
- Both bridge manifests resolve the repository root with `../../..`.
- `port.rs` is split into focused modules, each below the 1,000-line limit.
- Lone surrogates use a reversible escape with no finite sentinel capacity; recorded cases cover exhausted old capacity and lone-surrogate trims.
- The parser corpus covers multiline empty emphasis, JavaScript `maxSource` coercion and quoted attributes without separating whitespace.

## API edge checkpoint

- Crate: `rust/edge`; transport-only HTTP/1.1 proxy behind Caddy.
- Offline proof: 94 Rust tests on Windows (95 on Unix), 6 Node parity cases, 2 no-buffering checks, fmt, clippy, and release build clean.
- Live proof: a real API with PostgreSQL 18 ran behind the edge at a real edge origin. Signup returned two `Set-Cookie` lines, cookie RPC succeeded, SSE delivered ten initial signal types and two live preference frames, account export returned a 761-byte ZIP with `no-store`, and the device socket upgraded to 101 with a ping/pong and a 401 `session-ended` after sign-out.
- Internal denial: `/internal/health` and `/%69nternal/health` returned 404 through the edge while the direct API returned 200.
- Evidence: `rust/edge/report/topology-proof.json`.
- Remaining gate: production still needs the edge in `TRUSTED_PROXIES` and a one-config rollback. The Compose `test:edge-topology` gate passed on 2026-11-28.

## API health checkpoint

- Crate: `rust/api`; binary `rakazo-api-health`; isolated `[workspace]`; edition 2024; `rust-version = "1.97"`; built and checked with Rust 1.100.0.
- Surface: exactly `GET`/`HEAD` `/health` and `/ready`; every other method or path is 404. `/health` is `200 {"ok":true}` and never reads the database or calls Node. `/ready` emits `ok`, `degraded`, `database` in that order and returns 200/503 in Node's matrix.
- Probes: PostgreSQL uses a lazy SQLx pool, a transaction with `SET LOCAL statement_timeout = 1500` and `SELECT 1`, and a 1500ms deadline. Concurrent readiness requests share one in-flight probe without holding the mutex across an await. `degraded` is read from Node's `GET /internal/health` with no forwarding headers and a 500ms budget; failure, timeout, non-200, or malformed JSON means degraded.
- Native tests: 26 pass on Windows (27 on Unix, adding a real SIGTERM process test). Coverage includes every readiness matrix row, exact field order and body bytes, HEAD parity, unknown methods and paths, `/health` during an unreachable database, lazy first use, probe failure and timeout, coalesced concurrent probes, no forwarding headers, degraded failure modes, `--check`, and secret-free errors.
- Real PostgreSQL: the probe transaction succeeds against a disposable PostgreSQL 18 container on `127.0.0.1:55439`; a silent server and a closed port both report unreachable within the deadline.
- Node parity: `HEALTH_PARITY=1 DATABASE_URL=<local> node --import=tsx --test apps/api/scripts/health-parity.test.mjs` passes 3/3 against the real Node `healthRoutes`. It compares healthy, degraded, database-unreachable, and combined readiness, plus HEAD, query strings, and unknown paths. Without `HEALTH_PARITY=1` and a local `DATABASE_URL`, all three cases skip with a clear reason; the script also skips a non-local database host.
- CI: `rust-api` runs fmt, clippy with `-D warnings`, locked tests, a locked release build, and a `--check` smoke in both test-suite workflows. It needs no PostgreSQL service. Repository checks pass.
- Remaining Phase 1 gates: a Caddy health handler before the API, production startup ordering, a one-config rollback, and a topology proof through Caddy. The app image stage, `api-health` Compose service, exact edge routing, and the disposable Compose proof are done.
- Remaining Phase 2 gates: production `/health` only after a deploy gate checks both Rust `/health` and Node `POST /rpc/health`, and only with external monitors moved or explicitly accepting Rust-only liveness. `/ready` stays blocked until per-replica readiness or a global degraded decision exists; delegating `degraded` to Node makes this service non-per-replica.
- Activation: none. Production Compose, Caddy, deploy scripts, container health checks, and edge routing are unchanged.

## API health topology checkpoint

- Edge config: `rust/edge` accepts an optional `[upstreams]` table of named HTTP upstreams and route values as either a mode string or `{ mode = "on", upstream = "name" }`. `node` is reserved for `RAKAZO_EDGE_UPSTREAM` and must name the same authority.
- Routing: only an exact raw method plus path-and-query target can leave Node. `GET`/`HEAD` `/health` and `/ready` are the only accepted `on` routes; `HEAD` uses a `GET` route when no `HEAD` route exists. A query string, trailing slash, encoded path, uppercase path, other method, wildcard, `/internal*`, unknown upstream, duplicate route, `off` route with an upstream, and `shadow`/`canary` all fail configuration. `off` remains the default and never selects an upstream.
- Forwarding: the selected upstream only changes the absolute URI authority and the default `Host`; raw path/query, streamed bodies, headers, cookies, appended `X-Forwarded-For`, upgrades, and `/internal/*` denial keep their existing behavior.
- Images: `infra/compose/Dockerfile` has `api-health-build` on the pinned `rust:1.100-bookworm` digest and `api-health` on the pinned `debian:bookworm-slim` digest, running as `65532:65532` with `EXPOSE 3110`.
- Topology: `docker-compose.topology.yml` has an `api-health-image` marker, an `api-health` service with no published port and a `/health` healthcheck, and an `edge` service that mounts `infra/compose/edge-topology.toml` read-only and depends on `api-health`.
- Tests: 94 edge tests pass on Windows across unit, config CLI, headers, routes, the new exact-routing suite, shutdown, streaming, and upgrades; the Unix-only SIGTERM case was not run here. `rust/api` still passes 26 tests on Windows. Testkit typecheck passes.
- Live slice proof: the built `api-health` and `edge` images ran on a Docker network with a synthetic Node API and PostgreSQL 18. Through the edge, `GET`/`HEAD` `/health` and `/ready` returned the Rust bodies (`200` healthy), `/ready` returned `503 {"ok":false,"degraded":false,"database":"unreachable"}` after PostgreSQL stopped while `/health` stayed 200, `/health?x=1` and `/api/*` still reached Node, and `/internal/*` stayed 404. The Node CORS header was absent on the exact Rust targets and present on the Node fallback.
- Full Compose gate: `pnpm test:edge-topology` passed on 2026-11-28. The proof reported `ok` for exact health and readiness, the Node query fallback, the Node-only route fallback, signup cookies, RPC, SSE, ZIP export, device upgrade and revocation, and `/internal/*` denial. Evidence is `rust/edge/report/topology-proof.json`.
- Not changed: production Compose, Caddy, deploy gates, container health checks, the updater, and preview/Kubernetes readiness.

## Public integration-claims checkpoint

- Surface: `rust/api` adds `src/claims.rs` and owns exactly `GET`/`HEAD` `/api/v1/integration-claims`; `/health` and `/ready` keep their prior behavior, and every other method or path is 404.
- Query: SQLx runs `SELECT claim, website FROM plugin_submissions WHERE status = 'approved' AND claim IS NOT NULL ORDER BY "reviewedAt" DESC` against the existing lazy pool. `dedupe_claims` keeps the first row per truthy claim and skips a null or empty website, matching Node's `!row.claim || !row.website || claimed.has(row.claim)`.
- Response: exact `{"claims":[{"slug","website"}]}` field order, `content-type: application/json`, and `cache-control: public, max-age=300`. HEAD returns the same status and headers with no body. A recognised database outage returns `503 Service Unavailable` with `text/plain; charset=UTF-8` and `Retry-After: 5`; other loader failures return `500 Internal Server Error` with the same content type, and neither exposes SQL, connection text, or driver detail.
- Tests: 40 `rust/api` tests pass on Windows (9 unit, 3 bin, and 28 integration: 6 claims route, 8 config, 11 health HTTP, 3 PostgreSQL). The pure dedupe cases cover empty, one, duplicate, null/empty claim, null/empty website, and order; the outage classifier covers every recognised PostgreSQL code plus pool and I/O failures, and route tests pin both exact error responses. Edge tests are 97 on Windows, including exact claims routing and every rejected variant (POST, OPTIONS, uppercase, trailing slash, encoded dash, encoded dot, query, wildcard, confirm path).
- PostgreSQL parity: `apps/api/scripts/claims-parity.test.mjs` seeds synthetic rows into a disposable migrated PostgreSQL 18 database, compares Node's real `approvedIntegrationClaims` output with the Rust service byte for byte (including null-`reviewedAt` ordering, empty website, empty claim, and a duplicate), then removes only the seeded ids. It passed against local PostgreSQL 18 in this run.
- Topology: `infra/compose/edge-topology.toml` adds only `"GET /api/v1/integration-claims" = { mode = "on", upstream = "health" }`; the testkit seeds the five synthetic cases in one `psql --single-transaction` insert; `scripts/edge/topology-proof.mjs` compares direct Node and edge GET, checks one claim/`topology-claims`/new website/cache/content-type/field order/HEAD, and proves POST, an encoded path, and a query still reach Node through its CORS header and identical body.
- Not changed: production Compose, Caddy, deploy scripts, the updater, container health checks, auth, encryption, and every write path.

## Auth sidecar checkpoint

- Surface: `apps/api/src/auth/auth-sidecar.ts` adds the private `/internal/auth/session` path; POST is the endpoint and every other method enters the same guard and gets the same empty 404. Rust sends only the client's cookie, authorization, origin, `x-rakazo-space-id`, `x-rakazo-client-build`, `content-length: 0`, and the dedicated `x-rakazo-sidecar-token`; there is no body or forwarding header.
- Guard order: POST, empty body, constant-time token, private peer with no forwarding or `sec-fetch-*` header. Any failure is an empty 404. Then an outdated client build is 426, a cross-site cookie is 403, and `requestSession(c.req.raw)` answers `{"actor":{...},"sessionId":"..."}` or `{"actor":null}`. Other failures reach the sidecar error handler: a recognised database outage is `503 {"refusal":"outage"}` with `Retry-After: 5`, anything else is `500 {"refusal":"error"}`. It never answers 401.
- Secret and mount: `resolveAuthSidecarToken` requires a dedicated token of at least 32 characters outside local tests and rejects reuse of `BETTER_AUTH_SECRET`, `ENCRYPTION_KEY`, `SANDBOX_SUPERVISOR_TOKEN`, `SCREEN_PROXY_SECRET`, and `RAKAZO_UPDATER_TOKEN`. `authSidecarToken` mounts the route only when set; local development and tests use the placeholder, production without configuration leaves it off. The token is never logged or returned.
- Shared peer rule: `apps/api/src/http/private-peer.ts` now backs both `/internal/health` and the sidecar. It allows an in-process request and private peers, unmaps IPv4-mapped addresses, and refuses public peers, `forwarded`, `x-forwarded-*`, `x-real-ip`, and `sec-fetch-*`.
- Tests: the focused Node suite passes 30 tests across the sidecar unit, sidecar PostgreSQL, session-renewal, and raw-route files; the sidecar PostgreSQL and raw-route suites were rerun after the all-method guard fix against a disposable PostgreSQL 18 database with all 333 migrations. Separate suites pass for the private-peer helper, health routes, environment loading, the secrets guard, and the Compose environment allowlist. `pnpm checks` passes 164/164, including the check that scans every Caddyfile for an uncommented `/internal` path token and pins the Rust edge's pre-routing denial.
- Not changed: no Rust code, edge route, topology/Compose wiring, Caddy route, deploy gate, container health check, traffic path, or vendor-specific auth. The Compose environment intentionally does not pass the token in this phase.
- Next gates: the Rust verifier and `POST /rpc/capabilities/sourcePresets`, then a topology proof through the edge, then a preview with metrics and a one-config rollback. Production waits for the edge production gate.

## Rust auth verifier and source-presets checkpoint

- Surface: `rust/api/src/auth.rs` implements the guarded Node session client. It sends only `cookie`, `authorization`, `origin`, `x-rakazo-space-id`, `x-rakazo-client-build`, `content-type: application/json`, `content-length: 0`, and `x-rakazo-sidecar-token`; it never sends a body, `forwarded`, `x-forwarded-*`, `x-real-ip`, `host`, `sec-fetch-*`, or other client headers. The reqwest client uses `.no_proxy()`, no redirects, a 3-second deadline, and a 64 KiB response cap. Rust never parses a cookie, decodes a bearer, reads an auth table, or decides identity.
- Mapping: sidecar `200` actor serves, `200` null is Node's 401 envelope, `403` and `426` relay Node's bodies, `404`/`401`/other `5xx` are a 503 with `Retry-After: 5`, `500` is Node's 500 envelope, and malformed, oversized, timed-out, or refused calls are 503. Every response preserves the sidecar's `set-cookie` order, `x-rakazo-build`, CORS, and `cache-control: no-store`. CORS accepts the configured web origin through Node's normalized form (default port, host case, and path) and its loopback twins.
- Route: `rust/api/src/presets.rs` owns exactly `POST /rpc/capabilities/sourcePresets` (and oRPC's trailing-slash form). It has no input and returns Node's exact `{"json":[MCP_SOURCE_PRESETS]}` field order and bytes. Node's 401, 403, 413, 426, and 500 envelopes are pinned; a sidecar/session 503 is Hono's `text/plain; charset=UTF-8` `Service Unavailable` with `Retry-After: 5`. An oversized signed-in body is 413, an oversized signed-out body is still 401, and every other method or path is 404. The route mounts only when `RAKAZO_AUTH_SIDECAR_TOKEN` is set.
- Config: `RAKAZO_AUTH_SIDECAR_TOKEN` must be at least 32 JS string units and is redacted in `Debug` and errors. `WEB_ORIGIN` defaults to Node's local origin and `MAX_UPLOAD_SIZE_MB` defaults to 10; the latter derives Node's signed-in RPC body ceiling and exact 413 label. `--check` validates the enabled route and builds its client without binding or connecting.
- Tests: 68 `rust/api` tests pass on Windows (13 unit, 3 bin, 18 auth/presets, 6 claims, 13 config, 12 health HTTP, 3 PostgreSQL probe cases). The auth/presets suite covers the header allowlist, actor/null and every status mapping, malformed and oversized replies, timeout and refusal, multiple `set-cookie` order, exact success bytes, 401/403/413/426/500 envelopes, Hono's text 503 for sidecar outages, CORS, unknown paths and methods, and token redaction, all against a local stub sidecar with no PostgreSQL.
- Node parity: `node --import=tsx --test apps/api/scripts/auth-presets-parity.test.mjs` starts a stub sidecar and the release binary, compares the success body with Node's real `capabilities.sourcePresets` envelope and the pinned fixture, and checks the refusal bodies and preserved headers. It passes without PostgreSQL.
- Not changed: no production Compose, Caddy route, deploy gate, container health check, Node auth code, production traffic, or vendor-specific auth. The disposable topology wiring is in the next checkpoint.

## Authenticated presets topology checkpoint

- Edge route: only exact raw `POST /rpc/capabilities/sourcePresets` selects `api-health`. `GET`, `HEAD`, `OPTIONS`, `PUT`, `PATCH`, `DELETE`, a trailing slash, a query, a mixed-case path, an encoded path, a dot-segment form, a wildcard, and every other path stay on Node. Node parity showed oRPC serves the trailing-slash and query forms itself, so the edge leaves both to Node.
- Topology: `docker-compose.topology.yml` defines shared settings in a top-level `x-app-environment` anchor and sets a dedicated synthetic `RAKAZO_AUTH_SIDECAR_TOKEN` only on `api` and `api-health`; `worker` aliases the anchor without the token, and a compose regression test pins that scope. `RAKAZO_API_INTERNAL_URL` stays at `http://api:3100`, and `api-health` gets the same trusted `WEB_ORIGIN`. `api-health` already depends on Node API health. Production Compose, Caddy, deploy, health checks, and the updater are unchanged.
- Proof: after signup, `scripts/edge/topology-presets.mjs` compares the exact 200 body with Node byte for byte, checks content type, no-store, CORS, credentials, the build header, and renewal-cookie names, then proves Node's exact 401 without a session, Node's exact 403 for an untrusted Origin, and Node ownership of every non-matching form. Every fallback requires Node's `access-control-expose-headers: x-rakazo-build,x-voice-id`, so a misrouted trailing-slash or query form fails. The positive Rust marker is the expose-header difference (`x-rakazo-build` versus Node's `x-rakazo-build,x-voice-id`).
- Harness: the testkit's `/internal/health` readiness poll and the proof's direct internal-health check use `node:http`, not `fetch`, because Node's `fetch` sends `sec-fetch-mode: cors` and the intentional private-peer guard refuses browser-shaped requests. No product health route or guard changed.
- Results: `pnpm test:edge-topology --skip-build` passed on 2026-11-28. The proof reported `ok`, with the presets `200` byte-equal to Node, `401` without a session, `403` for an untrusted Origin, and Node ownership for GET, OPTIONS, PUT, trailing slash, query, mixed-case, and encoded paths. Every prior health, claims, signup, RPC, SSE, export, device, and internal-denial step still passed.
- Live outage: the Compose proof never stops Node; `rust/api/tests/auth_presets.rs` covers the unreachable, malformed, 500, and 503 mapping with `Retry-After: 5`.

## Caddy-fronted edge preview checkpoint

- Stack: `infra/compose/docker-compose.edge-preview.yml` applies on top of `docker-compose.topology.yml`; the base topology file is unchanged. `infra/compose/Caddyfile.preview` listens on `:8080` inside the stack and proxies every request to `edge:3100` with `flush_interval -1` and default upgrade handling. The preview has its own Compose project and publishes `127.0.0.1:${EDGE_PREVIEW_PORT:-3200}` only.
- Proxy trust: the preview override sets `BETTER_AUTH_URL` and `WEB_ORIGIN` to the published preview origin, and sets `TRUSTED_PROXIES=caddy,edge` on the API only. The edge appends Caddy's peer to `X-Forwarded-For`; Caddy replaces any client-sent `X-Forwarded-For` with the address it saw, so a spoofed chain cannot create a client identity.
- Client identity: ten failed sign-ins through Caddy, each with a different spoofed `X-Forwarded-For`, shared one rate-limit bucket; the eleventh was `429` with `X-Retry-After`. Eleven direct requests to the API loopback, each with a different spoofed hop, also shared one bucket (ten `401`, then `429`), which fails under trust-all; a second Caddy client from the API container stayed `401` after the proof bucket was exhausted, which fails if the API trusts no forwarded hop. The harness restarts the API after Caddy and the edge are up and after each edge recreate so the 30-second trusted-proxy hostname cache resolves the current `caddy`/`edge` addresses; a production rollback that changes the edge address needs that refresh window or an API restart. The disposable `rateLimit` table is cleared between proof phases because Compose gives sequential one-off containers the same address; each phase nevertheless proves ten allowed attempts and the eleventh blocked.
- Access log: `Caddyfile.preview` copies production's redaction filters (Authorization, Proxy-Authorization, Cookie, Referer, Set-Cookie, Location, and token-bearing URIs). The proof sends unique synthetic canaries in each channel; none appeared anywhere in the Caddy log, no access line kept a redacted header key, and the export token appeared as `token=REDACTED`.
- Rollback: `infra/compose/edge-preview-off.toml` keeps the same `[upstreams]` and sets every route `off`. `EDGE_PREVIEW_ROUTES` selects the file when Compose recreates only the edge. Caddy's dynamic `edge` upstream is configured with `refresh 1s`, so Caddy and the images stay untouched; the proof observed successful requests after the edge address changed. The gate captures the edge address before and after each recreate and holds the old address with a temporary container when Docker would reuse it, so both addresses actually change. The Caddy container ID and edge image ID stay unchanged while the edge container ID and address change; the API is restarted after each recreate so its trusted-proxy cache names the new address. No image rebuild or Caddy rewrite is needed.
- Results: `pnpm test:edge-preview --skip-build` passed on 2026-11-28. Live routes: `/health` `{"ok":true}` and `/ready` `{"ok":true,"degraded":false}` from Rust with no Node CORS, claims byte-equal to Node with `cache-control: public, max-age=300`, presets `200` byte-equal with `401`/`403`, signup with `better-auth.session_token` (HttpOnly, `/`, Lax) and `rakazo_last_sign_in` (`/`, Lax, not HttpOnly), authenticated `me` with local-only email and ID checks, SSE with ten initial signal types and two live frames, a ZIP whose entry count and payloads match a direct Node export, device upgrade `101`, ping/pong, and 401 `session-ended` revocation, and `/internal/*` 404 from Caddy. Rollback: `/health`, `/ready`, claims, and presets all reported Node ownership and still succeeded. Restore: quick scope reported Rust ownership again.
- Existing gate: `pnpm test:edge-topology --skip-build` still passes unchanged after the shared proof-helper extraction.
- Harness: `pnpm test:edge-preview` builds only stale images by default, brings up base plus preview, runs the proof in a one-off API container on the Compose network (`node:http` for the private-peer `/internal/health` check), and always tears down its stack, volumes, and managed computers.
- Evidence: `rust/edge/report/edge-preview-proof.json`.
- Not changed: production Compose, `Caddyfile.prod`, deploy scripts, container health checks, the updater, and every production traffic path. Caddy and the edge remain conventional public images; no vendor-specific code is added.

## Opt-in production edge cutover checkpoint

- Caddy: `infra/compose/Caddyfile.edge` copies the production site block, TLS, security headers, access-log redaction, compression, `import api`, and web fallback, and adds one `@rust` CEL expression matcher over the raw `{uri}`. Only the six exact raw targets match; a query, trailing slash, encoded character, dot segment, or mixed case stays Node or web. `/ready` stays on web as today. `handle @rust` precedes `handle @api` and proxies through `dynamic multi { a edge 3100; a api 3100 }` refreshed every second, `lb_policy first`, `lb_retries 2`, `lb_try_duration 5s`, and `fail_duration 2s`; a refused edge connection retries Node, while a live edge's 5xx is authoritative.
- Routes: `infra/compose/edge-prod.toml` sets the six exact routes on and `/ready` off; `infra/compose/edge-prod-off.toml` sets every route off for the one-config rollback.
- Overlay: `infra/compose/docker-compose.prod.edge.yml` adds `api-health` and `edge` read-only, cap_drop ALL, no-new-privileges, user 65532, no published port, and depends on API health. It sets the sidecar token and `TRUSTED_PROXIES=caddy,edge` on `api`, and replaces only Caddy's mounted Caddyfile with `Caddyfile.edge` using `volumes: !override` (Compose 2.24.4+). Caddy's entrypoint guard refuses to start when `CADDYFILE_PATH` is set and `EDGE_CADDYFILE_PATH` is not. The base production files are unchanged. A release publishes the images under `ghcr.io/kb01111/rakazo/...`; the legacy `ghcr.io/elie222/rakazo/...` mirror remains for installs made before the move. The overlay defaults to the published names and still builds both when the image is absent.
- Deploy gate: `scripts/deploy/edge-production-gate.mjs` compares public Caddy with direct Node for status, body bytes, content type, cache, CORS, and the Rust marker on every exact target and Node fallback form. It also covers no-session 401s, untrusted-Origin 403s, `/internal/*` with an API-shaped request, and `EDGE_GATE_EXPECT=node` for the stopped edge. It prints a table and a public-safe JSON summary.
- Preview proof: `pnpm test:edge-production` (testkit `edge-production.ts`) applies `docker-compose.edge-production-preview.yml` on the topology stack, with `caddy-edge` on `Caddyfile.edge`, `RAKAZO_HOST=:8080`, and port 3201. It runs the gate in Rust mode, checks access-log canaries, stops the edge and runs the gate in Node mode, starts it again, then recreates it at a forced different address with the all-off table and again with the live table. The all-off gate may use the edge or Caddy's dial fallback; the live restore must return Rust through the new address. It records the addresses, writes `rust/edge/report/edge-production-proof.json`, and always tears down.
- Checks: `scripts/checks/edge-production-config.test.mjs` pins the matcher, route tables, overlay hardening, and preview listener; `pnpm checks` still rejects any Caddyfile `/internal` token.
- Verification: `cargo fmt --check`, clippy with `-D warnings`, and locked tests pass for `rust/edge` (102 tests) and `rust/api` (133 tests). Both real-PostgreSQL suites prove the batch waits on `plugin:<userId>`; the choose parity script remains byte- and row-equal. `pnpm test:edge-production` rebuilt the images and passed the 35-row Rust, stopped-edge Node, forced-address all-off, and forced-address restored gates; the `--report` run recorded both address changes (`172.18.0.8` → `172.18.0.10` → `172.18.0.11`), kept Caddy and the edge image unchanged, and passed the access-log canaries. `pnpm test:edge-topology --skip-build` and `pnpm test:edge-preview --skip-build` pass unchanged. `pnpm checks` passes 172/172 on Linux (the POSIX-shell guard case skips on Windows); the publish-workflow test covers the per-image scan tags and Rust PR paths, and the edge config test covers the fail-closed Caddy guard. `caddy validate`/`adapt`, `docker compose config`, `node --check`, the testkit typecheck, and `git diff --check` are clean.
- Not changed: the base production Compose, `Caddyfile.prod`, TLS, the updater, container health checks, Node authentication, and every default traffic path.

## DB-backed availability-items checkpoint

- Surface: `rust/api/src/availability.rs` owns exactly `POST /rpc/availability/items`. It answers Node's `{"json":[...]}` in `kind,id,name,availability` order, with installs, then MCP servers, then skills, each name-ordered by the database. `spaceIds` is the home space followed by the `availableIn` rows in the database's order, dropping only entries equal to the home space.
- Auth: the route mounts only when `RAKAZO_AUTH_SIDECAR_TOKEN` is set and reuses the guarded sidecar client, its exact header allowlist, refusal mapping, build header, renewal cookies, CORS, no-store, and 413 ceiling. Rust parses only the actor's `userId`.
- RLS: one transaction on the existing SQLx pool sets `app.space_id`, `app.user_id`, `app.rls_bypass`, `app.rls_bypass_key`, and `app.vault_access_version` with `set_config(..., true)`. The key is lowercase hex `HMAC-SHA256(runtime_password, "rakazo rls bypass")` derived with Node's exact `credentials` behavior (query parameter over userinfo, percent decoding, `encodeURI` rescue of malformed escapes, `%25` unwrapped only before two decimal digits). It lives only in the route's loader and is never logged or returned. Every query still filters by the actor's `userId`. The deferred key-required migration is applied on the disposable database, so parity only passes when the derived key matches Node's digest.
- Database outage: captured through Node's real Hono route as `503 {"json":{"defined":false,"code":"SERVICE_UNAVAILABLE","status":503,"message":"Service Unavailable"}}` with `cache-control: no-store` and `Retry-After: 5`; a sidecar/session outage is Hono's `text/plain; charset=UTF-8` 503 `Service Unavailable` with `Retry-After: 5`; other failures are a sanitized 500. Neither can carry SQL, connection text, or driver detail.
- Tests: `rust/api` now has 18 unit, 3 bin, 18 auth/presets, 18 availability HTTP, 6 claims, 13 config, 12 health HTTP, 3 probe, and 1 real-PostgreSQL settings-leak case. `rust/edge` accepts only the exact raw POST and rejects every other form.
- Node parity: `node --import=tsx --test apps/api/scripts/availability-parity.test.mjs` passed against a disposable PostgreSQL 18 database with all 333 migrations. It seeded two users, three spaces, all three item kinds, `allSpaces`, multiple `availableIn` rows including a duplicate home entry, an empty name, a builtin skill, an unlisted install kind, and another user's rows; Node's `listOwnItems` JSON matched the Rust route byte for byte, the empty user was `{"json":[]}`, the other user never appeared, the tenant read hid the skill homed elsewhere, and the captured Node handler and session outage responses matched the Rust 503 bodies, content types, and `Retry-After: 5`.
- Topology: `infra/compose/edge-topology.toml` adds only `"POST /rpc/availability/items" = { mode = "on", upstream = "health" }`. The proof creates a second space, seeds a plugin install and a user skill with a system-context SQL transaction, compares direct Node and edge bytes, asserts the items and availability, signs up a second user for isolation, and proves 401, 403, and Node ownership of GET, OPTIONS, PUT, trailing slash, query, encoded, and mixed-case forms through Node's `x-voice-id` expose marker.
- Results: `pnpm test:edge-topology` passed on 2026-11-28 with `"ok": true`. The availability step reported a 200 byte-equal body, the seeded install with `spaceIds` home plus the second space and the skill with `allSpaces`, the second user isolated, 401 without a session, 403 for an untrusted Origin, and every fallback still on Node. Every prior health, claims, presets, signup, RPC, SSE, export, device, and `/internal` denial step still passed.
- Evidence: `pnpm test:edge-topology --skip-build --report rust/edge/report/topology-proof.json` writes the proof JSON to a tracked artifact. It records statuses, booleans, labels, and timing only, with no emails, user IDs, space IDs, item IDs, cookie values or names, tokens, or response bodies. `--report` creates the parent directory and leaves the default stdout behavior unchanged.
- Not changed: production Compose, Caddy, deploy scripts, container health checks, the updater, Node auth code, and every production traffic path.

## DB-backed availability-set checkpoint

- Surface: `rust/api/src/availability_set.rs` owns exactly `POST /rpc/availability/set`. It answers Node's `{"json":{"allSpaces","spaceIds"}}` and rejects invalid input with the captured oRPC validation envelope, including the duplicated object issue for a non-object input.
- Transaction: tenant-local settings for the live-membership check and the one visible item, then system-local settings (empty space/user, bypass on, derived key, vault version 1) for the owner's advisory locks, name checks, writes, secret moves, and plugin cascade. No session-level setting.
- Locks and names: `pg_advisory_xact_lock(hashtextextended($1, 0))` with `plugin:<userId>`, `names:skill:<userId>`, and `names:mcpServer:<userId>`. Skill names conflict through `ILIKE` with the raw name (Prisma's insensitive mode, so `_`, `%`, and `\` stay patterns); MCP slugs conflict exactly; only an overlapping availability conflicts.
- Placement: deduplicated requested spaces, Node's home rule, `[home, ...requested without home]`, the item's home and `allSpaces`, replaced availability rows, account-scope secret when the item reaches more than one space, and each plugin child skill/server placed and its secret moved. Agent skills and MCP servers update `updatedAt`, as Prisma's update does.
- Refusals: captured `NOT_FOUND` and two `CONFLICT` envelopes; a handler database outage is Node's oRPC JSON 503 with `Retry-After: 5`, a sidecar/session outage is Hono's plain-text 503 with `Retry-After: 5`, and other failures are a sanitized 500. The route mounts only when `RAKAZO_AUTH_SIDECAR_TOKEN` is set. Skill names use `ILIKE` with the raw name, matching Prisma's insensitive mode.
- Tests: `rust/api` has 25 unit, 3 bin, 18 auth/presets, 18 availability HTTP, 11 availability-set HTTP, 6 claims, 13 config, 12 health HTTP, 3 probe, 1 availability settings-leak, and 2 real-PostgreSQL availability-set cases (settings leak plus the exact `names:skill` and `plugin` advisory locks held by another connection). `rust/edge` has 101 tests on Windows including the exact new POST and every rejected variant.
- Node parity: `node --import=tsx --test apps/api/scripts/availability-set-parity.test.mjs` passed on disposable PostgreSQL 18. It seeded two users per case, three owner spaces, all three kinds, availability rows, secrets, and plugin children; ran Node's real oRPC handler and `setAvailability` on one fresh state and the Rust binary on an identical second state; compared the bytes and every affected row in `agent_skills`, `mcp_servers`, `capability_installs`, the three availability tables, and `secrets`. Cases cover home moves, the actor-space home branch with duplicated and reordered ids, adding a space, `allSpaces`, removing the home space, no-op, overlapping and non-overlapping names, case-insensitive skill names, `_`, `%`, and `\` patterns, exact and non-exact MCP slugs plus an exact non-overlapping slug, plugin child-skill and child-server conflicts, the plugin cascade, secret scope moves both ways, a non-member space, an invisible item, and another user's item. It also compares oRPC's missing, empty, mixed-case, and `application/json-patch+json` content types. Error cases prove no row changed; Node's validation and real Hono handler/session outage responses match status, content type, body, and `Retry-After`.
- Topology: `infra/compose/edge-topology.toml` adds only `"POST /rpc/availability/set"`. The proof resets the seeded items and adds a child skill, a child server with its secret, and two case-insensitive same-named skills. Rust writes the install, Node reads it and the child rows; Node writes it back, Rust reads it; Rust moves the skill's home and adds an availability row, Node reads both; Node writes it back, Rust reads it. A name conflict and a real non-member space match Node's exact bytes and leave every row unchanged; 401/403 and every fallback form are proven with Node's `x-voice-id` marker. `pnpm test:edge-topology` passed on 2026-11-28 with `"ok": true`, and `--skip-build --report rust/edge/report/topology-proof.json` wrote the artifact with statuses, booleans, and labels only.
- CI: both copies of `test-suites.yml` run `rust-api-postgres` on pull requests and main. It starts the service Postgres, migrates with `CI_POSTGRES_URL` as the owner and provisions a runtime login, builds the release binary, runs the presets and availability parity scripts, and runs `availability_set_postgres` with `RAKAZO_API_TEST_DATABASE_URL`. It does not run the manual topology gate.
- Not changed: production Compose, Caddy, deploy scripts, container health checks, the updater, Node auth code, and every production traffic path.

## DB-backed availability-choose checkpoint

- Surface: `rust/api/src/availability_choose.rs` owns exactly `POST /rpc/availability/chooseForSpace`. It answers Node's exact `{"json":{"ok":true}}`, reuses the sidecar verifier, the shared `rpc` decorator and body ceiling, the SQLx pool, and the derived bypass key, and parses only the actor's `userId` and `spaceId`.
- Input: Node's oRPC decoder is shared with the set route in `rust/api/src/rpc.rs`. Validation matches the contract exactly: `spaceId` is a non-empty string, `items` is an array of `{kind,id}` objects, and the array is capped at 500. Zod checks the maximum before parsing entries, so 501 entries report only `too_big`; a non-object input reports one `expected object` issue, unlike the set route's intersection. Duplicate items are accepted and deduplicated by the chosen set.
- One transaction: tenant-local settings for `assertOwnSpaces` on the target and Node's live-membership read (`space_members` joined to non-deleting `spaces`, no sort), then system-local settings for `ownItems` and every placement. `ownItems` is one shared read with the items route; the row now also carries its slug and secret. No setting is session-level.
- Behavior: matches `chooseForSpace`. Items are processed in Node's order (installs, MCP servers, skills, each by name). `here` is `allSpaces` or membership in the target; `want` is the requested set. A no-op is skipped. A wanted item gains the target; an unwanted item keeps its other spaces, or moves to the actor's other spaces when it was available everywhere; an item left only here is skipped rather than removed. The shared `place` in `rust/api/src/availability_place.rs` performs advisory name locks, the conflict checks, the home rule, availability rows, secret scope, and the plugin cascade. Any refusal rolls back every item.
- Refusals: captured `NOT_FOUND` and the two `CONFLICT` envelopes, the oRPC JSON 503 with `Retry-After: 5` for a handler database outage, Hono's plain-text 503 with `Retry-After: 5` for a sidecar/session outage, and a sanitized 500. The route mounts only when `RAKAZO_AUTH_SIDECAR_TOKEN` is set.
- Locking: both Node's `chooseForSpace` and the Rust batch route take `plugin:<userId>` at the start of the transaction, before membership or item reads, matching `setAvailability`. A Node real-PostgreSQL test and a Rust real-PostgreSQL test hold the same lock in a competing transaction and prove the batch waits; the choose parity script remains byte- and row-equal.
- Tests: `rust/api` has 30 unit, 3 bin, 18 auth/presets, 18 availability HTTP, 12 availability-set HTTP, 12 availability-choose HTTP, 6 claims, 13 config, 12 health HTTP, 3 probe, 1 availability settings-leak, 2 availability-set PostgreSQL, and 3 availability-choose PostgreSQL cases. The choose HTTP suite pins the success bytes and headers, the captured validation cases (including the 501 `too_big` and the single missing-envelope issue), NOT_FOUND and both conflicts, both outage paths, every shared refusal, the signed-in 413 ceiling, the exact path/method boundary, the token non-echo, and that one request is one batch placement. The PostgreSQL cases prove a reused connection keeps no `app.*` setting, that a later skill conflict rolls back an install placed earlier in the same batch (including its child and secret), and that the batch waits on `plugin:<userId>` while a competing transaction holds it.
- Node parity: `node --import=tsx --test apps/api/scripts/availability-choose-parity.test.mjs` passed on disposable PostgreSQL 18. Each case builds two fresh identical states, runs Node's real oRPC handler and `chooseForSpace` on one and the Rust binary on the other, and compares status, bytes, and every row in `agent_skills`, `mcp_servers`, `capability_installs`, the three availability tables, and `secrets`. Cases cover all kinds entering a new space, a left-out all-spaces item moving to the other spaces, an item only in the target staying, an item in the target and elsewhere losing only the target, an already-here no-op, duplicate requested items, mixed empty-choice removal, invisible and another user's items, a non-member target, a deleting target, skill and server conflicts with install rollback, a plugin child conflict, server and install secret scope, and 500 duplicates. It also compares Node's validation and content-type envelopes and both outage paths.
- Shared implementation: `place`, the advisory locks, name checks, availability writes, secret moves, and the plugin cascade moved from `availability_set.rs` to `availability_place.rs`; `availability_set` and `availability_choose` both call it. The items read moved to one `load_owned` used by `availability.items` and by the batch route. The read and write route behavior, their suites, and their parity scripts are unchanged and still green.
- Topology: `infra/compose/edge-topology.toml` adds only the exact `POST /rpc/availability/chooseForSpace`. `scripts/edge/topology-choose.mjs` reseeds the shared items, proves Rust choose then Node read and Node choose then Rust read for a skill and an install, exact availability, the left-out all-spaces move, child placement, and equal rows after both directions. A conflict and a real non-member space match Node's exact bytes and leave every row unchanged; 401/403 and GET, OPTIONS, PUT, trailing slash, query, mixed case, and an encoded path stay on Node with its `x-voice-id` marker. `pnpm test:edge-topology` passed on 2026-11-29 with `"ok": true`, and `--skip-build --report rust/edge/report/topology-proof.json` wrote the artifact with statuses, booleans, and labels only.
- CI: both `test-suites.yml` copies run the new parity script in `rust-api-postgres` after the set script and run `availability_choose_postgres` alongside `availability_set_postgres` under the same job environment. It needs the local database and the release binary.
- Not changed: production Compose, Caddy, deploy scripts, container health checks, the updater, Node auth code, and every production traffic path.

## Open questions

None. Further questions are raised only when a unit exposes an unreachable proof boundary or a contract change.

## Out of scope

- Astro marketing/docs.
- Development, test, release, and exploratory tooling as product features.
- Silent protocol, auth, ORM, queue, browser-engine, or update-format upgrades.

## Checkpoint reporting

Every checkpoint reports units done, gate output, diff/replay counts, benchmark verdicts, fallback rate, known differences, and remaining work. `rust/PORT_MAP.md` is generated by `rust-anything map --write` and checked against this plan.
