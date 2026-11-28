# Rust authenticated-route boundary

## Verdict

Conditional GO for a guarded Node session sidecar and one authenticated route as a topology/preview proof. NO-GO for production traffic until the edge production gate, parity matrix, secret provisioning, and rollback exist.

The design reuses Better Auth's one session implementation. Rust never parses cookies, decodes bearers, reads auth tables, or decides identity.

```text
client -> Rust route -> POST /internal/auth/session -> requestSession()
                                                   -> Better Auth getSession
                                                   -> requireMembership
```

Node is the only auth authority. Rust renders the route body.

## Existing contract to preserve

- `requestSession` calls `auth.api.getSession({headers, returnHeaders:true})`, then `requireMembership(prisma, session.user, x-rakazo-space-id, session.session)`.
- Only `IsolationError` means no actor. Every other failure stays a server error.
- Renewal cookies are returned only for names present in the incoming Cookie header.
- Production may use `__Secure-better-auth.session_token`; Rust must never name a cookie.
- Bearers are signed (`requireSignature: true`); unsigned tokens are refused.
- Deactivated users and messaging addresses yield no session.
- `requireMembership` opens/pins the session organization when no Space is named.
- `isDeploymentOwner` is always false for actors.
- 401 triggers client sign-out flows, so a sidecar outage must never be 401.
- `/internal/*` is denied by the edge and unrouted by Caddy.

## Sidecar

`POST /internal/auth/session`.

Request headers allowed from Rust:

```text
x-rakazo-sidecar-token
cookie
authorization
origin
x-rakazo-space-id
x-rakazo-client-build
content-type: application/json
content-length: 0
```

No body. No forwarded/proxy/browser headers.

Responses:

| Status | Body | Public mapping |
| --- | --- | --- |
| 200 | `{"actor":{...},"sessionId":"..."}` | serve |
| 200 | `{"actor":null}` | 401 |
| 403 | `{"refusal":"origin"}` | 403 |
| 426 | `{"refusal":"client_update"}` | 426 |
| 503 | `{"refusal":"outage"}` + `Retry-After: 5` | 503 |
| 500 | `{"refusal":"error"}` | 500 |
| 404 | none | 503 |

Every response gets `cache-control: no-store`, CORS headers, `x-rakazo-build` when available, and renewed `set-cookie` values.

Order:

1. Guard: POST, empty body, valid dedicated token, private peer, no forwarding/browser headers. Any failure -> 404.
2. Client build -> 426.
3. Cross-site cookie -> 403.
4. `requestSession(c.req.raw)`.
5. `{actor, sessionId}` or `{actor:null}`.
6. Let other errors propagate.

## Security

- New `RAKAZO_AUTH_SIDECAR_TOKEN`, dedicated, >=32 chars, not reused from auth/encryption/supervisor/screen/updater secrets.
- Constant-time compare.
- Private socket peer only; IPv4-mapped unmapping; in-process allowed for tests.
- Reject `forwarded`, `x-forwarded-*`, `x-real-ip`, and `sec-fetch-*`.
- Empty body only.
- Mount only when configured; otherwise 404.
- Add to `SESSIONLESS_ROUTES`.
- Never log the token. Log outcome/duration/actor ids only.
- Mechanical check: no Caddyfile or edge route publishes `/internal`.

## First route

Recommended: `POST /rpc/capabilities/sourcePresets`.

- Authenticated, no input, no DB, no write, no external call.
- Returns the four `MCP_SOURCE_PRESETS`.
- Exercises build check, CSRF, session/membership, body discard, ORPC envelope, CORS, no-store, renewal.
- Presets become a second copy; pin with a Node/Rust byte parity test.

Exact success: `200 {"json":[four entries]}` with `content-type: application/json`, `cache-control: no-store`, CORS, optional build header, optional renewal cookies.

Refusals: 401, 403, 426, 413, 500, 503. Freeze exact ORPC 503/500/413 envelopes from a real Node run.

## Rust verifier

- Config: `RAKAZO_AUTH_SIDECAR_TOKEN` >=32, `RAKAZO_API_INTERNAL_URL`; redact.
- `reqwest` client with `.no_proxy()`, no redirects, 3s timeout, bounded body.
- Copy only the allowed client headers plus sidecar token.
- Preserve every `Set-Cookie` in order.
- Mapping: 200 actor -> serve; 200 null -> 401; 403/426 relay; 404/401/unexpected/503 -> 503 + Retry-After; 500 -> 500; malformed/timeout/refused -> 503.
- Rust never parses cookies or bearer tokens.
- Route mounted only when the sidecar token is configured.

## Tests

Node:

- guard: missing/wrong token, forwarded headers, browser headers, wrong method, body, non-private peer
- cookie actor, bearer actor, foreign Space, no membership, signed-out, deactivated
- renewal exactly for incoming names; present on `actor:null`
- no token in body
- no-store
- 426, 403
- DB outage 503 + Retry-After
- `/rpc/me` and sidecar renewal parity
- raw-route anonymous check

Rust:

- actor/null/403/426/404/503/500/timeout/malformed/oversized mapping
- header allowlist, no forwarding/proxy
- multiple Set-Cookie order
- exact 401/403/426/503/500 envelopes and success bytes
- HEAD/unknown path 404
- no body buffering
- parity fixtures from Node
- topology: signup, 200, no cookie 401, untrusted origin 403, renewal, sidecar stop -> 503 not 401, OPTIONS stays Node

## Phases

1. Node sidecar, no traffic.
2. Rust verifier + presets route offline.
3. Topology proof through the edge.
4. Preview with metrics and a one-config rollback.
5. Production only after the edge production gate and a user checkpoint.

## Known differences

- Sidecar connection failure returns 503 without CORS/build headers.
- Oversized/chunked body may have a simpler 413 message.
- Malformed `{"json":...}` envelope must be fixture-pinned.
- Header order may differ.
- First request may pin `activeOrganizationId` in the session, as Node does.

## Optional identity providers

Any optional identity provider is configured through the existing generic OIDC path. No vendor-specific variable, branch, icon, or shared-code name is added. A session from any provider is an ordinary Better Auth session, so the sidecar is provider-independent.
