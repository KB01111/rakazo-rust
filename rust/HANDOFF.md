# Rust Migration Handoff

Updated: 2026-11-28

## Current state

- Approach: Rust core plus compatibility islands.
- First milestone: Linux API/worker, web, and Windows desktop; macOS/mobile later.
- Production fallback: unchanged. No TypeScript source was enabled or rewritten.
- Whole-app front door: not scaffolded; a reproducible local API/database recording harness is still required.
- First unit: `rust/units/contracts-text` is correctness-proven but performance-held.
- Second unit: `rust/units/core-message-preview` is correctness-proven but performance-held.
- Preview batch: `normalizeBotMessages` is correctness-proven through a compact bridge DTO but performance-held at production batch sizes; no renderer integration exists.
- Third unit: `rust/units/api-message-search` is correctness-proven through a typed binary page call. Every measured caller batch is still slower than TypeScript, so the crate stays disabled and API packaging is unchanged.
- Content crypto primitive: `rust/units/content-crypto` proves the `rkz1` text AEAD, local space-key wrap formats, and the `RKZA\x01` artifact stream against TypeScript in both directions. It is proof-only: no production import, bridge, caller, benchmark, artifact store, or database change.
- Blind-index tokens: kept in TypeScript. Node 24.15 uses Unicode 17, Rust 1.100 uses Unicode 18, and stored tokens carry no Unicode or token-format version. See `research/blind-index.md` and ADR-018.
- Self-update validator: kept in TypeScript. WHATWG URL behavior, the moving official-repo list, and argv-injection string rules stay one source of truth. See `research/self-update.md` and ADR-019.
- Auth boundary: Better Auth remains the sole authority. Node exposes a private session sidecar; Rust owns `POST /rpc/capabilities/sourcePresets` in topology with 200/401/403 parity. External providers, including Clerk, are optional generic OIDC only. See `research/auth-boundary.md` and ADR-020.
- Wave 0 edge: `rust/edge` is a transport-only HTTP/1.1 proxy with 99 native tests on Windows (the Unix-only SIGTERM case was not run here), 6 Node parity cases, a mechanical no-buffering check, Docker and topology wiring, and a passing full Compose proof. A live API/PostgreSQL proof passed signup cookies, RPC, SSE, ZIP export, device WebSocket, revocation, and normalized internal denial through the edge. It has no production traffic path; Caddy remains the public TLS/HTTP2 terminator.
- Phase 0 health service: `rust/api` owns `/health`, `/ready`, and the exact integration-claims route with Node's exact bodies and matrix, a lazy/coalesced PostgreSQL probe, and a Node-read `degraded` flag. 68 native tests pass on Windows; 3 health parity cases pass against real Node routes and disposable PostgreSQL 18, and the claims parity case passes against Node's real projection and PostgreSQL 18.
- Phase 1 health topology: `rust/edge` routes only exact raw `GET`/`HEAD` `/health` and `/ready` to `api-health`; every other target stays on Node. The topology Compose stack builds both Rust images, mounts a read-only routes file, and waits for Rust `/ready` through the edge. Production Compose, Caddy, deploy, health checks, and routing are unchanged.
- Public integration claims: the same `rust/api` service owns exact raw `GET`/`HEAD` `/api/v1/integration-claims` in the disposable topology. It preserves Node's approved-claim query, newest-first dedupe, null/empty website skip, exact JSON, and `cache-control: public, max-age=300`; HEAD has no body, a recognised database outage is a sanitized 503 with `Retry-After: 5`, and other failures are a sanitized 500. The edge sends only the exact raw target to Rust; a query, other method, trailing slash, or encoded path stays Node.
- Auth sidecar: Node serves a guarded private `POST /internal/auth/session` that reuses `requestSession`, Better Auth, and `requireMembership`. It is token-guarded, private-peer-only, mounted only when configured, and never answers 401. The disposable topology sets a dedicated synthetic token on both Node and Rust, and routes only exact raw `POST /rpc/capabilities/sourcePresets` through the edge to the Rust verifier. Production wiring and routing are unchanged.

## First-unit evidence

- Ported exports: `linkLabel`, `droppedTableHtmlText`, `decodeHtmlEntities`, `trimEndChars`, `trimStartChars`.
- TypeScript-only: `httpUrl`; it is absent from crate metadata, bindings, port, tests and recordings.
- Recorded cases: 1,323/1,323 match, including 65 calls captured from the focused TypeScript tests.
- Fresh differential cases: 2,184/2,184 match, seed `912591266`.
- `rust-anything gate`: passed all 15 checks.
- Repository checks: 159/159 passed.
- Benchmark: overall 0.16x across the wasm bridge. `linkLabel` is 10.15x faster; the four small string helpers are slower.
- Activation: none. Do not enable this crate by itself.

## Second-unit evidence

- Bridge module: `packages/core/src/messages/preview-message-bridge.ts`; the public preview API is unchanged and the DTO carries only fields used by preview or attachment classification.
- Recorded cases: 1,038/1,038 match, including 374 test-derived inputs and explicit UTF-16/parser regressions.
- Fresh differential cases: 1,410/1,410 match, seed `208829818`.
- `rust-anything gate`: passed all 15 checks; 22 native tests passed.
- Focused TypeScript tests: 523/523 passed; core typecheck passed.
- Repository checks: 159/159 passed.
- Benchmark: `plainTextFromMarkdown` 1.79x faster; `previewMessageText` 0.23x; `normalizeBotMessages` 0.19x; overall 0.42x.
- Activation: none. The preview aggregate is too small to ship across wasm by itself.

## Preview-batch evidence

- Recorded cases: 1,038/1,038 match; fresh differential cases: 1,410/1,410 match, seed `208829818`.
- `rust-anything gate`: passed all 15 checks; 22 native tests passed.
- Caller benchmark: `normalizeBotMessages` 1.33x at 1 message, 1.03x at 6, 0.84x at 20 and 0.65x at 100; `previewMessageText` 1.35x at one message. Projection, bridge and encoding are included.
- Focused TypeScript tests: 523/523 passed; core typecheck passed; repository checks 159/159 passed.
- Activation: none. Larger batches remain slower, so do not integrate this batch into web or mobile rendering.

## API message-search evidence

- Unit: `packages/core/src/primitives/search.ts`; the API imports `searchMessageTextRows` through `@rakazo/core`, and the message-page loop in `apps/api/src/content/search.ts` calls it once per yielded page.
- Recorded cases: 315/315 match, including 37 test-derived calls and 52 explicit edge inputs; 17 recorded error cases.
- Fresh differential cases: 1,161/1,161 match, seed `664917055`.
- `rust-anything gate`: passed all 15 checks; 13 tracked Rust tests with 32 assertions.
- Typed binary export: `searchMessageTextRowsTyped` in `src/port.rs` under `typed_wire`, loaded by the hand-owned `typed.cjs`; it is outside `record`/`diff`/`gate`.
- Typed differential: 83 valid corpus cases match and the malformed cases are rejected. Complete-path speedup is 0.06x at 0 rows, 0.19x at 1, 0.77x at 20, 0.72x at 100 and 0.80x at 200; evidence in `report/typed-wire-differential.json`.
- Focused TypeScript tests: 42/42 passed; core and API typechecks passed; repository checks 159/159 passed.
- Activation: none. No API Wasm packaging change; the TypeScript caller remains authoritative.

## Content crypto evidence

- Crate: `rust/units/content-crypto`; isolated `[workspace]`; edition 2024; `rust-version = "1.100"`; built and checked with Rust 1.100.0.
- Surface: `rkz1` text AES-256-GCM, local space-key wrap under a 32-byte master key, and `RKZA\x01` artifact header parsing, sealing, and opening. The `ContentKeyRing`, `PgSpaceKeyStore`, master-key lookup and `env` derivation, Prisma extension, RLS, policy, artifact stores, asynchronous key lookup, `AbortSignal`, `$sealed` JSON, blind-index tokens, and every production caller remain TypeScript.
- Native tests: 41 pass (8 unit, 17 artifact integration, 16 existing text/wrap integration). Fixed synthetic vectors were produced with Node AES-256-GCM using the documented AAD and IV, so they pin the exact body and header bytes without adding a production IV seam.
- Artifact tests: every header prefix length, empty/colon/NUL/multibyte/255-byte ids, invalid UTF-8, bad magic, all eight fixed sizes, one/zero/1-byte/9,973-byte chunking, header and segment boundary splits, exact-multiple empty final segments, wrong key/space/file, tamper, drop, append, reorder, duplicate, cross-file splice, truncation, wrong key id before decrypt, the 255/256-byte limit, counter overflow, and secret-free errors.
- Cross-language: `CONTENT_CRYPTO_CLI=<absolute path> node --import=tsx --test packages/db/scripts/content-crypto-cross.test.mjs` passes 16/16 (7 artifact cases imported from `content-artifact-cross.test.mjs` plus the existing 9). It covers Node encrypt to Rust decrypt, Rust encrypt to Node decrypt, both wrap directions, the fixed-prefix artifact seal against an independent Node `createCipheriv` oracle, both artifact directions, header helpers both ways, 19 artifact error-parity cases, random-prefix structure, the chunking matrix, boundary splits, canonical base64url, and matching public error names and messages.
- Error contract: text failures report `ContentDecryptionError` with `Encrypted content could not be decrypted` or `Encrypted content names another key`; unwrap failures report `Error` with `Space key could not be unwrapped with master key <id>`; artifact failures report the four public artifact messages; an overlong artifact key id is plain `Error` with `Space key id is too long`. Tests assert no key material appears in messages.
- Limits: the Rust decoder requires canonical unpadded base64url while Node's `Buffer.from` is permissive, so malformed-body behavior can differ. Authenticated invalid UTF-8 text is read with replacement characters to match Node; invalid UTF-8 artifact key ids diverge because Node decodes lossily while Rust reports malformed. The artifact counter limit is checked without wrapping: the sealer reports plain `Error("Encrypted artifact is too long")`, and the opener accepts `0xFFFFFFFF` then reports the next counter as `ContentDecryptionError("Encrypted artifact failed authentication")`, matching TypeScript. Whole-segment splicing within one space/file id/key/prefix is accepted by design; splicing between files fails because the file id is in the AAD.
- Verification: fmt, clippy with `-D warnings`, locked tests and build, Biome, repository checks, and `git diff --check`. There is no caller-level benchmark, so there is no performance claim under ADR-015.
- Activation: none. The proof CLI is test-only and is not imported or spawned by `rust/app`.

## API edge evidence

- Crate: `rust/edge`; binary `rakazo-edge`; isolated `[workspace]`; edition 2024; `rust-version = "1.97"`; built and checked with Rust 1.100.0.
- Surface: HTTP/1.1 only. One proxy handler preserves the raw method, path, and query, streams both bodies, strips hop-by-hop headers and `Connection` tokens, keeps `Host` and `Content-Length`, drops `Transfer-Encoding`, appends the TCP peer to `X-Forwarded-For`, and preserves every `Set-Cookie` value separately.
- Denial and upgrade: `/internal/*` is 404 at the edge after normalizing dot segments and decoding unreserved percent encodings for the check only; the forwarded path stays raw. Only `GET /api/devices/connect` WebSocket upgrades use a dedicated `hyper::client::conn::http1` connection; every other upgrade is 404. A 401 keeps `x-rakazo-device-revoked`.
- Shutdown: SIGTERM drops the listener first, disables keep-alive, lets in-flight requests finish, and aborts streams and upgrades at the 30-second grace deadline. Interrupted, aborted, reset, and would-block accepts continue, descriptor exhaustion backs off, and only fatal listener errors stop the loop. Logs are JSON and omit query strings, cookies, authorization, and WebSocket headers.
- Tests: 99 native tests pass on Windows and 100 on Unix (the extra test sends a real SIGTERM). Node parity: `EDGE_BIN=<binary> node --test scripts/edge/parity.test.mjs` passes 6/6; without `EDGE_BIN` it skips. The mechanical check rejects `collect`, `to_bytes`, `aggregate`, `serde_json`, `read_to_end`, `BytesMut`, and `Vec<u8>` in `src/proxy.rs`.
- Commands: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --locked`, and `cargo build --release --locked` pass. Repository checks are 164/164.
- Packaging: `infra/compose/Dockerfile` has a named `edge` stage on `rust:1.100-bookworm`; `infra/compose/docker-compose.topology.yml` has an `edge` service with no published port, `read_only`, `cap_drop: ALL`, and `no-new-privileges`. Production Compose and Caddy routing are unchanged. `rust/edge/deny.toml` is checked by `cargo-deny` in the `rust-edge` CI job and dependency-security workflow.
- Known difference: when a request carries both `Content-Length` and `Transfer-Encoding`, Hyper uses chunked framing and removes `Content-Length`, while Node rejects it. The edge never forwards both. Treat this with the Node/hyper malformed-request risk.
- Topology proof: a host proof through a real edge origin passed signup cookies, RPC, SSE, ZIP export, the device socket, revocation, and `/internal/*` denial against a real API and PostgreSQL 18. The full Compose `test:edge-topology` gate also passed on 2026-11-28, including exact Rust health and readiness routing, Node fallback, and the same signup/RPC/SSE/ZIP/device steps. Evidence is `rust/edge/report/topology-proof.json`. Production still needs the edge in `TRUSTED_PROXIES` and a one-config rollback.

## API health evidence

- Crate: `rust/api`; binary `rakazo-api-health`; isolated `[workspace]`; edition 2024; `rust-version = "1.97"`; built and checked with Rust 1.100.0.
- Surface: exactly `GET`/`HEAD` `/health` and `/ready`; other methods and paths are 404. `/health` is constant `{"ok":true}` with no database or Node access. `/ready` emits `ok`, `degraded`, `database` in that order and matches Node's 200/503 matrix, including both failure fields.
- PostgreSQL: the pool is created with `connect_lazy_with`, so startup binds and `/health` answers before any connection. Each probe runs a transaction with `SET LOCAL statement_timeout = 1500` and `SELECT 1` under a 1500ms deadline. One probe is shared by concurrent `/ready` callers; the mutex is not held across an await.
- Degraded: `GET {RAKAZO_API_INTERNAL_URL}/internal/health` with no forwarding headers under a 500ms budget. Failure, timeout, non-200, missing `degraded`, or a non-boolean value means degraded.
- Native tests: 26 pass on Windows (27 on Unix, where the SIGTERM process test runs), covering the matrix, exact body bytes and field order, HEAD, 404s, `/health` with an unreachable database, lazy first use, probe failure and timeout, coalescing, degraded failures, `--check`, and secret-free errors.
- Local PostgreSQL proof: a disposable `postgres:18` container on `127.0.0.1:55439` with synthetic credentials passed the real probe test. The Node parity script passed 3/3: healthy and degraded byte-for-byte, database-unreachable, and degraded plus database-unreachable. It compares status, content type, body bytes, HEAD, query strings, and unknown paths.
- Parity command: `HEALTH_PARITY=1 DATABASE_URL=postgres://... node --import=tsx --test apps/api/scripts/health-parity.test.mjs`. Without both values it skips with a reason, and it also skips a non-local database host.
- CI: `rust-api` runs fmt, clippy with `-D warnings`, locked tests, a locked release build, and a `--check` smoke in both test-suite workflows. No PostgreSQL service is used.
- Remaining Phase 1 gates: a Caddy health handler before the API, production startup ordering, one-config rollback, and a full topology proof through Caddy. The app image stage, `api-health` service, exact edge routing, and disposable Compose wiring are done.
- Remaining Phase 2 gates: move production `/health` only with a deploy gate checking both Rust `/health` and Node `POST /rpc/health`, and only after external monitors move or accept Rust-only liveness. `/ready` stays blocked until per-replica readiness or a global degraded decision exists.
- Activation: none. Production Compose, Caddy, deploy scripts, health checks, and edge routing are untouched.

## API health topology evidence

- Edge config: `[upstreams]` names HTTP upstreams; `[routes]` takes a mode string or `{ mode = "on", upstream = "name" }`. `node` is reserved for `RAKAZO_EDGE_UPSTREAM`. Exact raw `GET`/`HEAD` `/health` and `/ready` may be `on`; exact raw `POST /rpc/capabilities/sourcePresets` is the only accepted POST. `HEAD` uses a `GET` route when no `HEAD` route exists. `off` stays the default and selects no upstream.
- Rejected configuration: wildcard `on`, any other path or method, `/internal*`, a missing explicit method, an unknown upstream, a duplicate route, an `off` route with an upstream, and `shadow`/`canary`.
- Forwarding: only the selected absolute URI authority and missing `Host` change. Raw path/query, streamed bodies, headers, cookies, appended `X-Forwarded-For`, upgrades, and `/internal/*` denial are unchanged.
- Images: `infra/compose/Dockerfile` adds `api-health-build` on pinned Rust 1.100 and `api-health` on pinned Debian bookworm slim, user `65532:65532`, `EXPOSE 3110`.
- Topology: `docker-compose.topology.yml` adds `api-health-image` and `api-health` with no published port, mounts `infra/compose/edge-topology.toml` read-only into `edge`, and waits for Node API health before Rust. The disposable stack sets a dedicated synthetic `RAKAZO_AUTH_SIDECAR_TOKEN` on both `api` and `api-health`, and gives `api-health` the same trusted `WEB_ORIGIN` Node uses.
- Tests: 99 edge tests pass on Windows (the Unix-only SIGTERM case was not run here), including exact routing, fallback, HEAD parity, query/method/path denial, header and cookie preservation, and upgrade denial. `rust/api` passes 68 tests. Testkit typecheck passes.
- Live slice proof: built `api-health` and `edge` images ran on a Docker network with a synthetic Node API and PostgreSQL 18. Through the edge, `GET`/`HEAD` `/health` and `/ready` returned Rust responses with no Node CORS header, `/ready` returned `503 {"ok":false,"degraded":false,"database":"unreachable"}` after PostgreSQL stopped while `/health` stayed 200, `/health?x=1` and `/api/*` stayed on Node, and `/internal/*` stayed 404.
- Full Compose gate: `pnpm test:edge-topology` passed on 2026-11-28 with `ok` for exact health and readiness, Node fallback, signup cookies, RPC, SSE, ZIP export, device upgrade and revocation, and `/internal/*` denial. Evidence is `rust/edge/report/topology-proof.json`; the slice's database-unreachable readiness case is recorded there too.
- Not changed: production Compose, Caddy, deploy gates, container health checks, the updater, and preview/Kubernetes readiness.

## Public integration-claims evidence

- Crate: `rust/api/src/claims.rs`; the service binary and image name stay `rakazo-api-health` so no Compose service or health check changes.
- Query and response: SQLx uses the existing lazy pool and Node's exact SQL (`status = 'approved'`, `claim IS NOT NULL`, `ORDER BY "reviewedAt" DESC`). `dedupe_claims` keeps the first row per truthy claim and skips a null or empty website. The struct serializes `slug` then `website`; the wrapper is `{"claims":[...]}`. `cache-control: public, max-age=300`, `content-type: application/json`, and HEAD without a body. A recognised database outage (pool timeout/close, database I/O, or PostgreSQL codes `08000`, `08001`, `08003`, `08004`, `08006`, `25006`, `53300`, `57P01`, `57P02`, `57P03`) returns `503 Service Unavailable` with `text/plain; charset=UTF-8` and `Retry-After: 5`; every other failure returns `500 Internal Server Error` with the same content type. Neither exposes SQL or connection text.
- Tests: 40 `rust/api` tests pass on Windows (9 unit, 3 bin, and 28 integration). Claims coverage includes empty rows, one claim, a duplicate that keeps the newest, null and empty claims, null and empty websites, preserved order, exact JSON bytes, HEAD, the cache header, POST/PUT/PATCH/DELETE/OPTIONS and path variants returning 404, a query returning the route, the exact 503 and 500 error responses with content type and `Retry-After`, and an outage classifier covering every recognised code plus non-outage failures. `rust/edge` has 97 tests on Windows, adding exact claims routing plus the rejected method, uppercase, trailing-slash, encoded-path, query, wildcard, and confirm-path variants.
- PostgreSQL parity: `CLAIMS_PARITY=1 DATABASE_URL=<local disposable migrated database> node --import=tsx --test apps/api/scripts/claims-parity.test.mjs` passed on PostgreSQL 18. It seeds synthetic approved, pending, duplicate, null-website, empty-website, no-claim, empty-claim, and null-`reviewedAt` rows, compares Node's real `approvedIntegrationClaims` output with the Rust endpoint byte for byte, checks HEAD, and removes only its ids.
- Topology: `infra/compose/edge-topology.toml` adds only the exact GET route to the existing `health` upstream. `packages/testkit/src/cli/edge-topology.ts` seeds the five synthetic cases in one `psql --single-transaction` statement before the proof. `scripts/edge/topology-proof.mjs` asserts direct Node and edge bodies are equal, one claim publishes `topology-claims` at the newer website, the null-website row is absent, field order is `slug,website`, the cache and content-type headers match, HEAD is empty, and POST, an encoded path, and a query still reach Node.
- Not changed: production Compose, Caddy, deploy scripts, the updater, container health checks, auth, encryption, and every write path.

## Auth sidecar evidence

- Surface: `apps/api/src/auth/auth-sidecar.ts` adds the private `/internal/auth/session` path. POST is the endpoint; every other method enters the same guard and gets the same empty 404 with the sidecar headers. Rust will send the client's cookie, authorization, origin, `x-rakazo-space-id`, `x-rakazo-client-build`, `content-length: 0`, and the dedicated `x-rakazo-sidecar-token`; never a body, forwarded header, host override, or `sec-fetch-*`.
- Guard: POST, empty body, constant-time token comparison, private socket peer with no forwarding or browser headers. Every guard failure is an empty 404. Then an outdated client build is 426, a cross-site cookie is 403, and `requestSession` returns `{"actor":{...},"sessionId":"..."}` or `{"actor":null}`. A database outage is `503 {"refusal":"outage"}` with `Retry-After: 5`; any other failure is `500 {"refusal":"error"}`. There is no 401 path.
- Renewal and headers: the existing `sendRenewedCookies` middleware forwards only renewed cookies whose names arrived, including on `actor:null`. Every sidecar reply carries `cache-control: no-store`, the global CORS headers, `x-rakazo-build` when available, and no token.
- Secret: `resolveAuthSidecarToken` requires at least 32 characters outside local tests, rejects the five reused secrets, and has a development-only placeholder. `authSidecarToken` mounts the route only when set; production without it leaves the route absent. Production Compose does not pass the token in this phase.
- Shared peer rule: `apps/api/src/http/private-peer.ts` backs `/internal/health` and the sidecar. It allows in-process and private peers, unmaps IPv4-mapped addresses, and refuses public peers, `forwarded`, `x-forwarded-*`, `x-real-ip`, and `sec-fetch-*`.
- Verification: `pnpm --filter @rakazo/api check`, `pnpm --filter @rakazo/core check`, the focused 30-test Node suite, and `pnpm checks` 164/164 pass. The sidecar unit, sidecar PostgreSQL, and raw-route suites were rerun after the all-method guard fix; PostgreSQL ran against a disposable PostgreSQL 18 database with all 333 migrations and covers cookie and bearer actors, foreign Space, no membership, signed out, deactivated, renewal filtering, `actor:null` renewal, 426, 403, an injected membership connection failure, and `/rpc/me` renewal parity. `git diff --check` is clean. Full detail is in `.superpowers/sdd/auth-sidecar/task-1-report.md`.
- Mechanical check: `scripts/checks/no-internal-publication.test.mjs` globs every Caddyfile, rejects any uncommented `/internal` path token whatever directive carries it, and pins the Rust edge's pre-routing denial and exact route allowlist.
- Not changed: no Rust crate, edge route, topology or Compose service, Caddy route, deploy gate, container health check, production traffic, or vendor-specific OIDC code.

## Rust auth verifier and source-presets evidence

- Crate: `rust/api/src/auth.rs` and `rust/api/src/presets.rs`; the service binary and image name stay `rakazo-api-health`, so no Compose service or health check changes.
- Verifier: only `cookie`, `authorization`, `origin`, `x-rakazo-space-id`, `x-rakazo-client-build`, `content-type: application/json`, `content-length: 0`, and `x-rakazo-sidecar-token` leave Rust. The client uses `.no_proxy()`, no redirects, a 3-second deadline, and a 64 KiB response cap; it forwards no body, `forwarded`, `x-forwarded-*`, `x-real-ip`, `host`, `sec-fetch-*`, or other client headers, and never parses a cookie or bearer.
- Mapping and headers: sidecar actor serves; null is 401; 403/426 relay; 404/401/other 5xx are 503 with `Retry-After: 5`; 500 is 500; malformed, oversized, timeout, and refused are 503. Every reply preserves `set-cookie` order, `x-rakazo-build`, CORS, and `cache-control: no-store`. CORS accepts the configured web origin through Node's normalized form (default port, host case, and path) and its loopback twins.
- Route: exact `POST /rpc/capabilities/sourcePresets` (plus oRPC's trailing slash) returns Node's exact `{"json":[four presets]}` bytes. The presets body is typed in Rust and pinned to `rust/api/tests/fixtures/source-presets-body.json`; Node's 401, 403, 413, 426, 500, and 503 envelopes are pinned. An oversized signed-in body is 413, an oversized signed-out body stays 401, and every other method or path is 404.
- Config: `RAKAZO_AUTH_SIDECAR_TOKEN` enables the route, must be at least 32 JS string units, and is redacted. `WEB_ORIGIN` defaults to `http://127.0.0.1:5173`; `MAX_UPLOAD_SIZE_MB` defaults to 10 and derives Node's signed-in body ceiling and collision-free 413 text. `--check` builds the enabled route's client without binding or connecting.
- Tests: 68 `rust/api` tests pass on Windows (13 unit, 3 bin, 18 auth/presets, 6 claims, 13 config, 12 health HTTP, 3 PostgreSQL probe cases). The auth/presets suite uses a local stub sidecar and no PostgreSQL; it covers the allowlist, every status, malformed and oversized replies, timeout and refusal, `set-cookie` order, exact success bytes, all refusal envelopes, CORS, and token redaction.
- Node parity: `node --import=tsx --test apps/api/scripts/auth-presets-parity.test.mjs` passes. It compares the fixture with Node's real `capabilities.sourcePresets` envelope, starts the release binary with a stub sidecar, and compares the success and refusal bytes without PostgreSQL.
- Verification: fmt, clippy with `-D warnings`, locked tests, locked release build, the parity script, `pnpm checks` 164/164, and `git diff --check` pass. Full detail is in `.superpowers/sdd/rust-auth-presets/task-1-report.md`.
- Not changed: production Compose, Caddy, deploy scripts, the updater, container health checks, Node auth code, and every production traffic path. The disposable topology wiring is in the next section.

## Authenticated presets topology evidence

- Edge route: `infra/compose/edge-topology.toml` adds only `"POST /rpc/capabilities/sourcePresets" = { mode = "on", upstream = "health" }`. `rust/edge` accepts that exact raw POST and still rejects GET, HEAD, OPTIONS, PUT, PATCH, DELETE, a trailing slash, a query, a mixed-case path, an encoded path, a dot-segment form, a wildcard, and every other path or method. Node parity showed oRPC serves the trailing-slash and query forms itself, so both stay on Node rather than being added to the edge allowlist.
- Topology: `docker-compose.topology.yml` defines the shared settings in a top-level `x-app-environment` anchor. The dedicated synthetic `RAKAZO_AUTH_SIDECAR_TOKEN` is set only on `api` and `api-health`, never on `worker`, which aliases the anchor without it. `RAKAZO_API_INTERNAL_URL` points at `http://api:3100`, and `api-health` gets the same trusted `WEB_ORIGIN`. `api-health` already waits for Node API health. A compose regression test pins the token to its two services.
- Proof: `scripts/edge/topology-proof.mjs` runs `proveSourcePresets` from `scripts/edge/topology-presets.mjs` after signup. It compares the exact 200 body byte for byte with Node, checks content type, no-store, CORS, credentials, the build header, and renewal-cookie names; then asserts Node's exact 401 without a cookie, Node's exact 403 for an untrusted Origin, and that GET, OPTIONS, PUT, trailing slash, query, mixed-case, and encoded paths stay on Node with Node's CORS header. Every fallback also requires Node's `access-control-expose-headers: x-rakazo-build,x-voice-id`, so a misrouted trailing-slash or query form fails even though Rust would answer it. The positive Rust marker is the expose-header difference: Rust exposes `x-rakazo-build`; Node's global CORS also exposes `x-voice-id`.
- Harness: the testkit's `/internal/health` readiness poll and the proof's direct `/internal/health` check use `node:http`, not `fetch`. Node's `fetch` sends `sec-fetch-mode: cors`, which the intentional private-peer guard refuses; no product health route or guard changed.
- Results: `pnpm test:edge-topology --skip-build` passed on 2026-11-28. The proof reported `ok`, with the presets `200` byte-equal to Node, `401` without a session, `403` for an untrusted Origin, and Node ownership for GET, OPTIONS, PUT, trailing slash, query, mixed-case, and encoded paths. Every prior health, claims, signup, RPC, SSE, export, device, and internal-denial step still passed.
- Not changed: production Compose, Caddy, deploy scripts, the updater, container health checks, and every production traffic path. A live sidecar-stop 503 case is not part of the Compose proof; `rust/api/tests/auth_presets.rs` covers the unreachable, malformed, 500, and 503 mapping and `Retry-After: 5`.

## Caddy-fronted edge preview evidence

- Stack: `docker-compose.edge-preview.yml` overlays `docker-compose.topology.yml`; `Caddyfile.preview` listens on `:8080` and proxies every request to `edge:3100` with `flush_interval -1`. The preview runs on its own Compose project and publishes `127.0.0.1:${EDGE_PREVIEW_PORT:-3200}`. The base topology file, production Compose, `Caddyfile.prod`, deploy scripts, health checks, the updater, and traffic are untouched.
- Trust and identity: the API alone gets `TRUSTED_PROXIES=caddy,edge`; `BETTER_AUTH_URL` and `WEB_ORIGIN` are the preview origin. Caddy replaces a client-sent `X-Forwarded-For` with the address it saw and the edge appends Caddy's peer. Ten failed sign-ins with different spoofed hops shared one bucket and the eleventh was `429`. Eleven direct requests to the API loopback with different spoofed hops also shared one bucket (ten `401`, then `429`), which fails under trust-all; a second Caddy client from the API container stayed `401` after the proof bucket was exhausted, which fails if the API trusts no forwarded hop. The harness restarts the API after Caddy and the edge are up and after each edge recreate, because the API caches trusted-proxy hostnames for 30 seconds; a production rollback that changes the edge address needs that refresh window or an API restart. The disposable `rateLimit` table is cleared between phases because sequential one-off containers reuse an address; each phase still proves ten allowed then 429.
- Access log: the preview imports production's redaction filters verbatim. Synthetic canaries in Cookie, Authorization, Referer, and a token-bearing URI never appeared in the Caddy log, no access line kept a redacted header key, and the export token was `token=REDACTED`.
- Rollback: `edge-preview-off.toml` keeps the same upstream names and sets all four routes `off`. `EDGE_PREVIEW_ROUTES=/etc/rakazo/edge-preview-off.toml` plus recreating only the edge sends everything to Node; Caddy's dynamic `edge` upstream is configured with `refresh 1s`, and the proof observed successful requests after the edge address changed without recreating Caddy or changing an image. The gate captures the edge address before and after each recreate and holds the old address with a temporary project-scoped container when Docker would reuse it, so both addresses actually change. The API is restarted after each recreate so its trusted-proxy hostname cache names the new edge address. A production rollback that changes the edge address needs that 30-second refresh or a restart; the route-file switch itself needs no image rebuild and no Caddy rewrite.
- Results: `pnpm test:edge-preview --skip-build` passed on 2026-11-28. Rust ownership was proven for exact health/ready, claims, and presets through Caddy with byte parity and the expected 401/403; signup set `better-auth.session_token` (HttpOnly, `/`, Lax) and `rakazo_last_sign_in` (`/`, Lax, not HttpOnly), RPC `me` passed with its email and ID checks kept local, SSE initials plus live frames passed, the ZIP entry count and payloads matched a direct Node export (manifest compared without `exportedAt`), the device `101` upgrade/ping-pong and `session-ended` revocation passed, and `/internal/*` was denied. The rollback full proof then reported Node ownership for health, claims, and presets and still passed every cookie, RPC, SSE, ZIP, device, and rate-limit step. The restore quick proof reported Rust ownership again.
- Existing gate: `pnpm test:edge-topology --skip-build` still passes unchanged after the shared `scripts/edge/edge-proof-helpers.mjs` extraction.
- Harness: `pnpm test:edge-preview` (testkit `edge-preview.ts`) builds stale images by default, brings up base plus preview, runs `scripts/edge/caddy-preview-proof.mjs` inside a one-off API container (`node:http` for the private-peer `/internal/health` check), and always tears down. The proof reuses `proveSourcePresets` and the shared transport helpers; `scripts/edge/topology-seed.ts` holds the synthetic claims rows and the per-phase rate-limit reset.
- Evidence: `rust/edge/report/edge-preview-proof.json`. Not changed: production routing, production Caddy config, production Compose, deploy gates, health checks, and the updater.

## Important implementation details

- `httpUrl` is TypeScript-only. Only the five recorded contracts-text exports may be claimed as ported.
- `droppedTableHtmlText` returns JSON `null`, not `undefined`.
- Trim bridges preserve raw UTF-16 code units, including lone surrogates; the public TypeScript behavior is unchanged.
- The preview bridge escapes lone surrogates reversibly with no finite sentinel capacity and never falls back to lossy conversion.
- `port.rs` is the public port surface and delegates to focused modules, each below 1,000 lines.
- rust-anything invokes Cargo from a scratch directory, so commands that build or gate must set `RUSTUP_TOOLCHAIN=1.100.0` or they miss the repository toolchain file. On Windows, pass the crate path as an absolute path.
- Node-based diff/fuzz/bench/gate commands use the repository-local tsx loader: `--node-arg=--import=file://<repo-root>/node_modules/tsx/dist/loader.mjs`.
- `record` accepts one `--inputs` file. Concatenate `test-inputs.jsonl` with the explicit regression inputs for a recording run, then restore `test-inputs.jsonl` because `record --from-tests` rewrites that cache from the current test run.
- The generated shadows import the originals through package exports. `scripts/checks/rust-shadow-imports.test.mjs` rejects regenerated relative cross-package imports.
- `api-message-search` combines inputs as follows: `record --from-tests` writes `test-inputs.jsonl`; concatenate it with the explicit `inputs.jsonl` into `record-inputs.jsonl`, then run `record --inputs record-inputs.jsonl`. The last step keeps the test-derived cache intact; do not delete it.
- `searchMessageTextRows` lives with the core search primitives in `packages/core/src/primitives/search.ts`; the API imports it through the package barrel. The bridge unit is that core file, so the gate sees the core search source and its `markdown-plain` import: 836 lines of Rust for 522 lines of TypeScript/JavaScript (1.6x). No cross-package relative import or allowlist entry is involved. The other exports of the file stay in TypeScript (recorded as `js_only` in `rust-anything.json`).
- `typed.cjs` is hand-owned and survives `refresh`; `typed_wire` lives in user-owned `port.rs`. The typed export is not part of `record`/`diff`/`gate`; run `node --import=tsx rust/units/api-message-search/bench/typed-wire-differential.mjs` for its differential and benchmark.
- API Wasm packaging is the blocker for a production call: `apps/api` has no Wasm build or loader, and adding one is a separate reviewed change. Until then both the JSON oracle and the typed path remain proof-only.

## Next unit

The Caddy-fronted preview gate is complete: signup cookies, authenticated RPC, SSE, ZIP export, the device socket, exact health/readiness, claims, presets, `/internal/*` denial, spoofed client identity, and the one-config rollback all passed through Caddy. The remaining production gate is to put the edge behind production Caddy with `TRUSTED_PROXIES=caddy,edge`, keep the production access-log filters and TLS, add the production one-config rollback and a deploy-time health check, and rehearse the rollback before any traffic moves. Phase 2 of `/health` still needs the dual Node and Rust deploy gate and moved monitors; `/ready` waits for a per-replica or global degraded decision. Do not port another JSON-shaped server projection or another tiny leaf for speed. The next code unit needs a caller that does substantially more per crossing, or it should stay in TypeScript. Before any production call, decide whether the API should ship a Wasm module at all; that packaging change is separate from this proof crate. Keep all proof crates disabled until a caller-inclusive integration proves neutral or faster. Perform a read-only scope review and get user approval before bridging. Do not combine `markdown-plain.ts` and `message-quote.ts`: quote derivation needs a proven Rust CommonMark/GFM dependency and renderer-parity corpus. Content crypto, including the artifact stream, is proven only at the primitive boundary: next is a caller-level benchmark and a bridge decision that keeps the key ring, async `keyFor`, artifact stores, and Prisma in TypeScript. `$sealed` JSON needs a serialized boundary; blind-index tokens are blocked until token/Unicode versioning exists (ADR-018).

## References

- Plan and claims: `rust/MAP.md`
- Decisions: `rust/DECISIONS.md`
- Rules: `rust/RULES.md`
- Glossary: `rust/GLOSSARY.md`
- Design: `docs/superpowers/specs/2026-11-26-rust-core-migration-design.md`
- First-unit plan: `docs/superpowers/plans/2026-11-26-contracts-text-rust-port.md`
- Second-unit plan: `docs/superpowers/plans/2026-11-26-preview-message-text-rust-port.md`
- Preview-batch plan: `docs/superpowers/plans/2026-11-26-preview-batch-rust-port.md`
- API message-search plan: `docs/superpowers/plans/2026-11-27-api-message-search-rust-port.md`
- API edge plan: `docs/superpowers/plans/2026-11-27-api-edge-rust-proxy.md`
- Content crypto plan: `docs/superpowers/plans/2026-11-28-content-crypto-rust-port.md`
- Content artifact plan: `docs/superpowers/plans/2026-11-28-artifact-crypto-rust-port.md`
- API health plan: `docs/superpowers/plans/2026-11-28-rust-api-health.md`
- API health topology plan: `docs/superpowers/plans/2026-11-28-api-health-topology.md`
- API health research: `rust/research/api-health-slice.md`
- Auth sidecar design: `rust/research/auth-boundary.md`
- Auth sidecar plan: `docs/superpowers/plans/2026-11-28-auth-sidecar.md`
- Auth verifier and presets plan: `docs/superpowers/plans/2026-11-28-rust-auth-presets.md`
- Research: `rust/research/`
- Crates: `rust/units/contracts-text/`, `rust/units/core-message-preview/`, `rust/units/api-message-search/`, `rust/units/content-crypto/`, `rust/edge/`, `rust/api/`

Load the `rust-anything` skill and read `whole-app.md` before continuing.
