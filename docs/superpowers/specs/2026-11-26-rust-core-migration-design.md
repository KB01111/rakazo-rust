# Rust-Owned Core Migration Design

Status: accepted (2026-11-26)

## Goal

Move Rakazo's product runtime toward Rust ownership without changing existing product behavior, public contracts, data, security boundaries, or platform identity. The original TypeScript and native implementations remain available as reference and fallback until each replacement passes its proof gates.

## Scope

Included:

- API, worker, web server, desktop runtime integration, and shared product packages.
- Shared UI behavior, design tokens, navigation contracts, and feasible individual screens.
- Database access, authorization, realtime, jobs, crypto, archives, configuration, and provider-neutral adapters.
- Linux server, web, and Windows desktop as the first milestone, followed by macOS and mobile.

Excluded:

- Astro marketing and documentation sites.
- Development, test, release, and exploratory tooling except where a product runtime directly depends on it.
- Silent upgrades of oRPC, Better Auth, Prisma, Graphile, Pi, browser engines, or platform update formats.

## Architecture

### Rust front door and fallback

A Rust binary owns each migrated process entry point. The first front door is an Axum/Hyper edge in front of the existing Node API. It initially proxies every route, including streaming bodies, SSE, and WebSocket upgrades, without interpreting business payloads. Per-route modes are `off`, `shadow`, `canary`, and `on`, with a global rollback switch.

Fallback is allowed only before response bytes are committed. Idempotent GET and HEAD requests may be retried. Non-idempotent writes are never replayed after an ambiguous failure. WebSocket connections drain or close using existing documented behavior; they do not switch runtimes mid-connection.

### Unit crates

Each ported unit lives in its own crate under `rust/` and follows:

`analyze -> bridge -> record -> port -> build -> diff -> bench -> shadow -> gate`

A unit is done only after `gate` passes. The original implementation remains available through a kill switch until the final lift.

### Compatibility sidecars

The following remain temporary, versioned sidecars until independent conformance coverage passes:

- Pi agent runtime.
- npm-published stdio MCP servers and npm installation.
- Better Auth and SCIM.
- Graphile Worker host and private schema behavior.
- Prisma query extensions and unported repositories.

Rust owns policy, authorization, lifecycle, validation, deterministic state transitions, and provider translation around these boundaries. Sidecars receive scoped capabilities and never become public internal routes.

### Data ownership

The existing PostgreSQL schema, migrations, row-level security model, encrypted formats, and tenant semantics remain authoritative. Rust data access uses SQLx or tokio-postgres against the same schema. A Rust write island owns its complete aggregate transaction, including any queue enqueue. Node and Rust never dual-write the same operation.

Every Rust repository must use the runtime role, set RLS context on the same connection or transaction, reproduce text sanitization and JSON validation, preserve retry and database-time semantics, and fail closed if RLS enforcement is unavailable.

### UI and platform shells

The web client remains React and the mobile client remains Expo/React Native initially. Rust progressively owns shared behavior and selected feasible screens. The following remain browser or native islands:

- User-authored JSX pages and React execution.
- MCP Apps and sandboxed HTML.
- Mermaid and Observable Plot rendering.
- noVNC and browser computer control.
- Service workers and PWA lifecycle.
- Media capture, speech, audio sessions, calls, and meetings UI.
- CallKit, PushKit, ActivityKit, WidgetKit, App Intents, WatchConnectivity, Android services, and platform extensions.

Electron remains the first desktop shell. Rust runs as a sidecar and owns selected server/native behavior. Tauri is a later option only after WebView, Node-sidecar, and existing update-format compatibility pass.

## Compatibility contracts

The migration preserves:

- Database schemas and migrations, including PostgreSQL 16 and 18 behavior.
- HTTP routes, status codes, headers, cookies, RPC envelopes, SSE framing, WebSocket handshakes and frames.
- Auth cookie and bearer formats, passkeys, OIDC, organizations, SCIM, and Expo proxy behavior.
- Content encryption, secret storage, wrapped environment values, screen capabilities, and user-device credentials.
- Account export/import archives, artifact formats, configuration files, and desktop local-host layout.
- Desktop bundle IDs, signing identities, installer/update formats, Linux signature bytes, mobile package IDs, extension targets, and EAS runtime/channel behavior.

Public errors, statuses, CLI exit codes, and log contracts are exact. Only timestamps, generated IDs, fresh signatures, and explicitly permitted nondeterministic ordering are normalized.

## Proof and equivalence

Every unit has recorded original behavior, Rust unit tests, differential replay, benchmarks, shadow comparison, and a passing gate.

Whole-app proof includes:

- Byte-level HTTP parity, including multiple `Set-Cookie` headers and streaming cancellation.
- oRPC, SSE, and WebSocket wire fixtures.
- Auth, RLS, crypto, archive, configuration, and Graphile golden vectors.
- PostgreSQL 16 and 18 integration coverage.
- UI behavior, accessibility, keyboard/focus, RTL, locales, and tracked screenshots for critical flows using synthetic data.
- Desktop and mobile upgrade, rollback, offline, signing, and native-extension checks where applicable.

A native Rust screen ships only after the same fixtures and screenshots pass on its real target engines and operating systems. Otherwise it remains a React, Expo, WebView, or native island.

## Delivery waves

1. **Foundation:** decision records, map, pinned toolchain, characterization corpus, Rust edge, fallback and kill switches.
2. **Pure units:** contracts, text, logging, scheduling, validation, and other leaf behavior.
3. **Data compatibility:** crypto, archives, RLS, repositories, and PostgreSQL 16/18 parity.
4. **Server foundations:** realtime, jobs, auth boundaries, storage, secrets, and provider-neutral interfaces.
5. **Runtime and providers:** Pi/MCP boundaries, tools, runtime state, provider adapters, voice, and meetings.
6. **Composition roots:** API, worker, web server, supervisor, updater, and CLIs.
7. **UI and native integration:** selected screens, desktop sidecar/canary, then macOS and mobile FFI.
8. **Lift and cutover:** remove fallback only when replay is 100 percent, fallback rate is zero, and every unit gate passes.

Each wave ends with a user checkpoint showing units completed, gate results, replay results, fallback rate, benchmark results, known differences, and remaining work.

## Security and operational constraints

- Internal migration endpoints use private service authentication and are never exposed publicly.
- Docker/socket and supervisor privileges stay in dedicated runtime adapters.
- Secrets are never logged or committed.
- Shadow mode never duplicates live writes; write comparison uses disposable databases.
- Long-running runs and streams drain before Node is stopped.
- Health gates disable Rust routes when database, crypto, authorization, RLS, latency, error, or stream-reset checks fail.
- Existing production data and update trust anchors are never migrated as a side effect of a runtime cutover.

## No-go conditions

A route or unit does not move to Rust when:

- Its write spans Node and Rust transactions.
- Auth, RLS, crypto, wire, or update behavior lacks a passing parity gate.
- Fallback could replay a non-idempotent write.
- PostgreSQL 16 or 18 fails the same conformance case.
- A browser/native replacement changes accessibility, locale, security, or platform lifecycle behavior.
- The replacement depends on an unpinned or unaudited crate/provider SDK.
