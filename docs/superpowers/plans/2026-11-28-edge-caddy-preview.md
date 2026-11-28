# Caddy-fronted edge preview gate

## Goal

Prove the Rust edge behind Caddy in the disposable Compose stack, with the API trusting the proxy chain and a one-config rollback. This is the recorded next gate before any production traffic can move. Production Compose, the production Caddyfile, deploy scripts, and live traffic stay unchanged.

## Status

Completed 2026-11-28 on the `rust-migration` branch. `pnpm test:edge-preview --skip-build` passed the live routes, the one-config rollback, and the restore; the existing `pnpm test:edge-topology --skip-build` gate also passed unchanged.

Delivered:

- `infra/compose/docker-compose.edge-preview.yml` (preview-only overlay), `infra/compose/Caddyfile.preview`, and `infra/compose/edge-preview-off.toml`.
- `packages/testkit/src/cli/edge-preview.ts`, `scripts/edge/caddy-preview-proof.mjs`, and shared `scripts/edge/edge-proof-helpers.mjs` helpers.
- Evidence in `rust/edge/report/edge-preview-proof.json`.

Deviations from the draft below:

- The preview Caddyfile is `Caddyfile.preview` (the task's requested name), not `Caddyfile.edge-preview`.
- The rollback is selected by `EDGE_PREVIEW_ROUTES=/etc/rakazo/edge-preview-off.toml` and recreating only the edge. The base topology file is the live route table, so the preview adds only the off file and no duplicate on file.
- Caddy resolves `edge` with `dynamic a edge 3100 { refresh 1s }`, so recreating only the edge picks up its new address without restarting Caddy; the proof observed successful requests after the edge address changed.
- Caddy needs `cap_add: NET_BIND_SERVICE` because its image carries that file capability and `no-new-privileges` refuses to exec it otherwise, even on port 8080.
- Each phase clears the disposable `rateLimit` table: Compose gives sequential one-off proof containers the same network address, so the first phase's bucket would otherwise answer 429 before the next phase proved anything. Every phase still proves ten allowed attempts and the eleventh blocked.

### Fix round (2026-11-28)

The first live run passed but did not prove client identity, and its public evidence carried synthetic account identifiers. The gate now:

- Restarts the API after Caddy and the edge are up, and again after each edge recreate. The API caches trusted-proxy hostnames for 30 seconds and set that cache even when its startup lookup failed, so without the restart the whole Caddy chain could bucket as the edge address while the old 10-then-429 step still passed. A production rollback that changes the edge address needs the 30-second trusted-proxy refresh or an API restart. Caddy is configured with `refresh 1s`; the proof observed successful requests after the edge address changed without recreating the Caddy container. The route-file switch still needs no image rebuild or Caddy rewrite.
- Adds two controls that fail under the wrong trust setting. Eleven direct requests to the API loopback, each with a different spoofed `X-Forwarded-For` and the same email, must share one bucket (ten `401`, then `429`); under trust-all the eleventh would stay `401`. One failed sign-in through Caddy from the long-lived API container, with a different email, must stay `401` after the proof container's bucket is exhausted; trusting no forwarded hop would bucket both Caddy clients as the edge address and answer `429`.
- Captures the edge address before and after each recreate. If Docker reuses it, a temporary project-scoped container holds the old address on the Compose network while the edge starts, so both Caddy's dynamic refresh and the API's renamed trust entry are actually exercised. The holder is removed in `finally`.
- Asserts both signup cookies and their attributes: `better-auth.session_token` is HttpOnly, Path=/, SameSite=Lax; `rakazo_last_sign_in` is present, Path=/, SameSite=Lax, and not HttpOnly.
- Compares the Caddy ZIP with a second direct-Node export: entry counts, each non-manifest entry's uncompressed bytes and central-directory CRC32/size, and the manifest after removing `exportedAt`.
- Reports measured statuses, addresses, and payload flags instead of `oneClientBucket: true`, and keeps emails, user IDs, and space IDs out of the report and stderr.

## Global constraints

- Preview/topology only. No production Caddy route, production Compose, deploy change, or live traffic.
- Caddy remains the public TLS/HTTP2 terminator in production; this gate uses an internal HTTP listener because TLS is already Caddy's proven surface and is not the new risk.
- The edge stays transport-only. Caddy owns compression, security headers, access logs, and TLS.
- `TRUSTED_PROXIES=caddy,edge` only in the preview stack. Spoofed forwarding headers must not create new client identities.
- Synthetic accounts, cookies, tokens, and data only.
- No vendor-specific auth code. Better Auth remains the only session authority.
- Rust 1.100.0; exact raw routes stay exact.

## Task 1: Preview stack

Add `infra/compose/Caddyfile.edge-preview` and a preview Compose file or profile.

- Caddy listens on `:8080` inside the stack and proxies everything to `edge:3100`.
- `flush_interval -1` for streaming responses; default upgrade handling stays on.
- Preserve the existing access-log redaction rules by importing the same fragment or copying the pinned filters.
- Publish a host port only for the gate; no production hostname.
- The API receives `TRUSTED_PROXIES=caddy,edge` in this stack only.
- Keep `api-health`, `edge`, `api`, `web`, `postgres`, `worker`, and `supervisor` wiring intact.

Done: the overlay merges on top of `docker-compose.topology.yml` and publishes `127.0.0.1:${EDGE_PREVIEW_PORT:-3200}:8080`. The API alone gets `TRUSTED_PROXIES=caddy,edge`; the API and `api-health` share the preview origin. `Caddyfile.preview` copies the production access-log filters verbatim and adds `flush_interval -1` and `header_up X-Forwarded-For {client_ip}`.

## Task 2: Preview proof

Extend the testkit with `pnpm test:edge-preview --skip-build` (or a documented flag) that runs the existing proof through Caddy.

Required steps:

1. `GET /health` through Caddy returns the exact Rust body; `GET /ready` returns the exact Rust body.
2. Signup through Caddy returns both cookies with the existing attributes.
3. Cookie RPC and SSE through Caddy, including flush timing and live frames.
4. ZIP export through Caddy returns the same bytes and `no-store`.
5. Device WebSocket upgrade through Caddy, ping/pong, and revocation.
6. `/internal/health` through Caddy is 404 from the edge; the direct API health endpoint still answers.
7. Client-IP trust: a spoofed `X-Forwarded-For` chain through Caddy does not change the API's client identity. Prove it with the sign-in rate limiter: repeated failures from one chain hit 429, and the spoofed hops did not reset the limit. Run this last.
8. All existing topology steps still pass.

Done: `scripts/edge/caddy-preview-proof.mjs` runs in full or quick scope against `PREVIEW_EXPECT=rust|node`, reuses `proveSourcePresets` and the shared `edge-proof-helpers.mjs` transport helpers, and reports canaries for the access-log check. The sign-in limiter was available (`NODE_ENV=production`, database storage): ten failed sign-ins with different spoofed `X-Forwarded-For` values shared one bucket, the eleventh was 429 with `X-Retry-After`, and a direct request from the API container (a different client address) was 401, not blocked. `/health` and `/ready` exact bodies, claims byte parity, signup cookies, authenticated RPC, SSE initial plus live frames, ZIP bytes, and the device upgrade/ping-pong/revocation all passed through Caddy.

## Task 3: One-config rollback

- Add an `edge-preview-off.toml` (or equivalent) with every route `off` and the same upstream names.
- Prove that restarting the edge with the rollback config sends `/health`, `/ready`, and every previously Rust-owned route back to Node with Node's bodies and headers.
- Prove the switch needs only the one mounted route file (no image rebuild, no Caddy rewrite).
- Document the exact rollback command and expected markers.

Done: `edge-preview-off.toml` keeps the same `[upstreams]` and marks all four routes `off`. The gate asserts the Caddy container ID and the edge image ID stay unchanged while the edge container is recreated, then the node-mode full proof reports Node ownership for `/health`, `/ready`, claims, and presets; restoring the default route table brings Rust ownership back.

```sh
EDGE_PREVIEW_ROUTES=/etc/rakazo/edge-preview-off.toml \
  docker compose -p <project> \
    -f infra/compose/docker-compose.topology.yml \
    -f infra/compose/docker-compose.edge-preview.yml \
    up -d --no-deps --force-recreate edge
```

## Task 4: Verification

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
node --check scripts/edge/*.mjs
rtk pnpm --filter @rakazo/testkit check
pnpm test:edge-preview --skip-build
rtk pnpm checks
git diff --check
```

If the live gate cannot run, report it blocked; do not fake it. Do not modify the production Caddyfile, production Compose, deploy scripts, or health checks.

Update `rust/MAP.md`, `rust/HANDOFF.md`, `rust/research/api-edge.md` rollout notes, and this plan. Commit only intended files. Do not push. Return status, commit SHA, test summary, proof markers, and concerns.
