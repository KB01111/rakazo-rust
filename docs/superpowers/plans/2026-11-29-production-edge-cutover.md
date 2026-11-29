# Opt-in production edge cutover

## Goal

Make the proven Rust routes deployable behind the existing production Caddy with no default behavior change, a deploy-time ownership gate, and a one-file rollback. The production Compose and `Caddyfile.prod` stay the default; nothing in this repository moves traffic by itself.

## Routes

Exact raw targets only:

- `GET /health` and `HEAD /health`
- `GET /api/v1/integration-claims` and `HEAD`
- `POST /rpc/capabilities/sourcePresets`
- `POST /rpc/availability/items`
- `POST /rpc/availability/set`
- `POST /rpc/availability/chooseForSpace`

`/ready` stays out of the edge. `Caddyfile.prod` sends it to web today, so it stays web-owned until per-replica readiness is resolved. `/internal/*` stays denied. Every other path, method, query, trailing-slash, encoded, or mixed-case form stays Node or web exactly as today.

## Architecture

- `infra/compose/Caddyfile.edge`: the `Caddyfile.prod` site block with one named `@rust` CEL expression matcher over the raw `{uri}`, not the decoded `{path}`. This keeps queries, trailing slashes, encoded characters, dot segments, and mixed case off the edge without a second matcher. A `handle @rust` before `handle @api` sends the edge first, with `dynamic multi { a edge 3100; a api 3100 }` refreshed every second, `lb_policy first`, `lb_retries 2`, `lb_try_duration 5s`, `lb_try_interval 250ms`, and `fail_duration 2s`. A connection failure is retried against Node inside the try duration; a 5xx from a live edge is never retried. TLS, security headers, access-log redaction, compression, `import api`, and the web fallback are copied unchanged.
- `infra/compose/edge-prod.toml`: `node = "http://api:3100"`, `health = "http://api-health:3110"`, the six exact routes `on`, `/ready` off.
- `infra/compose/edge-prod-off.toml`: the one-config rollback. Same upstreams, every route off.
- `infra/compose/docker-compose.prod.edge.yml`: an overlay on `docker-compose.prod.yml` that adds `api-health` and `edge` (read-only, cap_drop ALL, no-new-privileges, no published port, depends on API health), sets `RAKAZO_AUTH_SIDECAR_TOKEN` and `TRUSTED_PROXIES=caddy,edge` on `api`, and replaces only Caddy's mounted Caddyfile with `Caddyfile.edge` using `volumes: !override`. It also replaces Caddy's entrypoint with `edge-caddy-entrypoint.sh`, which refuses to start when `CADDYFILE_PATH` is set and `EDGE_CADDYFILE_PATH` is not. The base production Compose and `Caddyfile.prod` do not change. `!override` needs Compose 2.24.4 or newer. The base `caddydata` and `caddyconfig` mounts stay.
- The sidecar token is an operator secret (32+ characters), set only when enabling the overlay. Without it, the overlay refuses to start rather than serving Rust 404s for the authenticated routes.
- Images: the application image contains neither `edge` nor `api-health`. The overlay carries `build` targets for source checkouts, with `RAKAZO_EDGE_IMAGE_TAG` and `RAKAZO_API_HEALTH_IMAGE_TAG` defaulting to `local`. A release publishes both under `ghcr.io/kb01111/rakazo/...`; the legacy `ghcr.io/elie222/rakazo/...` mirror remains for installs made before the move. The overlay defaults to the published names and still builds when the image is absent.

## Failover and trust

- Caddy sends an exact Rust target to the edge first and falls back to `api:3100` only when the edge refuses the connection.
- Do not silently retry a 5xx from a live edge: `fail_duration` counts only a failed dial, and the retry loop is not configured with `unhealthy_status`.
- `TRUSTED_PROXIES=caddy,edge` only with the overlay. Caddy sets `X-Forwarded-For {client_ip}`; the edge appends its peer for fallbacks; Node strips trusted hops. A direct request cannot create a client identity.
- The API resolves the trusted-proxy hostnames once and refreshes them every 30 seconds. After first enable or an edge address change, wait or restart the API.
- The edge is one stateless replica in the first cutover. A second replica requires a load balancer and every edge address in `TRUSTED_PROXIES`.

## Deploy gate

`scripts/deploy/edge-production-gate.mjs`:

- Inputs: `EDGE_GATE_PUBLIC_URL`, `EDGE_GATE_NODE_URL`, `EDGE_GATE_ORIGIN`, optional `EDGE_GATE_EXPECTED_BUILD`, and `EDGE_GATE_EXPECT=rust|node`.
- For every exact target, compare the public Caddy response with the direct Node response for status, body bytes, content type, cache, CORS, and the Rust ownership marker. Rust omits Node's `x-voice-id` exposure; the four RPC 401s expose exactly `x-rakazo-build`.
- Cover: `/health` and claims exact bodies and HEAD, presets/items/set/choose no-session 401, untrusted Origin 403, GET/trailing-slash/query/encoded/mixed-case fallbacks on Node, `/ready` not Rust-owned (web today), `/internal/*` 404 publicly with direct Node 200, and a stopped-edge fallback mode. No real session is required.
- Print a concise table to stderr and a public-safe JSON summary to stdout; exit nonzero on mismatch.

Deploy order: rebuild and start `api` with the sidecar, then `api-health` and `edge`, run the direct Node checks inside the gate, switch only Caddy to `Caddyfile.edge`, run the through-Caddy checks. Roll back on failure. The gate always compares direct Node, so its first run after the Caddy switch is the through-Caddy check.

## Rollback

- One file and one Caddy recreate: run base `docker-compose.prod.yml` alone and recreate only Caddy. The edge and `api-health` may keep running; they receive no traffic.
- Alternatively, keep Caddy pointed at the edge and select `edge-prod-off.toml` by recreating only the edge with `RAKAZO_EDGE_ROUTES`. Every route forwards to Node.
- No image rebuild, database migration, or data change is part of either rollback.

## Proof before production

- Validate and adapt `Caddyfile.edge` in the pinned Caddy image.
- Render `docker-compose.prod.edge.yml` with synthetic values (`docker compose config`) and assert the base production file is unchanged when the overlay is absent.
- Add `infra/compose/docker-compose.edge-production-preview.yml`: the topology stack plus `caddy-edge` (Caddyfile.edge, `RAKAZO_HOST=:8080`, host port 3201) and the topology edge using `edge-prod.toml`.
- Add `pnpm test:edge-production` (testkit CLI). It builds stale images, starts base plus overlay, waits, seeds claims, runs the gate through Caddy and direct Node, stops the edge and proves the Node fallback, recreates it at a forced different address for the all-off rollback and again for the live restore, proves the restore returns Rust through the new address, checks the access-log canaries, writes `rust/edge/report/edge-production-proof.json` with `--report`, and always tears down.
- Preserve the existing topology and Caddy-preview gates unchanged.
- Add `scripts/checks/edge-production-config.test.mjs` for the matcher, route tables, overlay hardening, and preview listener.
- `pnpm checks` scans every Caddyfile for `/internal`; `Caddyfile.edge` keeps it absent.

## Verification

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
node --check scripts/deploy/edge-production-gate.mjs
pnpm test:edge-production
pnpm test:edge-production --skip-build --report rust/edge/report/edge-production-proof.json
pnpm test:edge-topology --skip-build
pnpm test:edge-preview --skip-build
rtk pnpm --filter @rakazo/testkit check
rtk pnpm checks
git diff --check
```

If a live gate cannot run, report it blocked. Do not enable the overlay in a real deployment from this repository. Update `rust/MAP.md`, `rust/HANDOFF.md`, `docs/self-host-production.md`, `.env.example`, the release notes for the two new images, and this plan.

## Results

The live preview proof passed on 2026-11-29. The rebuilt images ran:

- Rust mode: 35/35 checks, covering the exact `/health` and claims bodies and HEAD, all four no-session 401s, all four untrusted-Origin 403s, the Node fallback forms, and the API-shaped `/internal/*` 404. Every Rust row carried the ownership marker (no `x-voice-id`; the RPC refusals exposed exactly `x-rakazo-build`).
- Stopped edge: 35/35 checks with `EDGE_GATE_EXPECT=node`; every exact target fell back to Node.
- Restart: 35/35 Rust-owned checks again.
- All-off rollback: recreating only the edge with `edge-prod-off.toml` at a forced different address left Caddy and the edge image unchanged and sent every exact target to Node (35/35). The live restore then recreated the edge at another forced address and returned every exact target to Rust (35/35), proving Caddy refreshed the dynamic upstream.
- Access log: the six redaction classes, `token=REDACTED`, and the synthetic canaries passed.
- Evidence: `rust/edge/report/edge-production-proof.json`.

`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test --locked` pass for `rust/edge` (102 tests) and `rust/api` (133 tests). `node --check`, the testkit typecheck, `pnpm checks` (173/173 on Linux; the POSIX-shell guard and preflight cases skip on Windows), `docker compose ... config`, and `caddy validate`/`adapt` pass. `pnpm test:edge-topology --skip-build` and `pnpm test:edge-preview --skip-build` pass unchanged. `git diff --check` is clean.

## Round 2 review fixes

- `chooseForSpace` now takes the `plugin:<userId>` advisory lock on both sides. Node's transaction locks before `assertOwnSpaces`; Rust's `choose_in_transaction` locks after the tenant context and before the membership read. A Node real-PostgreSQL test holds the same lock in a competing transaction and observes the batch backend waiting on it; a Rust real-PostgreSQL test keeps the choose future pending while the same lock is held and completes it after release. The choose parity script remains byte- and row-equal, and the route stays enabled.
- `Caddyfile.edge` uses `dynamic multi` with `a edge 3100` and `a api 3100` refreshed every second, so a recreated edge at a new address is picked up without a Caddy reload and the API remains the retry fallback. The harness holds every earlier edge address with temporary containers, so both the all-off and live-restore recreates get an address Caddy has never seen. It records both addresses and requires the restore gate to return Rust through the new address.
- A custom or Cloudflare `CADDYFILE_PATH` must be copied with the `@rust` block and selected with `EDGE_CADDYFILE_PATH`; `Caddyfile.cloudflare.edge.example` preserves `trusted_proxies`, `CF-Connecting-IP`, `cloudflare_only`, and the `:80` blocks. The warning appears in the docs, `.env.example`, `Caddyfile.edge`, and the overlay comment. The Caddy entrypoint guard refuses to start the overlay when the base file is set and the edge copy is not, so the warning fails closed.
- The release publish workflow now builds and publishes `edge` and `api-health` with their Dockerfile targets in the validate, native build, Depot, and publish matrices, and the dependency-security scan includes both images. The overlay defaults to `ghcr.io/kb01111/rakazo/edge` and `ghcr.io/kb01111/rakazo/api-health` and keeps the source-build fallback.

### Round 2 results

- `cargo test --manifest-path rust/api/Cargo.toml --locked` with the local database passes, including the plugin-lock wait case.
- `VERIFY_DATABASE=1` on `apps/api/src/spaces/space-availability.postgres.test.ts` passes, including the Node plugin-lock wait case.
- `node --import=tsx --test apps/api/scripts/availability-choose-parity.test.mjs` remains green against local PostgreSQL 18.
- `pnpm test:edge-production` and the `--skip-build --report` run pass the four gates and the forced-address rollback/restore assertions. The final report recorded `172.18.0.8` → `172.18.0.10` → `172.18.0.11` with both forced flags true; evidence is `rust/edge/report/edge-production-proof.json`.
- `pnpm test:edge-topology --skip-build`, `pnpm test:edge-preview --skip-build`, the testkit typecheck, `pnpm checks`, Caddy validation/adaptation, and `docker compose config` remain clean.

## Round 3 review fixes

- The scheduled published-image scan selects tags per image: `app`, `computer`, and `updater` use the latest published release tag (or the moving `edge` tag when no release exists), while `edge` and `api-health` use `edge`. A release that predates the new images can no longer fail the scan on a missing manifest.
- The publish workflow's pull-request path filter includes `rust/edge/**`, `rust/api/**`, and each crate's `Cargo.toml` and `Cargo.lock`, so a Rust-only change validates the Docker targets that copy those crates.
- `infra/compose/edge-caddy-entrypoint.sh` runs before Caddy in the production edge overlay and refuses to start when `CADDYFILE_PATH` is set and `EDGE_CADDYFILE_PATH` is not. The overlay passes both values into the container and mounts the guard; the Cloudflare/custom Caddyfile warning now fails closed.
- `pnpm exec vitest run infra/updater/src/publish-workflow.test.ts` covers the per-image tags and the Rust path filter. The edge production config check covers the guard mount and exercises the guard's refuse/allow branches with a POSIX shell.

## Round 4 review fixes

- The pinned Caddy image has no entrypoint and its `Cmd` starts with `caddy`, so the overlay now supplies an explicit `command: [run, --config, /etc/caddy/Caddyfile, --adapter, caddyfile]`. The guard also strips a leading `caddy` argument, so both the overlay's explicit command and the image's original command shape reach Caddy without repeating the binary name.
- The scheduled scan now checks `docker manifest inspect` for each image/tag before scanning. A missing tag (`no such manifest`, `manifest unknown`, `not found`, or an explicit 404) records a `::warning::` and a job-summary reason, skips the Trivy scan and its artifact upload, and leaves the matrix job green. Any other inspect failure prints the error and fails the job instead of silently skipping the scan.
- The edge production config check passes the real overlay command through a fake `CADDY_BIN` that records the exact argument vector, and covers the leading-`caddy` legacy shape. The publish-workflow test pins the registry preflight, the scan condition, and the artifact condition.
- The pinned Caddy image started with the overlay entrypoint and explicit command in a disposable container, and `validate`/`adapt` passed on `Caddyfile.edge` through the same entrypoint.

## Round 6 review fixes

- The scheduled preflight moved to `scripts/checks/dependency-security-preflight.sh` (POSIX sh). It skips only Docker's exact `no such manifest:` prefix, `manifest unknown`, or a structured manifest-endpoint `404 Not Found` response. Auth, permission, TLS/CA, rate-limit, network, proxy HTML `404 page not found`, missing `docker`, and unknown failures print the captured error and fail with `::error::`.
- `scripts/checks/dependency-security-preflight.test.mjs` runs the real script with a fake `docker` on `PATH` and temporary output/summary files. It covers present, the three missing-manifest forms, auth, TLS, rate limit, proxy 404, unknown, and missing `docker`, and it skips on Windows because it needs `/bin/sh`.
- The publish-workflow test now pins the workflow's invocation of the extracted script instead of checking inline shell text.
