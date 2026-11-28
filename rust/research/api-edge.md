# API edge Rust proxy

Scope research for Wave 0. No production traffic moves in this unit.

## Verdict

Build a transport-only HTTP/1.1 proxy crate and offline conformance harness. It can be built and tested without PostgreSQL. It must not sit in front of production traffic until topology and preview proofs pass.

The existing API is Node HTTP/1.1 behind Caddy, with one WebSocket upgrade path, POST-based SSE, multiple `Set-Cookie` headers, and a client-IP trust model that breaks if a new hop is added without configuration.

## Shape

One binary behind Caddy:

- Caddy keeps TLS, ACME, HSTS, compression, security headers, access-log redaction, least-conn, and dial retry.
- The edge listens on `3100`, proxies to `api:3100`.
- The API keeps its port, health check, PID 1, and `SIGUSR2` drain behavior.
- First deployment target is topology/preview, then production only after gates.
- Do not replace Caddy in Wave 0.

Crate layout:

```text
rust/edge/
  Cargo.toml          # isolated [workspace]; package rakazo-edge; edition 2024; rust-version 1.97
  Cargo.lock
  .gitignore
  src/main.rs
  src/config.rs       # env, optional routes file, RouteMode, --check
  src/proxy.rs
  src/upgrade.rs
  src/headers.rs
  src/upstream.rs
  src/shutdown.rs
  tests/{streaming,cookies,upgrade,headers,routes,shutdown}.rs
```

Dependencies: `axum` HTTP/1 only, `hyper`/`hyper-util`, `http-body-util`, Tokio, serde/TOML for config only, tracing. No TLS, compression, or JSON request parsing.

Use `[workspace]` in `rust/edge/Cargo.toml` so the standalone unit crates are not absorbed.

## Forwarding rules

1. HTTP/1.1 only, `TCP_NODELAY`, 60-second header-read timeout, no body or response timeout, keep-alive.
2. Route on raw method and path. Default `off` means proxy. No query/body/cookie parsing.
3. Upstream URI is `http://<upstream><original path and query>`. Do not decode, normalize, or rewrite; preserve `%2F`, `//`, trailing `?`.
4. Copy request headers except hop-by-hop and headers named by `Connection`. Preserve `Host` (`set_host(false)`).
5. Append the TCP peer to `X-Forwarded-For`; never trust or replace the incoming chain. Do not add `X-Forwarded-Proto` or `X-Forwarded-Host`.
6. Strip `Transfer-Encoding`; keep `Content-Length`; stream bodies without buffering.
7. Copy response status and all headers except hop-by-hop. Preserve `Content-Length`; drop upstream `Transfer-Encoding`; append each `Set-Cookie` separately.
8. `HEAD`, `204`, `304`: no body, preserve headers. `101`: copy handshake headers and splice bytes.
9. Failure before response bytes: 502. Failure after headers: destroy the client connection. Never retry after bytes may have reached Node.
10. Client disconnect drops the upstream request/response so Node aborts work.

## Upgrade tunnel

Only `GET /api/devices/connect` with `Connection: Upgrade` and `Upgrade: websocket`; all other upgrades get 404.

- Open a dedicated `TcpStream`, `hyper::client::conn::http1::handshake`, send authorization, origin, cookie, `sec-websocket-*`, `Connection`, `Upgrade`, `Host`, and appended XFF.
- Run with `.with_upgrades()`.
- On 101, return 101 with upgrade headers, take both upgrades, `copy_bidirectional`.
- On 401, forward status, headers, and body unchanged, including `x-rakazo-device-revoked`.
- No frame parsing, masking, ping/pong, or extension handling.

## Timeouts and shutdown

- Upstream idle pool 90 seconds; Node's keep-alive is 125 seconds.
- Connect timeout ~5 seconds; no response timeout.
- SIGTERM: stop accepting, close idle connections, let ordinary requests finish, drop streams/upgrades at the 30-second grace deadline.
- `/health` and `/ready` are proxied, never synthesized.

## Route modes

```rust
enum RouteMode { Off, Shadow, Canary, On }
```

Wave 0 implements only `off`. `shadow`, `canary`, or `on` with a route entry must fail startup clearly. The parser and `--check` land now so later switches are config changes.

Add `scripts/checks/edge-no-body-buffering.test.mjs` to reject `collect`, `to_bytes`, or `serde_json` in the forwarding module.

## Headers

Pass request headers used by the API: authorization, cookie, origin, referer, host, user-agent, accept, accept-language, accept-encoding, content-type, content-length, conditional headers, range, trace headers, `x-request-id`, `x-rakazo-*`, `sec-websocket-*`, upgrade, connection.

Special:

- Append XFF, never replace.
- Pass the configured client-IP header untouched.
- Strip `Expect` or forward and test `100-continue`.
- Drop hop-by-hop and `Connection` tokens: connection, keep-alive, proxy-connection, transfer-encoding, te, trailer, proxy-authenticate, proxy-authorization, upgrade except the matching tunnel.
- Do not decompress or reserialize; signatures and ZIP imports depend on exact bytes.

Response:

- Preserve every `Set-Cookie` separately; never join.
- Preserve `set-auth-token`, `x-rakazo-build`, `x-voice-id`, `x-rakazo-device-revoked`, `retry-after`, cache, content, location, etag, range, CORS, trace, and security headers.
- Never add CORS, compression, security, or `Server` headers.
- For 101, copy handshake headers only.

## Routes

Proxy everything received, with these exceptions:

- Device upgrade: tunnel only the exact path; other upgrades 404.
- `/internal/*`: 404 at the public edge.
- `/health`, `/ready`: proxy.
- `OPTIONS`: proxy.
- Extension methods including `QUERY`: proxy.
- Preserve raw path and query.

## Offline tests

Use synthetic upstreams on port 0; no fixed ports or sleep assertions.

Cover:

1. Status, headers, body echo; method/URI/header fidelity.
2. Hop-by-hop removal including `Connection` tokens.
3. XFF append with spoofed chain; configured IP header unchanged.
4. Multiple `Set-Cookie` raw lines, including an `Expires` comma.
5. SSE first chunk before completion; cancellation observed upstream.
6. Large ZIP/NDJSON stream first chunk before end; client abort.
7. 20 MiB request body, `Content-Length`, chunked request.
8. `HEAD`, `204`, `304`.
9. `Expect: 100-continue`; conflicting content length/transfer encoding.
10. `QUERY` and extension methods.
11. Path fidelity: `%2F`, `//`, trailing `?`, encoded `..`.
12. Upgrade 101 handshake, bytes, half-close, abort.
13. Upgrade 401 with revocation header; wrong path 404.
14. Upstream refused: 502; mid-body drop: truncation.
15. Route parser: default off; unknown mode fails; unsupported modes fail; `--check`.
16. Shutdown: stop accepting, ordinary finish, streams close at deadline.
17. Keep-alive reuse; idle timeout below 125 seconds.
18. 12 KiB cookie header and ~150 headers.

Node parity script `scripts/edge/parity.test.mjs` with `node:http` fixtures:

- two cookies, one with `Expires`;
- SSE flush timing;
- `checkContinue`;
- upgrade echo;
- 401 upgrade response with revocation header;
- slow headers and abrupt disconnect.

Run only with `EDGE_BIN` set; skip otherwise.

## Build and CI

- Dockerfile edge stage: `rust:1.100-bookworm`, `cargo build --release --locked`, copy binary.
- Compose edge service in topology only, `read_only`, `cap_drop: ALL`, `no-new-privileges`, no published port.
- Add `**/target` to `.dockerignore`, `rust/edge/.gitignore`, image path filter.
- Add `rust-edge` job to both `.github/workflows/test-suites.yml` and `.depot/workflows/test-suites.yml`; add to `checks` needs.
- `cargo fmt --check`, `clippy -D warnings`, `test --locked`, `build --release --locked`, `cargo deny`, Node parity.
- Add lock to dependency security.
- Deny `unwrap_used`/`expect_used`/`panic` in non-test builds; no unsafe.

## Risks

- P0 client-IP trust: new hop must be in `TRUSTED_PROXIES`; test spoof chain.
- P0 `/internal/*` must be denied at the public edge.
- P1 Caddy least-conn/drain is lost behind one edge; trial with one API replica or implement failover.
- P1 keep Caddy for TLS/HTTP2; Node `ws` cannot do RFC 8441.
- P1 real app needs PostgreSQL; use topology/preview for cookie/SSE/upgrade proof.
- P1 first Rust CI/build surface and multi-arch cost.
- P2 hyper is stricter than Node/llhttp; test malformed requests.
- P2 header case and chunk boundaries are not byte-identical; gate on status/header values/body bytes/stream timing.
- P2 compression/security headers/log redaction stay with Caddy.

## Acceptance gates

1. Crate, forwarding, tunnel, route parser, `--check`, JSON logs with URI redaction.
2. Offline Rust tests and Node parity green without a database.
3. Mechanical no-buffering check and CI job in both workflow copies.
4. Dockerfile/compose topology wiring.
5. Topology run with signup cookies, RPC SSE, ZIP export, and device socket.
6. Preview complete (2026-11-28) through a preview-only Caddy listener, with `TRUSTED_PROXIES=caddy,edge` and a live one-config rollback. The production trial still needs production Caddy routing, a deploy health gate, and a rehearsed rollback before any traffic moves.

## Caddy preview result (2026-11-28)

`pnpm test:edge-preview --skip-build` passed. A preview-only Compose overlay puts Caddy on `:8080` in front of `edge:3100` with `flush_interval -1`; the API alone trusts `caddy,edge`; the preview has its own project and default port 3200. Through Caddy the proof returned the exact Rust `/health` and `/ready` bodies with no Node CORS, claims byte-equal to Node, presets `200` byte-equal with `401`/`403`, both signup cookies, an authenticated `me`, SSE initial and live frames, a ZIP whose entry count and payloads matched a direct Node export, a `101` device upgrade with ping/pong and a `session-ended` revocation, and `/internal/*` 404. Ten failed sign-ins with different spoofed `X-Forwarded-For` values shared one bucket and the eleventh was 429. Two controls make that meaningful: eleven direct requests to the API loopback with different spoofs shared one bucket (ten 401, then 429), which fails under trust-all, and a second Caddy client from the API container stayed 401 after the proof bucket was exhausted, which fails if the API trusts no forwarded hop. The harness restarts the API after Caddy and the edge exist and after every edge recreate, because the API caches trusted-proxy hostnames for 30 seconds while it started before them. The Caddy access log kept production's redaction classes: synthetic canaries in Cookie, Authorization, Referer, and a token URI never appeared, and the export token was `token=REDACTED`.

Rollback: `edge-preview-off.toml` sets every route off with the same upstream names. `EDGE_PREVIEW_ROUTES` plus recreating only the edge sent `/health`, `/ready`, claims, and presets back to Node with Node's bodies and headers while the Caddy container ID and edge image ID stayed unchanged. The gate captures the edge address before and after each recreate and holds the old address with a temporary container when Docker would reuse it, so Caddy's dynamic upstream and the API's trust entry are actually refreshed; the API is restarted after each recreate. A production rollback that changes the edge address therefore needs the 30-second trusted-proxy refresh or an API restart. Caddy is configured with `refresh 1s`, and the proof observed successful requests after the address changed without recreating the Caddy container. Removing the variable and recreating the edge restored Rust ownership. Evidence is `rust/edge/report/edge-preview-proof.json`; the existing `pnpm test:edge-topology --skip-build` gate still passes.

Remaining production risk is not the transport surface but deployment wiring: a production Caddy route to the edge, `TRUSTED_PROXIES=caddy,edge`, a rollback that does not require an image rebuild, a trusted-proxy refresh or restart when the edge address changes, and monitoring that distinguishes Rust from Node ownership.
