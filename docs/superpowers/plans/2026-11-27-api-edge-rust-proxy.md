# Rust API edge proxy

## Goal

Build the Wave 0 transport-only Rust HTTP/1.1 edge in `rust/edge`, with offline conformance and topology-only deployment. It must preserve the existing Node API byte, streaming, cookie, and WebSocket behavior. It must not receive production traffic until topology and preview proofs pass.

Design: `rust/research/api-edge.md`.

## Global constraints

- Caddy remains the public TLS/HTTP2 terminator.
- Edge is HTTP/1.1 only. No TLS, compression, CORS, or body interpretation.
- Default route mode is `off` (proxy). Only `off` is implemented.
- Preserve raw method, path, query, body bytes, status, and all end-to-end headers.
- Append one peer address to `X-Forwarded-For`; never trust or rewrite the incoming chain.
- Preserve every `Set-Cookie` response header separately.
- Stream request and response bodies. Never buffer them.
- Tunnel only `GET /api/devices/connect` upgrades. Deny `/internal/*` and all other upgrades.
- Never retry after response bytes may have reached the client.
- No unsafe. No `unwrap`/`expect`/`panic!` outside tests.
- Rust 1.100.0 locally, `rust-version = "1.97"`, edition 2024.
- Synthetic fixtures only. No fixed ports or sleep-based assertions.
- No production compose or traffic change in this unit.

## Task 1: Crate and config

Create `rust/edge` as an isolated package with `[workspace]`.

Files:

- `Cargo.toml`, `Cargo.lock`, `.gitignore`
- `src/main.rs`
- `src/config.rs`
- `src/headers.rs`
- `src/upstream.rs`
- `src/proxy.rs`
- `src/upgrade.rs`
- `src/shutdown.rs`

Configuration:

```text
RAKAZO_EDGE_LISTEN=0.0.0.0:3100
RAKAZO_EDGE_UPSTREAM=http://api:3100
RAKAZO_EDGE_ROUTES=optional TOML path
RAKAZO_EDGE_CLIENT_IP_HEADER=x-forwarded-for
```

`--check` validates configuration and exits.

Routes TOML:

```toml
[routes]
"GET /health" = "off"
"/api/*" = "off"
```

Only `off` is accepted. `shadow`, `canary`, and `on` must fail startup with a clear error.

Tests first:

- missing/invalid upstream fails
- invalid listen address fails
- invalid mode fails
- unknown route key fails
- `--check` succeeds for a valid file

## Task 2: Request and response forwarding

Implement one proxy handler with raw URI passthrough.

Rules:

- Copy end-to-end request headers; strip hop-by-hop and `Connection` tokens.
- Preserve `Host` with `set_host(false)`.
- Append the TCP peer to XFF.
- Stream the request body, including chunked and `Content-Length`.
- Preserve `Content-Length`; strip `Transfer-Encoding`.
- Stream the response body.
- Preserve every `Set-Cookie` separately.
- `HEAD`, `204`, `304`: no body.
- Upstream failure before response bytes: 502.
- Failure after response headers: destroy the client response.
- Client disconnect drops the upstream task.

Tests first:

- method, raw URI, status, body echo
- duplicate headers and header casing
- spoofed XFF chain
- hop-by-hop removal including tokens named by `Connection`
- two `Set-Cookie` values, one with `Expires`
- SSE first chunk before completion
- 20 MiB request body and chunked request
- large NDJSON/ZIP stream first chunk before end
- client abort cancels upstream
- `HEAD`, `204`, `304`
- `Expect: 100-continue`
- conflicting `Content-Length` and `Transfer-Encoding`
- `QUERY` and extension methods
- raw paths: `%2F`, `//`, trailing `?`, encoded `..`
- upstream refused; mid-body drop
- keep-alive reuse and idle timeout

## Task 3: Upgrade tunnel

Implement a dedicated connection for exact device upgrades:

- Open a `TcpStream`, `hyper::client::conn::http1::handshake`, `.with_upgrades()`.
- Forward authorization, origin, cookie, `Host`, `sec-websocket-*`, `Connection`, `Upgrade`, and appended XFF.
- On 101, forward handshake headers and `copy_bidirectional`.
- On 401, forward status, headers, and body, including `x-rakazo-device-revoked`.
- Wrong path or any other upgrade: 404.

Tests first:

- 101 handshake and bidirectional bytes
- half-close
- 401 response
- revocation header
- wrong path 404
- upstream abort closes both sides

## Task 4: Shutdown and denial

- SIGTERM stops accepting, closes idle connections, lets requests finish, and drops streams/upgrades at 30 seconds.
- `/health` and `/ready` are proxied.
- `/internal/*` returns 404 at the edge.
- JSON logs redact query strings, cookies, authorization, and WebSocket headers.

Tests first:

- ordinary request completes during shutdown
- new connection refused after shutdown starts
- stream is cut at the deadline
- `/internal/health` is 404
- logs contain no secret values

## Task 5: Mechanical and Node conformance

Add `scripts/checks/edge-no-body-buffering.test.mjs` rejecting `collect`, `to_bytes`, `serde_json`, or equivalent buffering in `rust/edge/src/proxy.rs`.

Add `scripts/edge/parity.test.mjs` using `node:http` fixtures. Skip unless `EDGE_BIN` is set. Cases:

- two cookies with `Expires`
- SSE flush timing
- `checkContinue`
- upgrade echo
- 401 upgrade with revocation header
- slow headers and abrupt disconnect

## Task 6: Packaging and CI

- Add an edge stage to the Dockerfile using `rust:1.100-bookworm` and `cargo build --release --locked`.
- Add a topology-only compose service with no published port, `read_only`, `cap_drop: ALL`, and `no-new-privileges`.
- Add `**/target` to `.dockerignore`.
- Add a `rust-edge` job to both `.github/workflows/test-suites.yml` and `.depot/workflows/test-suites.yml`, and add it to the required `checks` job.
- Add `cargo-deny` configuration and dependency-audit coverage.
- Do not change production compose or Caddy routing.

## Task 7: Verification and checkpoint

Run:

```sh
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
cargo build --manifest-path rust/edge/Cargo.toml --release --locked
EDGE_BIN=<built binary> node --test scripts/edge/parity.test.mjs
node --test scripts/checks/edge-no-body-buffering.test.mjs
pnpm checks
git diff --check
```

## Wave 0 status (2026-11-27)

Tasks 1 through 6 are implemented and verified offline. No production traffic path exists.

- Crate: `rust/edge`, isolated `[workspace]`, edition 2024, `rust-version = "1.97"`, built with Rust 1.100.0.
- Native tests: 81 pass on Windows and 82 on Unix, where the SIGTERM process test runs. The suites cover config/route rejection, header and cookie fidelity, raw paths, streaming, abort cancellation, malformed framing normalization, upgrade tunnel behavior, and shutdown.
- Review fixes: the `/internal` check normalizes dot segments and decodes unreserved percent encodings without changing the forwarded path; non-Unicode environment values and arguments return configuration/usage errors; transient accept errors continue, descriptor exhaustion backs off, and only fatal listener errors stop the loop; the CLI tests clear all four edge variables.
- Node parity: 6/6 cases pass with `EDGE_BIN` set; the script skips without it.
- Mechanical check: `scripts/checks/edge-no-body-buffering.test.mjs` passes; repository checks are 161/161.
- Verification commands: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --locked`, `cargo build --release --locked`, Node parity, the no-buffering check, `pnpm checks`, and `git diff --check` all pass.
- Packaging: Dockerfile `edge` stage on `rust:1.100-bookworm`; topology Compose `edge` service with no published port, `read_only`, `cap_drop: ALL`, and `no-new-privileges`; `cargo-deny` in both CI workflow copies and dependency security. Production Compose and Caddy routing are unchanged.
- Known difference: Hyper uses chunked framing and removes `Content-Length` when both `Content-Length` and `Transfer-Encoding` arrive; Node rejects the request. The edge never forwards both framings.
- Live host proof (2026-11-28): a real API with PostgreSQL 18 ran behind the edge at a real edge origin. Signup returned two `Set-Cookie` lines, RPC succeeded, SSE delivered ten initial signal types and two live preference frames, export returned a 761-byte ZIP with `no-store`, and the device socket upgraded to 101 with ping/pong and then 401 `session-ended` after sign-out. `/internal/health` and `/%69nternal/health` returned 404 through the edge while the direct API returned 200. Evidence: `rust/edge/report/topology-proof.json`.
- Remaining gate: run the Compose `test:edge-topology` command once with prebuilt images; production needs the edge in `TRUSTED_PROXIES` and a one-config rollback.
