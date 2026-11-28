# Rust Migration Decisions

## ADR-001: Retain browser, WebView, and native islands

Status: accepted (2026-11-26)

Context: Dynamic JSX, MCP Apps, sandboxed HTML, noVNC, service workers, media, and platform extensions require browser or native runtimes.

Decision: The final Rust-owned app may retain embedded browser/WebView and small JavaScript/native islands.

Consequences: Pure Rust does not mean zero non-Rust runtime code. Every retained island has a narrow, versioned boundary and parity gate.

## ADR-002: Migrate product runtime only

Status: accepted (2026-11-26)

Context: The repository includes product runtime, marketing, development, test, release, and exploratory tooling.

Decision: Scope is product runtime only. Astro marketing/docs and dev/test tooling are excluded unless the product runtime directly depends on them.

Consequences: The migration map does not port scripts/checks or exploratory QA as product features.

## ADR-003: Preserve public and persisted contracts

Status: accepted (2026-11-26)

Context: Existing clients, databases, archives, configuration, and update feeds carry long-lived compatibility contracts.

Decision: Preserve all existing database schemas, RPC/HTTP/WebSocket contracts, cookies/auth, encrypted formats, exports/imports/configuration, and desktop/mobile update formats.

Consequences: Runtime migration cannot silently upgrade protocol, auth, ORM, queue, or updater formats.

## ADR-004: UI proof includes behavior and accessibility

Status: accepted (2026-11-26)

Context: Pixel equality alone can hide focus, keyboard, IME, RTL, locale, and interaction regressions.

Decision: UI proof requires behavior plus screenshots, accessibility, RTL, and locale coverage.

Consequences: Native Rust screens need real-engine and OS-specific verification before cutover.

## ADR-005: Stage with fallback and checkpoints

Status: accepted (2026-11-26)

Context: The product is a large multi-process system with security-sensitive state and side effects.

Decision: Use a staged Rust front door, original fallback, shadow comparisons, kill switches, and a user checkpoint after each wave.

Consequences: No big-bang cutover and no removal of fallback before proof gates pass.

## ADR-006: Progressive UI islands

Status: accepted (2026-11-26)

Context: Existing React web and Expo mobile screens already provide broad behavior and platform integration.

Decision: Keep React web and Expo mobile screens initially. Port shared UI behavior, design tokens, navigation contracts, and selected screens over time.

Consequences: UI migration is incremental and does not block server/domain migration.

## ADR-007: Allow temporary Node sidecars

Status: accepted (2026-11-26)

Context: Pi, npm stdio MCP, Better Auth, and Graphile have ecosystem-specific behavior without mature drop-in Rust equivalents.

Decision: Temporary Node sidecars are allowed until replacements pass independent gates.

Consequences: Sidecar protocols are versioned, capability-scoped, and exclude public internal routes.

## ADR-008: Keep Prisma and Graphile behind Rust interfaces initially

Status: accepted (2026-11-26)

Context: Prisma query extensions and Graphile private tables carry encryption, RLS, queue ordering, and retry semantics.

Decision: Keep Prisma and Graphile behind Rust-owned interfaces initially.

Consequences: Rust repositories use SQLx/tokio-postgres without assuming Prisma or Graphile internals are stable public APIs.

## ADR-009: First production cutover is web and desktop

Status: accepted (2026-11-26)

Context: Web and desktop provide the shortest path to a usable Rust-owned runtime while mobile has additional store and extension constraints.

Decision: First production cutover targets web plus desktop.

Consequences: Linux API/worker and Windows desktop are the first end-to-end milestone.

## ADR-010: Preserve all providers through adapters

Status: accepted (2026-11-26)

Context: Providers supply optional capabilities and vendor SDKs differ in maturity and runtime support.

Decision: Keep all providers through temporary adapter sidecars where needed.

Consequences: Shared Rust contracts remain provider-neutral and provider-specific code remains isolated.

## ADR-011: Exact public behavior with narrow normalization

Status: accepted (2026-11-26)

Context: Public errors and wire behavior are product contracts, while timestamps and generated IDs vary per run.

Decision: Preserve exact public errors, statuses, CLI exit codes, and log contracts. Normalize only nondeterministic timestamps and generated IDs.

Consequences: Recordings never normalize meaningful ordering, event order, error classes, or payload shape.

## ADR-012: Final UI end state retains only necessary islands

Status: accepted (2026-11-26)

Context: Many screens are feasible to port, while dynamic and platform-bound features are not.

Decision: Port feasible screens. Retain islands only for inherently dynamic or platform-bound features.

Consequences: Each screen is evaluated independently against behavior, accessibility, locale, and screenshot gates.

## ADR-013: First milestone targets Linux, web, and Windows desktop

Status: accepted (2026-11-26)

Context: These targets provide the initial production proof without delaying for macOS signing and mobile store/extension work.

Decision: First milestone targets Linux server, web, and Windows desktop. macOS and mobile follow.

Consequences: Later targets require their own packaging, signing, native, and update conformance gates.

## ADR-014: Pin Rust 1.100.0 and edition 2024

Status: accepted (2026-11-26)

Context: Reproducible builds and consistent language behavior are required across unit crates and CI.

Decision: Pin the current stable Rust toolchain, 1.100.0, and edition 2024.

Consequences: Toolchain upgrades are separate reviewed changes.

## ADR-015: No application-level performance regression

Status: accepted (2026-11-26)

Context: A behaviorally correct port can still degrade product latency or throughput.

Decision: Benchmark every unit and require no application-level performance regression.

Consequences: Slower units stay in the source language or are batched/ported with their callers.

## ADR-016: Track critical screenshots with synthetic data

Status: accepted (2026-11-26)

Context: Existing screenshots are documentary and do not enforce visual parity.

Decision: Add tracked screenshot baselines for critical web, desktop, and mobile flows using synthetic data only.

Consequences: Screenshot fixtures contain no production or personal data and are paired with behavior/accessibility checks.

## ADR-017: Do not port JSON-erased runtime semantics as proof-only units

Status: accepted (2026-11-27)

Context: `bounded-event.ts` depends on arbitrary JavaScript serialization hooks, `model-errors.ts` depends on `Error` identity and the clock, and supervisor readiness depends on live HTTP and Docker objects. rust-anything's JSON capture erases those semantics, and none is a hot path.

Decision: Keep these units in TypeScript. A proof-only crate is not progress when the production boundary cannot preserve the contract or the unit cannot meet ADR-015.

Consequences: Revisit only with a serialized boundary whose semantics are explicitly accepted, or when the whole subsystem moves natively in a later wave.

## ADR-018: Version searchable tokens before porting the blind index

Status: accepted (2026-11-28)

Context: Blind-index tokens are produced from Unicode property and case tables. Node 24.15 uses Unicode 17 while Rust 1.100 uses Unicode 18, and stored `INTEGER[]` tokens have no Unicode or token-format version. Newly assigned letters or Han characters can therefore change tokens silently and make existing rows stop matching.

Decision: Keep `searchTerms`, `searchTokens`, and `querySearchTokens` in TypeScript. Before a Rust or replacement token generator ships, store a token/Unicode version and add a rewrite path, or pin the replacement to the exact canonical data version.

Consequences: A token generator is not a portable leaf until its data version is part of the persisted contract. A proof may still be written for research, but it cannot replace the writer.

## ADR-019: Keep the updater URL and git validators in TypeScript

Status: accepted (2026-11-28)

Context: `self-update.ts` is cold code whose value is exact WHATWG URL and JavaScript string semantics on the argv-injection boundary. The official-repository list moves, `isOfficialRepoUrl` embeds it, and the supervisor helpers have no production caller.

Decision: Keep repository URL parsing, identity, official detection, constants, and supervisor helpers in TypeScript. A future port may take only branch, commit, and porcelain validation with an explicit JavaScript-whitespace deny set and UTF-16 lengths.

Consequences: The updater keeps one source of truth for security-sensitive validation until the updater process itself moves to Rust.

## ADR-020: Use external identity providers through generic OIDC

Status: accepted (2026-11-28)

Context: The requested auth provider can front sign-in, but replacing Better Auth would break existing passwords, passkeys, sessions, organizations, SCIM, cookies, and self-hosted operation. Provider-specific Rust auth would also duplicate identity and session rules.

Decision: Keep Better Auth as the sole session and membership authority. External providers, including Clerk, are configured only through the existing generic OIDC path. No vendor-specific code, variable, route, UI copy, or shared contract is added. Rust talks to the guarded Node session sidecar for actor resolution.

Consequences: Any OIDC-capable provider can be used without forking auth. A deployment that does not configure OIDC keeps its existing sign-in methods. Provider-neutrality and self-hosting remain intact.
