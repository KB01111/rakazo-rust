# Authenticated presets route: topology phase

## Goal

Route exact `POST /rpc/capabilities/sourcePresets` through the Rust edge to the Rust API in the disposable topology. The Node auth sidecar remains the identity authority. Everything else stays Node.

## Global constraints

- Topology-only; no production Compose, Caddy, deploy, health-check, or updater change.
- Exact method/path only. No wildcards. Other methods/paths stay Node.
- Better Auth remains the only auth authority; no vendor-specific auth code.
- Synthetic secrets and accounts only.
- Rust 1.100.0; edge remains HTTP/1.1 and streaming-preserving.
- A sidecar outage must return 503, never 401.

## Task 1: Edge route

Add exact route:

```toml
"POST /rpc/capabilities/sourcePresets" = { mode = "on", upstream = "health" }
```

- Match only the exact raw path.
- Decide trailing-slash behavior from Node parity; do not invent it.
- Reject wildcard or other methods.
- Tests: exact success; GET, OPTIONS, `/RPC/...`, trailing slash (per Node), encoded path, and query variants stay Node.
- Preserve raw path/query/headers/body.

## Task 2: Topology services

- Pass a synthetic `RAKAZO_AUTH_SIDECAR_TOKEN` (32+ chars) to both `api` and `api-health` in the topology only.
- Keep production Compose unchanged.
- Ensure `RAKAZO_API_INTERNAL_URL` for `api-health` points at Node `api`.
- The Node sidecar mounts because the token is set.
- Add a health check/depends-on ordering so `api-health` starts after Node API health.

## Task 3: Topology proof

Extend `scripts/edge/topology-proof.mjs` after signup:

1. `POST /rpc/capabilities/sourcePresets` direct to Node with the session cookie and `Origin: BETTER_AUTH_URL`; capture exact body/headers.
2. Same through the edge; assert byte-equal body, status 200, content type, no-store, CORS, build header, and any renewal cookie behavior.
3. No cookie through edge -> 401 with Node envelope.
4. Untrusted Origin through edge -> 403 with Node envelope.
5. Wrong method/path/query -> Node behavior, not Rust.
6. Assert the response body is not the Node CORS marker used by health routing; the presets body is the four-entry fixture.
7. If the sidecar can be made unavailable safely in the topology, assert 503 not 401. Otherwise document that unit tests cover it and do not fake it.
8. Preserve all existing health, claims, signup, RPC, SSE, export, device, and internal-denial steps.

## Task 4: Verification

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
pnpm test:edge-topology --skip-build
rtk pnpm --filter @rakazo/testkit check
rtk pnpm checks
git diff --check
```

Rebuild only the app image if the baked proof or service env changed. If the live gate cannot run, report it blocked; do not fake it.

Update `rust/MAP.md`, `rust/HANDOFF.md`, the topology report, and the plan. Commit only intended files. Do not push. Return status, commit SHA, test summary, and concerns.

## Status (2026-11-28)

- Task 1, edge route: complete. `rust/edge` accepts only exact raw `POST /rpc/capabilities/sourcePresets` as an `on` route. Node parity checked in the oRPC handler: the exact path, the trailing-slash form, and a query string all serve the procedure, while a mixed-case or encoded path does not. The edge therefore owns only the exact raw path; trailing slash and query stay on Node. GET, HEAD, OPTIONS, PUT, PATCH, DELETE, mixed case, encoded paths, dot segments, and wildcards stay on Node.
- Task 2, topology services: complete. The disposable Compose stack sets a dedicated synthetic `RAKAZO_AUTH_SIDECAR_TOKEN` on `api` and `api-health`, keeps `RAKAZO_API_INTERNAL_URL` at `http://api:3100`, and gives `api-health` the same trusted `WEB_ORIGIN` Node uses. `api-health` already waited for Node API health, so that ordering is preserved. Production Compose is unchanged.
- Task 3, topology proof: complete. The proof runs after signup and compares the exact 200 body with Node byte for byte, checks content type, no-store, CORS, credentials, the build header, and renewal-cookie names, then proves the 401 without a session, the 403 for an untrusted Origin, and Node ownership of every non-matching form. It also asserts the body is the four-entry presets fixture, not the health body.
- Task 4, verification: complete. `cargo fmt`, `cargo clippy -D warnings`, and `cargo test --locked` pass for both Rust crates; `pnpm test:edge-topology --skip-build` passed with `ok: true`; `pnpm --filter @rakazo/testkit check`, `pnpm checks` 164/164, and `git diff --check` pass.
- Harness fix: the testkit's `/internal/health` readiness poll and the proof's direct internal-health check use `node:http`, not `fetch`, because Node's `fetch` sends `sec-fetch-mode: cors` and the intentional private-peer guard refuses browser-shaped requests. No product health route or guard changed.
- Sidecar outage: the Compose proof never stops Node, so a live 503 is documented rather than faked. `rust/api/tests/auth_presets.rs` covers the unreachable, malformed, 500, and 503 mapping with `Retry-After: 5`.
