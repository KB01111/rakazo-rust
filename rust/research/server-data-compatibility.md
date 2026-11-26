# Read-only Rust migration research

## Bottom line

If Rakazo proceeds with Rust, the lowest-risk sequence is:

1. Put an **Axum/Hyper Rust edge** in front of the existing Node API.
2. Initially proxy every route, including streaming responses and WebSocket upgrades, without interpreting business payloads.
3. Move bounded, well-specified islands into Rust behind per-route kill switches.
4. Keep **Better Auth/SCIM**, **Hono/oRPC**, **Prisma extensions**, and the **Graphile Worker host** in Node until their behavior has independent conformance coverage.
5. Preserve the current database schema, wire formats, encrypted formats, and public configuration semantics. Do not combine the runtime migration with oRPC, Better Auth, Prisma, or Graphile upgrades.

This is a recommended sequence, not a final migration decision.

The underlying research was read-only. No tests were run. The repository was clean before this report was written.

---

## Verified baseline

The repository currently pins:

- Hono `4.13.17`
- oRPC client/server `1.16.2`
- Prisma, Prisma Client, and `@prisma/adapter-pg` `7.10.1`
- `pg` `8.23.1`
- Graphile Worker `0.18.0`
- Better Auth, Expo, Passkey, and SCIM packages `1.7.18`
- `@better-auth/utils` `0.5.1`
- `better-call` `1.4.5`

Evidence:

- `apps/api/package.json`
- `apps/web/package.json`
- `packages/db/package.json`
- `packages/adapters/package.json`
- `packages/auth/package.json`
- `pnpm-lock.yaml`

PostgreSQL compatibility must cover both:

- PostgreSQL 18 in current CI and production Compose.
- PostgreSQL 16 in the desktop native stack and compatibility images.

Evidence:

- `.github/actions/start-postgres/action.yml:4-7`
- `infra/compose/docker-compose.yml:347-354`
- `infra/compose/docker-compose.prod.yml:356-363`
- `apps/desktop/src/main/this-computer/native-stack.ts:53-57`

There is no `Cargo.toml` or `Cargo.lock` in the repository. Rust crate versions below are current candidates, not repository-pinned choices.

---

# Recommended architecture

## Traffic flow

- Client reaches the Rust edge first.
- The edge owns transport concerns: TLS termination if desired, HTTP routing, body streaming, CORS parity, client-IP propagation, request limits, observability, and kill switches.
- The edge proxies to the existing Node API for all routes at first.
- Node API continues to own Better Auth, SCIM, oRPC, Prisma, domain transactions, raw HTTP routes, and account import/export.
- Node worker continues to own Graphile Worker, task executors, retries, named-queue ordering, and dead-job handling.
- Rust islands connect directly to PostgreSQL only where they own the complete operation and can reproduce authorization, RLS, encryption, sanitization, and transaction semantics.
- Internal Rust-to-Node endpoints stay on a private interface and use separate service authentication. They must not become public routes.

## Initial route ownership

- `/api/auth/*`: Node Better Auth.
- `/api/auth/scim/v2/*`: Node SCIM directory instance.
- `/rpc/*`: Node oRPC.
- `/api/account/export`: Node initially; Rust candidate after crypto and ZIP parity.
- `/api/account/import`: Node longest.
- `/api/devices/connect`: Node WebSocket hub initially, using upgrade pass-through rather than Rust frame termination.
- `/novnc/*`: existing screen proxy behavior remains unchanged initially.
- `/internal/*`: private only, never exposed through the public edge.
- All other raw HTTP routes: Node initially.

Evidence:

- `apps/api/src/app.ts:741-875`
- `apps/api/src/auth/directory-route.ts:13-63`
- `apps/api/src/auth/user-devices.ts:123-270`
- `packages/adapters/src/computers/host/user-device-gateway.ts:196-518`

## Critical ownership rule

A Rust island must own the **whole transaction** for any write it performs.

In particular, Rust cannot independently implement `enqueueIn()` while Node still owns the surrounding database transaction. Graphile enqueueing is currently part of the same transaction as the domain write. Splitting those across processes would either lose atomicity or require a new schema contract, which this migration should avoid.

Evidence:

- `packages/adapters/src/runs/wakeups/wakeup.ts:111-158`

---

# Staged plan and exit gates

## Stage 0: Freeze behavior before moving traffic

Create a conformance corpus with Node as the oracle:

- Raw HTTP request and response bytes.
- Status, headers, multiple `Set-Cookie` values, body bytes, streaming chunk boundaries where observable, and cancellation behavior.
- oRPC JSON and SSE fixtures.
- WebSocket handshake and frame fixtures.
- Auth cookie and bearer signatures.
- Crypto golden vectors.
- Database RLS and transaction fixtures.
- Graphile job-state fixtures.
- Account export/import archives.
- Configuration parsing fixtures.

No live write traffic is duplicated during shadow mode. Writes are replayed only against disposable databases.

## Stage 1: Rust reverse proxy, zero business logic

The Rust edge proxies all traffic to Node.

Required parity:

- Request bodies stream rather than being unnecessarily buffered.
- Response bodies stream, including SSE, ZIP export, NDJSON, and WebSocket upgrades.
- Multiple `Set-Cookie` headers survive.
- Hop-by-hop headers are handled consistently.
- `Origin`, `Cookie`, `Authorization`, `Content-Type`, `Content-Length`, and `Transfer-Encoding` semantics remain intact.
- Client IP is derived from trusted proxy metadata, not from an unchecked public header.
- CORS responses match the current Hono configuration.
- Auth and RPC responses remain `Cache-Control: no-store`.
- Existing long streams and upgrades drain during shutdown.

Exit gate: byte-level HTTP parity and successful WebSocket tunneling under load, with a global switch back to direct Node traffic.

## Stage 2: Rust transport islands

Good first islands:

- PostgreSQL `LISTEN` client for `rakazo_events`.
- Reconnect and catch-up signaling.
- SSE framing behind Node authorization.
- Screen-capability sealing/opening as a shared library, while Node remains the authority checker.
- Static or health behavior only where it has no hidden database or authentication dependency.

For SSE, Node should initially authenticate the stream and remain the `stillAuthorized` authority. Rust can then own framing and realtime delivery without duplicating Better Auth.

Exit gate: no missed signals, correct reconnect catch-up, exact heartbeat behavior, and immediate revocation behavior.

## Stage 3: Shared Rust contract crates

Port deterministic behavior into Rust crates used by Rust islands:

- Content encryption and key wrapping.
- Secret-store formats.
- Screen capabilities.
- User-device token and pairing derivation.
- Row ID generation.
- Text sanitization.
- ZIP manifest/path rules.
- oRPC serializer and SSE encoder.

Keep the Node implementations running during shadow comparison. Do not declare parity from unit tests alone; use golden vectors and malformed-input cases.

Exit gate: Node and Rust produce identical outputs for fixed inputs, and both reject the same tampered inputs.

## Stage 4: Rust data-access and procedure islands

Use SQLx or tokio-postgres, not Prisma Client Rust.

Start with read-only procedures, then simple writes where Rust owns the complete aggregate transaction.

Each Rust repository must:

- Use the runtime role, not the owner role.
- Set RLS context on the same connection or transaction.
- Reproduce text sanitization and JSON validation.
- Decrypt and encrypt through the shared crypto crate.
- Preserve transaction retry behavior.
- Preserve database-time semantics.
- Avoid raw SQL paths that bypass encryption accidentally.

Exit gate: procedure-level differential tests, RLS isolation tests, crypto vectors, and PostgreSQL 16/18 integration tests all pass.

## Stage 5: Optional sidecar replacement

Better Auth and Graphile Worker should be replaced last, if at all.

A durable hybrid architecture is acceptable: Rust edge and selected Rust islands, with Node retaining auth and queue hosting.

---

# Sidecar matrix

## Better Auth and SCIM: retain in Node

Node owns:

- Password hashing and verification.
- Email OTP generation, hashing, attempts, and consumption.
- Session cookies, renewal, revocation, and bearer conversion.
- Passkey challenge cookies and verification rows.
- OIDC/social state, PKCE, nonce, account linking, and reauthentication.
- Organization roles, invitations, active organization, and last-owner protections.
- SCIM bearer authentication and native transactions.
- Expo proxy origin handling.
- Auth database hooks and system RLS context.

Reason: the behavior is security-sensitive, version-specific, and extends beyond standards into Better Auth plugins and Rakazo hooks.

## Hono/oRPC: retain initially, port per procedure later

Node owns:

- `/rpc/*` routing.
- Strict GET behavior.
- oRPC v1 serialization.
- Domain-error translation.
- SSE EventIterator encoding.
- Raw HTTP routes and their middleware ordering.

Rust can implement the v1 codec later, but should not upgrade to a different wire protocol during the runtime migration.

## Prisma 7: retain in Node initially

Prisma 7 defaults to a TypeScript query compiler and requires JavaScript driver adapters. The current repository uses `PrismaPg` plus query extensions for encryption, RLS, and text sanitization.

Rust data access should use SQLx or tokio-postgres against the same schema.

`prisma-client-rust` is not a viable bridge:

- It is unofficial.
- It is no longer maintained.
- Its README lists Prisma `4.8.0` as the latest supported version.

## Graphile Worker: retain Node host

Retain:

- Schema migration.
- Worker runner and task executors.
- `_private_jobs`, `_private_job_queues`, and `_private_tasks` access.
- Named-queue ordering.
- Retry-later updates.
- Dead-job pruning.
- Abandoned-last-attempt handling.
- Legacy `run.continue` to `run.interactive` promotion.

Graphile explicitly says its tables are not public APIs. Rakazo currently depends on their pinned `0.18.0` shape.

## Realtime: Rust candidate after auth parity

Rust can own:

- `LISTEN rakazo_events`.
- Payload validation.
- Reconnect backoff.
- Local subscriber fanout.
- Catch-up signaling.

Node should initially remain the authority for session and membership checks.

---

# Compatibility traps

## HTTP, SSE, and WebSockets

### Hono SSE

Hono `4.13.17`:

- Splits data on CRLF, CR, or LF.
- Emits each line as `data: <line>`.
- Rejects newlines in `event` and `id`.
- Emits `retry` when supplied.
- Ends events with a blank line.
- Sets `text/event-stream`, `Cache-Control: no-cache`, `Connection: keep-alive`, and `Transfer-Encoding: chunked`.

Axum's SSE defaults are different:

- `Sse::new()` has no keepalive unless configured.
- `KeepAlive::default()` uses 15 seconds.
- oRPC requires 5-second comments.
- Rakazo application heartbeats are separate 20-second data events.

A Rust implementation must configure these explicitly.

### oRPC EventIterator SSE

oRPC `1.16.2` emits:

- Initial comment `: \n\n`.
- Keepalive comments every 5 seconds by default.
- `event: message`, `event: error`, or `event: done`.
- JSON in `data:`.
- Multiline data is re-prefixed with `data:`.
- A terminal iterator does not always emit `done`; it may simply close when the final value is undefined and no metadata exists.
- `ErrorEvent` becomes an SSE error event and closes.
- Other stream failures error the body.

The local application adds another layer:

- 20-second heartbeat events.
- 10-second authorization rechecks.
- A heartbeat is an ordinary oRPC message containing a product event, not an SSE comment.

Evidence:

- `apps/api/src/routes/shared.ts:193-279`
- `apps/api/src/routes/threads.ts:223-258`
- `apps/api/src/routes/account.ts:430-517`

### WebSocket transport

RFC 6455 requires:

- Correct opening handshake.
- Client-frame masking.
- Server frames unmasked.
- Fragmentation semantics.
- Ping/pong and close handling.
- Origin-aware security.

The user-device socket adds application behavior:

- Path `/api/devices/connect`.
- Bearer token is exactly 64 lowercase hex characters.
- Token is stored as SHA-256 hex.
- `ws` maximum payload is 12 MiB plus 64 KiB.
- Ping interval is 25 seconds.
- New connection replaces the prior one for the same device.
- Close codes include `4000 Replaced`, `4001 Revoked`, `1001 Server restarting`, and `1011 Unavailable`.
- Refused upgrades may include `x-rakazo-device-revoked`.
- Messages are JSON `request`, `cancel`, `revoked`, or `frame`.
- Forwarded HTTP responses are NDJSON, not SSE.

Evidence:

- `packages/adapters/src/computers/host/user-device-gateway.ts:29-88,260-339,349-485`
- `packages/adapters/src/computers/host/user-device-protocol.ts:6-25`
- `packages/contracts/src/account/user-devices.ts:3-8`

### Terminal framing

Terminal input is binary:

- `[kind:u8][length:u32be][payload]`.
- Kind `0` is input.
- Kind `1` is resize.
- Resize payload is two big-endian `u16` values.
- Dimensions clamp to `1..1000`.

Evidence:

- `packages/contracts/src/computers/terminal.ts:1-30`

## Cookies

Current Better Auth defaults include:

- `better-auth.session_token`, or `__Secure-better-auth.session_token` when secure cookies apply.
- `HttpOnly`, `SameSite=Lax`, `Path=/`.
- Default session max age of 7 days.
- Secure status derived from configuration or production mode.

Signed cookie format:

- `token.signature`.
- Signature is HMAC-SHA-256 over the raw token.
- Signature uses standard Base64, 44 characters ending in `=`.
- The cookie value is percent-encoded.
- Verification splits at the last dot after cookie decoding.

Bearer format is different:

- Case-insensitive `Bearer ` scheme.
- Signature is Base64URL without padding.
- The plugin verifies the token, injects the signed session cookie into the request, and exposes `set-auth-token` on the response.

Do not use the cookie verifier for bearer tokens or vice versa.

Session renewal also has local behavior:

- Only renewed cookies whose names were already present on the incoming request are sent back.
- This avoids adding new cookies to requests that did not have them.

Evidence:

- `packages/auth/src/index.ts`
- `apps/api/src/auth/request-session.ts:23-50`
- Better Auth `cookies/index.ts`, `crypto/jwt.ts`, and `plugins/bearer/index.ts` at `v1.7.18`
- `better-call` `crypto.ts` at `v1.4.5`

Optional cookie-cache behavior is also format-sensitive:

- JWE using `dir` and `A256CBC-HS512`.
- HKDF-SHA256-derived key.
- `kid` is a JWK thumbprint.
- Decryption allows 15-second clock tolerance.
- Large values are chunked under a 4050-byte cookie ceiling, up to 100 chunks.

## oRPC v1 protocol

The current HTTP body is an object:

- `{ json, meta }`.
- `meta` is omitted when empty.
- FormData uses a `data` field containing `{ json, meta, maps }`, plus numeric blob fields.

Built-in metadata tags:

- `0` bigint.
- `1` date.
- `2` NaN.
- `3` undefined.
- `4` URL.
- `5` RegExp.
- `6` Set.
- `7` Map.

Important serialization cases:

- Bigint becomes a decimal string.
- Invalid Date becomes `null` with date metadata.
- NaN becomes `null` with NaN metadata.
- Undefined array entries become `null` with undefined metadata.
- Blobs travel through FormData maps, not JSON.
- Unknown custom type IDs are ignored by the v1 deserializer.

Request behavior:

- Default method is POST.
- GET places serialized input in the `data` query parameter.
- When duplicate `data` parameters exist, the server uses the last one.
- Client URL limit defaults to 2083 characters, then falls back to POST.
- `RPCHandler` enables Strict GET by default.
- The client does not follow redirects.

Evidence:

- `apps/api/src/http/rpc-route.ts:18-75`
- oRPC `rpc-json-serializer.ts`, `rpc-serializer.ts`, `rpc-link-codec.ts`, `rpc-codec.ts`, and `body.ts` at `v1.16.2`

Local error mapping is also part of the contract:

- Domain `ClientError` becomes an `ORPCError`.
- Database outage becomes `SERVICE_UNAVAILABLE`.
- RPC database-outage responses receive `Retry-After: 5`.
- Unknown failures become opaque internal errors.
- Validation issue paths may be logged, but rejected values are not.

Evidence:

- `apps/api/src/rpc-errors.ts:23-184`

## Prisma, PostgreSQL, and RLS

### Prisma architecture

Prisma 7's default client is Rust-binary-free, but it is still a JavaScript/TypeScript client using driver adapters. That does not provide a Rust ORM or a Rust query-extension runtime.

The current extension order is:

1. Content encryption.
2. Row-level security.
3. Text sanitization.

Evidence:

- `packages/db/src/database/client.ts:86-136`

A Rust repository must reproduce all three layers explicitly.

### RLS settings

The database policies read:

- `app.space_id`.
- `app.user_id`.
- `app.rls_bypass`.
- `app.rls_bypass_key`.
- `app.vault_access_version`.

Current behavior:

- Tenant context sets space/user and disables bypass.
- System context clears space/user and enables bypass with a key.
- No context returns no protected rows and rejects writes.
- Pooled `pg` connections receive session settings at checkout.
- Prisma operations may receive transaction-local settings.
- `findUnique` is rewritten to `findFirst` to avoid Prisma batching under the wrong context.
- Batch `$transaction([...])` is rejected inside a context.
- Interactive transactions inherit their connection settings.
- `runAsSystemInTransaction` temporarily enables bypass and restores the previous bypass/key afterward.

The bypass key is:

- HMAC-SHA-256 with the runtime database password as key.
- Message `rakazo rls bypass`.
- Hex encoded.
- PostgreSQL stores SHA-256 of that UTF-8 value in `rakazo_private.rls_bypass_keys`.

Evidence:

- `packages/db/src/database/row-security.ts:19-101,192-433`
- `packages/db/src/database/database-access.ts:176-187`
- `packages/db/prisma/migrations/20261114120000_rls_bypass_key/migration.sql`
- `packages/db/prisma/migrations/20261114120100_rls_bypass_key_required/migration.sql`

### Runtime role

RLS is only enforced when the runtime login is not:

- A superuser.
- `BYPASSRLS`.
- The table owner.

The current code warns when migration and runtime URLs use the same login. Rust write islands should fail closed in that situation rather than silently expanding access.

Graphile's private tables have a separate `rakazo_app_queue` policy allowing the runtime role to use queue metadata.

Evidence:

- `packages/db/src/database/database-access.ts:6-33,209-296`

### Pool and retry semantics

Current defaults include:

- Main pool size 4.
- Key pool size 2.
- Checkout timeout 10 seconds.
- Query timeout 330 seconds.
- Keepalive initial delay 10 seconds.
- No idle eviction on the main pool.
- Prisma transaction `maxWait` 10 seconds.
- Wrapped operation timeout 300 seconds.
- Transaction retry for PostgreSQL `40001` and `40P01`, up to three attempts.
- Thread-lock transaction timeout 20 seconds.

Evidence:

- `packages/db/src/database/client.ts:36-77,98-127`
- `packages/db/src/database/row-security.ts:296-303`
- `packages/db/src/database/transaction-retry.ts:3-57`

### Text and JSON behavior

Writes sanitize:

- NUL characters.
- Unpaired UTF-16 surrogates.
- Directional controls in name-like keys.
- Unsafe JSON object keys.

Raw reads validate JSON columns instead of casting them. Message blocks are checked entry by entry.

Evidence:

- `packages/db/src/database/text-sanitization.ts:20-80`
- `packages/db/src/database/json-column.ts`
- `packages/db/src/threads/event-stream.ts:116-142`

### Row IDs

Encrypted rows need their final ID before insertion because the ID is bound into ciphertext.

Current IDs are 25-character, Prisma-like CUIDs:

- `c` prefix.
- Eight-character base36 time.
- Four-character counter.
- Four-character process fingerprint.
- Eight-character random suffix.

Evidence:

- `packages/db/src/database/row-id.ts:1-17`

## Encryption formats

### Content ciphertext

Format:

- `rkz1:<space key id>:<base64url(iv | ciphertext | tag)>`.

Properties:

- AES-256-GCM.
- 12-byte IV.
- 16-byte tag.
- AAD is `rakazo/content/v1`, table, column, row ID, owner, and space ID joined with NUL bytes.

Evidence:

- `packages/db/src/encryption/content-crypto.ts:4-84`

### Space-key wrapping

- AES-256-GCM.
- 12-byte IV.
- Base64URL of `iv | wrapped key | tag`.
- AAD is `rakazo/space-key/v1\0<spaceId>\0<version>`.
- The derived environment master key uses HKDF-SHA256 with salt `rakazo` and info `rakazo/content-master-key/v1`.
- Configured master keys are 32 bytes, hex or Base64.
- The first configured key wraps new keys; all configured keys plus the derived environment key can unwrap.

Evidence:

- `packages/db/src/encryption/content-keys.ts:13-118`

### Sealed JSON

- Arrays seal each element separately.
- Objects seal as one JSON value.
- Selected scalar keys remain beside `$sealed` for database filters.
- The sealed copy is authoritative on read.
- Plaintext rows remain readable.
- With encryption off, plaintext that looks like `rkz1:` is prefixed with a zero-width space so it is not mistaken for ciphertext.

Evidence:

- `packages/db/src/encryption/content-crypto.ts:86-135`
- `packages/db/src/encryption/content-encryption.ts:497-529`

### Prisma extension restrictions

- Nested writes into encrypted models are rejected.
- Upserts touching encrypted content are rejected.
- Encrypted updates must be by ID.
- Raw SQL bypasses the extension and must call `openRows` or `sealRow`.
- Hidden encrypted fields are omitted from ordinary reads.
- Search uses per-key-version blind-index token lists.

Evidence:

- `packages/db/src/encryption/content-encryption.ts:227-280,531-626`

### Artifact encryption

- Magic `RKZA\x01`.
- Header contains key ID length, key ID, and an 8-byte nonce prefix.
- 64 KiB segments.
- Nonce is the 8-byte prefix plus a 4-byte counter.
- AAD binds the header, space, file ID, and final-segment flag.
- The final segment is always shorter than a full segment, possibly empty, so truncation is detectable.

Evidence:

- `packages/db/src/encryption/content-crypto.ts:226-300`

### Blind indexes

- HKDF-SHA256 search key with info `rakazo/search/v1`.
- HMAC-SHA256 over domain, NUL, and term.
- Truncated to 32 bits.
- Domains are word, prefix, and Han pair.
- Text is NFKC-normalized and lowercased.
- Prefixes are length 2 through 10.
- At most 512 distinct Han pairs per message.

Evidence:

- `packages/db/src/encryption/content-crypto.ts:137-224`

### Secret store

Current `v2:` format:

- `v2:` plus Base64 of `salt16 | iv12 | tag16 | ciphertext`.
- scrypt with `N=16384`, `r=8`, `p=1`, 32-byte output.
- AAD is the record ID.

Legacy format:

- Base64 of `iv12 | tag16 | ciphertext`.
- Key is SHA-256 of the encryption key.
- No AAD.

Evidence:

- `packages/adapters/src/secrets/secrets.ts:21-69,109-153`

### Wrapped environment values

Format:

- `wrapped:v1:<base64url master key id>.<wrapped key>.<base64url sealed value>`.

Properties:

- Fresh 32-byte data key.
- AES-256-GCM with the variable name as AAD.
- Key-wrap context is `env:<name>`, version 1.

Evidence:

- `packages/adapters/src/secrets/wrapped-env.ts:4-56`

### Better Auth OAuth tokens

- Key is SHA-256 of the auth secret.
- XChaCha20-Poly1305 through `managedNonce`.
- Ciphertext is hex.
- Versioned envelope is `$ba$<version>$<hex>`.
- Legacy values are bare hex.
- Rakazo seals ID tokens with the same mechanism when they contain a dot.

Evidence:

- `packages/auth/src/token-storage.ts:1-29`
- Better Auth `crypto/index.ts` and `oauth2/utils.ts` at `v1.7.18`

### Screen capabilities

- Key is SHA-256 of the screen proxy secret.
- AES-256-GCM envelope order is `nonce12 | tag16 | ciphertext`, Base64URL.
- AAD is `<policy>:<expiresAt>`.
- Plaintext is JSON containing URL, scope, and optional headers.
- Loopback targets use a random nonce.
- Remote targets use a deterministic nonce derived by HMAC-SHA256 over AAD, NUL, and plaintext.
- Path format is `/novnc/session/<view|control>/<expiresAt>.<token>`.

Evidence:

- `packages/core/src/node/screen-capability.ts:82-131,178-232`
- `packages/core/src/node/aes-gcm.ts:3-36`

### User-device credentials

- Device token: 32 random bytes, 64 lowercase hex characters.
- Stored token hash: SHA-256 hex.
- Forward secret: HMAC-SHA-256 with `ENCRYPTION_KEY`, message `rakazo:user-device-forward:v1`, hex output.
- Pairing-key token: HMAC-SHA-256 with the pairing secret over `JSON.stringify(["user-device-pair:v1", userId, pairingKey])`, hex output.

Evidence:

- `packages/adapters/src/computers/host/user-device-gateway.ts:49-73`
- `apps/api/src/auth/user-devices.ts:146-151`

## Graphile Worker

Graphile's documentation explicitly says not to use `_private_jobs`, `_private_job_queues`, `_private_tasks`, or migrations directly. Rakazo currently does so for behavior that the public API does not expose.

Current dependencies include:

- Named-queue ordering by job ID and `run_at`.
- Follower release at millisecond-spaced due times.
- Retry-later updates to `run_at`.
- Dead-job pruning.
- Abandoned-last-attempt handling.
- Legacy task promotion.
- Exhausted routine-retry notices.

Evidence:

- `packages/adapters/src/runs/wakeups/named-queue-order.ts:3-48`
- `packages/adapters/src/runs/wakeups/job-give-up.ts:37-146`
- `packages/adapters/src/runs/wakeups/wakeup.ts:67-217,442-517,637-674`

Pinned SQL behavior includes:

- `max_attempts` defaults to 25.
- `priority` defaults to 0.
- `run_at` defaults to `now()`.
- `job_key_mode=replace` updates unlocked jobs and resets retry state.
- A locked matching job has its key cleared and attempts exhausted, then a new job is inserted.
- `preserve_run_at` preserves `run_at` only for a job with no attempts.
- `unsafe_dedupe` returns an existing job even if locked or permanently failed.
- Array payloads merge when both old and new payloads are arrays.
- `remove_job` prevents a locked job from retrying rather than deleting it.
- Locked jobs become eligible for recovery after four hours.

The current worker configuration is not Graphile's documented default:

- Concurrency defaults to 4 in Rakazo.
- Poll interval defaults to 500 ms.
- Maintenance concurrency is 100.
- Maintenance local queue size is 10.
- Complete/fail batch delays are zero so shutdown waits for writes.

Evidence:

- `packages/adapters/src/runs/wakeups/wakeup.ts:498-517,585-610`
- Graphile `sql/000016.sql` at `v0.18.0`

Backoff is:

- `exp(least(10, attempt))` seconds.
- It caps at approximately 6 hours 7 minutes per retry.

## Realtime

Current fanout:

- PostgreSQL channel `rakazo_events`.
- JSON envelope `{ topic, payload }`.
- Payload cap 7,900 UTF-8 bytes, below PostgreSQL's 8,000-byte default limit.
- Reconnect base 250 ms, maximum 10 seconds.
- Jitter multiplier from 0.75 to 1.25.
- Empty payload on reconnect means "catch up."
- Malformed notifications are ignored.
- One broken local subscriber does not block others.

Evidence:

- `packages/adapters/src/notifications/realtime.ts:7-200`

Durable stream behavior:

- Thread events are read from the database in batches of 200.
- Push catch-up timeout is 30 seconds.
- Poll-only catch-up timeout is 400 ms.
- Incoming-call signal fallback is 3 seconds.
- Space-change streams initially emit every change kind.
- Space-change bursts coalesce.
- Space-change idle timeout is 60 seconds.
- Space-change publish retry is 15 seconds during database outages.
- Chat alerts keep only the newest 20 queued alerts.
- Chat alerts are transient and not replayed.
- Signal-source failure is held for 30 seconds before ending the stream.

Evidence:

- `packages/db/src/threads/event-stream.ts:8-198`
- `packages/db/src/spaces/space-changes.ts:7-69`
- `packages/db/src/threads/chat-alerts.ts:5-67`
- `apps/api/src/routes/account.ts:450-495`

PostgreSQL notifications are transaction-delivered. Identical notifications in one transaction may coalesce. A listener must not hold a transaction open while waiting.

## Authentication

### Passwords

Better Auth's Node implementation uses:

- NFKC normalization.
- scrypt `N=16384`, `r=16`, `p=1`, `dkLen=64`.
- 16-byte random salt.
- Stored format: 16-byte hex salt, `:`, 128-character hex key.

Evidence:

- `@better-auth/utils` `password.node.ts` at `v0.5.1`

### Email OTP

- Six digits in Rakazo.
- Ten-minute expiry.
- Three allowed attempts.
- SHA-256 of the UTF-8 OTP.
- Base64URL without padding.
- Stored with an attempt suffix.
- Verification consumes or restores the record atomically.

Evidence:

- `packages/auth/src/index.ts:149-158,488-505`
- Better Auth `email-otp/otp-token.ts`, `utils.ts`, and `routes.ts` at `v1.7.18`

### Passkeys

- Default challenge cookie name `better-auth-passkey`.
- Five-minute challenge lifetime.
- Challenge cookie is signed.
- A verification row stores the expected WebAuthn challenge and ceremony type.
- Registration and authentication cannot use each other's challenge.
- Verification consumes the row.
- Origins come from server configuration, including exact web origin and Android APK-key-hash origins.
- Loopback deployments use the `localhost` twin as RP ID.

Evidence:

- `packages/auth/src/passkey.ts:8-52`
- Better Auth `passkey/index.ts`, `routes.ts`, and `utils.ts` at `v1.7.18`

### OIDC and social providers

Rakazo adds behavior beyond generic OAuth:

- OIDC uses PKCE.
- Subject is SHA-256 of `JSON.stringify([issuer, subject])`.
- State and callback markers last ten minutes.
- Marker is consumed before code exchange to prevent parallel callbacks.
- Social providers require ID-token nonce binding.
- Reauthentication checks `auth_time`, 5-minute freshness, and 60-second skew.
- Discovery failure does not stop API startup; it uses bounded exponential backoff.
- Built-in browser sign-in rejects client-submitted ID tokens for Google and Apple.

Evidence:

- `packages/auth/src/oidc.ts:8-239`
- `packages/auth/src/social-callback-protection.ts:5-65`
- `packages/auth/src/index.ts:527-555`

### Organizations

Current configuration:

- Users cannot create organizations.
- Organization deletion is disabled.
- Creator role is `owner`.
- Default roles are `admin`, `owner`, and `member`.
- Roles are stored as comma-separated strings.
- The last owner cannot be removed, demoted, or leave.

Evidence:

- `packages/auth/src/index.ts:521-525`
- Better Auth organization source at `v1.7.18`

### SCIM

- Separate Better Auth instance on the same Prisma database.
- Prisma adapter uses native transactions.
- Static bearer comparison is constant-time.
- Scopes are validated.
- Route is `/api/auth/scim/v2/*`.
- If post-commit account settlement fails, the route returns SCIM `500` so the provider retries.

Evidence:

- `packages/auth/src/directory.ts:25-141`
- `apps/api/src/auth/directory-route.ts:13-63`
- Better Auth SCIM `transaction.ts` and `connection-authentication.ts` at `v1.7.18`

### Expo proxy

- `expo-origin` replaces `Origin` only when no `Origin` header exists.
- Development trusts `exp://`.
- Authorization proxy targets must be external HTTPS URLs.
- Same-origin targets are rejected.
- Provider authorization origins are checked.
- SSO authorization origins may be accepted through a state-bound verification row.
- OAuth state cookie is signed.
- The optional `oauth_state` cookie is not signed in the pinned source.
- Non-HTTP callback redirects may receive the `Set-Cookie` value in a `cookie` query parameter.
- Upstream still contains a FIXME to bind the redirect to a signed proxy token.

Evidence:

- Better Auth Expo `index.ts` and `routes.ts` at `v1.7.18`

### Auth request policy

- Auth routes run under a system database context.
- Auth request bodies are limited to 64 KiB.
- Production credential rate limits are database-backed.
- Credential routes default to 10 attempts per 15 minutes.
- SCIM bearer tokens must be at least 32 characters with no whitespace.

Evidence:

- `apps/api/src/http/system-context-routes.ts:1-14`
- `apps/api/src/http/request-body-limit.ts:5-13,70-73`
- `packages/auth/src/index.ts:179-195`
- `apps/api/src/env.ts:266-268`

## Account export/import

### Export contract

Archive order:

1. `manifest.json`.
2. Per Space `records.jsonl`.
3. Artifacts.
4. Bot home files.
5. Optional `executables.json`.

Properties:

- Streaming deflate ZIP.
- fflate does not write Zip64.
- Archive cap is just under 4 GiB.
- Records are JSONL.
- Content is decrypted.
- Source IDs are preserved in the archive.
- Credentials, integrations, runs, billing, computers, and page links are excluded.
- Home files over 8 MiB are skipped.
- Unreadable artifacts are skipped with a warning.
- Cancellation stops generators and is not treated as an export failure.

Evidence:

- `apps/api/src/account/account-export.ts:33-247`
- `packages/contracts/src/account/account-export.ts:9-51`

### Import contract

Limits:

- Uploaded body: 4 GiB.
- Total inflated data: 16 GiB.
- Manifest: 1 MiB.
- Executables list: 64 MiB.
- Record line: 64 MiB.
- Home file: 8 MiB.
- Artifact: configured upload limit.

Behavior:

- Upload spools to a private `0600` temporary file.
- Each entry inflates into a separate spill file before reaching the sink.
- ZIP bombs stop during inflation.
- Only the documented path layout is accepted.
- Absolute paths, `..`, `.`, empty segments, backslashes, and NUL are rejected.
- Entries must follow archive order.
- Every imported row receives a new ID.
- Exact string IDs are recursively rewritten.
- `(page:<id>)` links are separately rewritten.
- Running helper blocks become failed with the stopped-helper result.
- Temporary files are removed on every path.

Evidence:

- `apps/api/src/account/account-import.ts:55-262,264-373`
- `packages/contracts/src/account/account-export.ts:55-256`

A Rust ZIP implementation must avoid emitting Zip64 unless it also preserves the current size contract. It must accept archives produced by both Node and Rust during transition.

## Configuration

Existing semantics that must remain stable:

- `REALTIME_DATABASE_URL` defaults to `DATABASE_URL`.
- `BETTER_AUTH_URL` defaults to the web origin.
- `API_URL` defaults to `http://127.0.0.1:3100`.
- `API_HOST` defaults to `127.0.0.1`.
- `CLIENT_IP_HEADER` defaults to `x-forwarded-for`.
- `WAKEUP_DRIVER` defaults to `graphile`.
- `USER_DEVICES_ENABLED` defaults to true.
- `CONTENT_ENCRYPTION` defaults on outside local development.
- Encryption-off still decrypts existing ciphertext.
- `AUTH_PASSWORD_ENABLED=false` requires OIDC.
- Default OIDC scopes are `openid email profile`.
- `TRUSTED_PROXIES` splits on whitespace or commas.
- Additional auth origins are validated and invalid entries are ignored without logging their values.
- Development secret placeholders are refused outside development/tests.
- Dedicated secrets must differ from each other.

Subtle secret behavior:

- Validation trims `BETTER_AUTH_SECRET` and `ENCRYPTION_KEY`.
- The functions return the original untrimmed value.
- Leading or trailing whitespace is therefore cryptographically significant even though validation ignores it.

Evidence:

- `apps/api/src/env.ts:242-386,394-483`
- `packages/core/src/node/secrets-guard.ts:25-69,83-131`

Desktop local-host configuration also has exact behavior:

- `.env` parsing supports `export`, quoted values, inline comments, and last-assignment-wins.
- Stored config is `.desktop-local-host.json`.
- Secret values are never returned, only a credentials-set boolean.
- Image repository normalization strips a trailing `/app`.
- Public origins require HTTPS.
- Webhook public URLs require HTTPS.
- Private object-storage endpoints may use HTTP.
- Worker concurrency is `1..64`.
- Database pool size is `6..100`.

Evidence:

- `apps/desktop/src/main/this-computer/local-host-config.ts:9-252,277-330`

---

# Kill-switch design

Use new internal migration configuration. Do not repurpose existing public environment variables.

## Controls

- Global edge enable switch.
- Per-route mode: `off`, `shadow`, `canary`, `on`.
- Automatic circuit breaker per route.
- Manual immediate rollback to Node.
- Dependency health gates for Rust islands.

## Safe fallback rules

- Fallback is allowed before any response bytes are committed.
- Idempotent GET/HEAD requests may be retried against Node.
- POST/PATCH/DELETE requests must not be replayed after an ambiguous failure.
- If a Rust write may have committed but the response was lost, return an error rather than risking a duplicate write.
- SSE streams may close and reconnect.
- WebSocket connections cannot switch runtimes mid-connection. Drain them or close with the existing documented behavior.
- Existing long-running runs and streams must drain before Node is stopped.

## Shadow mode

- Compare GET/HEAD responses live where safe.
- Compare writes only in disposable-database integration tests.
- Never send a second live write to Node from shadow mode.
- Normalize only documented nondeterminism: timestamps, random IDs, signatures with fresh nonces, and archive ordering where the contract permits it.

## Health gating

A Rust route should be disabled automatically if:

- Its database pool cannot check out connections.
- Crypto keys cannot be loaded.
- Required Node authorization is unavailable.
- RLS enforcement is not active for a write route.
- Error rate, latency, stream resets, or authorization anomalies cross the route threshold.

---

# Characterization-test plan

## 1. Edge proxy and HTTP

- Compare status, headers, body bytes, and multiple `Set-Cookie` values.
- Test JSON, FormData, URL-encoded, plain text, Blob, empty body, and chunked body.
- Test valid, invalid, duplicate, and conflicting `Content-Length`.
- Test `Transfer-Encoding` plus `Content-Length`.
- Test CORS preflight, allowed origin, denied origin, credentials, and exposed headers.
- Test trusted and untrusted proxy chains and client-IP spoofing.
- Test 64 KiB auth limit, RPC limit, base64 expansion, and upload-size errors.
- Test cancellation before headers, after headers, during ZIP streaming, and during SSE.

## 2. oRPC codec

- Golden vectors for every built-in type tag.
- Nested arrays/objects, invalid Date, NaN, undefined, URL, RegExp, Set, and Map.
- Unknown custom type IDs.
- FormData with multiple Blobs and maps.
- Missing `meta`.
- Duplicate GET `data` parameters.
- Strict GET rejection.
- Redirect response handling.
- ORPCError status/body mapping.
- Database-outage `Retry-After`.
- Large URL fallback to POST.

## 3. SSE

- Initial comment.
- Five-second keepalive comments.
- Message/error/done events.
- Final undefined iterator with and without metadata.
- Multiline data.
- CR, LF, and CRLF parsing.
- Empty data.
- `id`, `retry`, and `Last-Event-ID`.
- Reconnect with cursor.
- Twenty-second application heartbeat.
- Ten-second authorization recheck.
- Revocation during idle and active streams.
- Cancellation while an event read is pending.

## 4. WebSockets

- Valid and invalid handshakes.
- Missing or wrong bearer.
- Revoked device header.
- Masked client frames.
- Unmasked server frames.
- Fragmented messages.
- Ping/pong.
- Close codes and reasons.
- Oversized payload.
- Malformed JSON.
- Replacement of an existing device connection.
- Request/cancel/frame/revoked message schemas.
- NDJSON forwarding and cancellation.

## 5. Auth

- Password hash vectors with NFKC-equivalent and non-equivalent passwords.
- OTP hash vectors and attempt consumption.
- Session-cookie signing and tampering.
- Secure and non-secure cookie names.
- Cookie deletion and renewal.
- Signed bearer acceptance, percent decoding, bad signature, and `set-auth-token`.
- Passkey challenge cookie, expiry, wrong ceremony, replay, wrong origin, and wrong RP ID.
- OIDC state, PKCE, nonce, issuer, audience, subject, `auth_time`, concurrent callback, and discovery outage.
- Expo origin override, invalid proxy target, state-bound SSO origin, and callback cookie forwarding.
- Organization role parsing and last-owner guards.
- SCIM bearer scope, expiry, transaction rollback, retry after settlement failure, and account deactivation.

## 6. RLS and PostgreSQL

Run against PostgreSQL 16 and 18:

- No context: no rows, rejected writes.
- Tenant A cannot read or write Tenant B.
- User-owned rows require both correct space and user where applicable.
- System bypass with correct key.
- Missing, stale, and wrong bypass key.
- Nested system step restores prior tenant bypass state.
- Pool reuse does not leak context.
- Transaction-local settings do not escape the transaction.
- `app.vault_access_version` behavior.
- Owner/superuser/`BYPASSRLS` detection.
- Serialization failure and deadlock retry.
- Batch transaction rejection inside context.
- `findUnique` rewrite behavior.

## 7. Crypto

- Golden vectors for content ciphertext and every AAD component.
- Tamper table, column, row ID, owner, space, key ID, IV, ciphertext, and tag.
- Space-key wrap/unwrap and rotation.
- Artifact segment boundaries: empty, exact 64 KiB, multiple segments, truncation, reorder, and splice.
- Blind-index word, prefix, and Han-pair vectors.
- Secret-store `v2:` and legacy formats.
- Wrong record ID.
- Wrapped environment variable copied to another name.
- Better Auth bare-hex and `$ba$` envelopes.
- Screen capability random and deterministic seals.
- Expired, wrong-policy, wrong-scope, and tampered capabilities.
- User-device token, pairing, and forward-secret vectors.

## 8. Prisma-extension parity

- Nested `include` and `select`.
- Plaintext passthrough.
- Encryption-off ciphertext-looking plaintext.
- Hidden fields.
- Nested encrypted write rejection.
- Upsert rejection.
- Update by ID requirement.
- Raw SQL `openRows` and `sealRow`.
- Search-token lists across key versions.
- Text sanitization and malformed JSON.

## 9. Graphile

- `replace`, `preserve_run_at`, and `unsafe_dedupe`.
- Locked, exhausted, and backoff jobs.
- Array payload merging.
- Duplicate keys in a batch.
- Transaction rollback of enqueue.
- Named-queue order and follower release.
- Retry-later minimum delay.
- Four-hour lock recovery.
- Abandoned last attempt at 3 hours 50 minutes.
- Dead-job retention and pruning race.
- Legacy task promotion.
- Worker restart and graceful drain.

## 10. Realtime

- Exact 7,900-byte boundary.
- Multibyte UTF-8 payloads.
- Malformed envelope.
- Empty catch-up payload.
- Duplicate notifications in one transaction.
- Commit ordering.
- Reconnect backoff bounds.
- Thread event batches over 200.
- Missed-signal catch-up.
- Space-change initial burst and coalescing.
- Chat-alert queue cap.
- Subscriber failure isolation.

## 11. Export/import

- Node-exported ZIP imported by Rust and Rust-exported ZIP imported by Node.
- Manifest and entry ordering.
- Missing and forward references.
- ID remapping in nested blocks.
- Page-link remapping.
- Running-helper settlement.
- Executable restoration.
- Path traversal and malformed names.
- ZIP bomb and per-entry limits.
- Corruption after partial inflation.
- Cancellation and temporary-file cleanup.
- Archive size near the Zip64 boundary.

## 12. Configuration

- Every default and invalid-value branch.
- Whitespace significance for secrets.
- Quoted and unquoted `.env` values.
- Last assignment wins.
- URL normalization.
- Integer bounds.
- Secret redaction.
- Development placeholder refusal.
- Existing configuration remains unchanged when migration switches are absent.

---

# No-go conditions

Do not move a route to Rust if any of these remain true:

- The route depends on Better Auth behavior without an auth-parity gate.
- The write spans Node and Rust transactions.
- RLS context can be set outside the transaction that uses it.
- The runtime role is the owner, superuser, or `BYPASSRLS` for a write island.
- Crypto output is only "similar," not byte-identical for fixed inputs.
- oRPC framing differs in comments, event names, done behavior, or error serialization.
- WebSocket behavior differs in handshake, masking, payload limit, ping, or close semantics.
- Graphile private-table behavior is assumed rather than pinned and tested.
- Export/import archives are not cross-compatible in both directions.
- Fallback could replay a non-idempotent write.
- PostgreSQL 16 or 18 fails the same conformance case.

---

# Repo evidence map

- Edge and middleware order: `apps/api/src/app.ts:741-875`
- RPC mount and origin checks: `apps/api/src/http/rpc-route.ts:18-91`
- RPC error mapping: `apps/api/src/rpc-errors.ts:23-184`
- Body limits: `apps/api/src/http/request-body-limit.ts:5-98`
- Session renewal and membership: `apps/api/src/auth/request-session.ts:22-72`
- Stream heartbeats and authorization: `apps/api/src/routes/shared.ts:193-279`
- Realtime fanout: `packages/adapters/src/notifications/realtime.ts:7-200`
- Durable event streams: `packages/db/src/threads/event-stream.ts:8-198`
- RLS contexts and extensions: `packages/db/src/database/row-security.ts:19-433`
- Runtime role and queue grants: `packages/db/src/database/database-access.ts:6-296`
- Prisma composition: `packages/db/src/database/client.ts:54-136`
- Content crypto: `packages/db/src/encryption/content-crypto.ts`
- Key wrapping: `packages/db/src/encryption/content-keys.ts`
- Encryption extension: `packages/db/src/encryption/content-encryption.ts`
- Secret formats: `packages/adapters/src/secrets/secrets.ts`
- Wrapped environment values: `packages/adapters/src/secrets/wrapped-env.ts`
- Better Auth composition: `packages/auth/src/index.ts`
- OIDC behavior: `packages/auth/src/oidc.ts`
- SCIM behavior: `packages/auth/src/directory.ts`
- Graphile publishing and worker host: `packages/adapters/src/runs/wakeups/wakeup.ts`
- Named-queue SQL: `packages/adapters/src/runs/wakeups/named-queue-order.ts`
- Dead-job handling: `packages/adapters/src/runs/wakeups/job-give-up.ts`
- Account export: `apps/api/src/account/account-export.ts`
- Account import: `apps/api/src/account/account-import.ts`
- Archive contract: `packages/contracts/src/account/account-export.ts`
- User-device WebSocket hub: `packages/adapters/src/computers/host/user-device-gateway.ts`
- Screen capabilities: `packages/core/src/node/screen-capability.ts`
- Environment parsing: `apps/api/src/env.ts`
- Secret resolution: `packages/core/src/node/secrets-guard.ts`
- Desktop local-host config: `apps/desktop/src/main/this-computer/local-host-config.ts`

---

# Primary source register

## Standards and specifications

- SSE parsing: https://html.spec.whatwg.org/multipage/server-sent-events.html#parsing-an-event-stream
- SSE interpretation: https://html.spec.whatwg.org/multipage/server-sent-events.html#event-stream-interpretation
- SSE Last-Event-ID: https://html.spec.whatwg.org/multipage/server-sent-events.html#last-event-id
- WebSocket RFC 6455: https://www.rfc-editor.org/rfc/rfc6455
- Cookie RFC 6265: https://www.rfc-editor.org/rfc/rfc6265#section-4.1.2
- Cookie SameSite draft: https://datatracker.ietf.org/doc/html/draft-ietf-httpbis-rfc6265bis#attribute-samesite
- WebAuthn Level 3: https://www.w3.org/TR/webauthn-3/
- WebAuthn registration: https://www.w3.org/TR/webauthn-3/#sctn-registering-a-new-credential
- WebAuthn assertion verification: https://www.w3.org/TR/webauthn-3/#sctn-verifying-assertion
- OIDC Core: https://openid.net/specs/openid-connect-core-1_0.html
- OIDC authorization-code flow: https://openid.net/specs/openid-connect-core-1_0.html#CodeFlowAuth
- OIDC token request: https://openid.net/specs/openid-connect-core-1_0.html#TokenRequest
- OIDC ID-token validation: https://openid.net/specs/openid-connect-core-1_0.html#IDTokenValidation
- PKCE RFC 7636: https://www.rfc-editor.org/rfc/rfc7636#section-4
- SCIM RFC 7644: https://www.rfc-editor.org/rfc/rfc7644
- SCIM querying: https://www.rfc-editor.org/rfc/rfc7644#section-2.4
- SCIM authentication: https://www.rfc-editor.org/rfc/rfc7644#section-3

## Hono 4.13.17

- SSE: https://github.com/honojs/hono/blob/v4.13.17/src/helper/streaming/sse.ts
- WebSocket helper: https://github.com/honojs/hono/blob/v4.13.17/src/helper/websocket/index.ts
- Cookies: https://github.com/honojs/hono/blob/v4.13.17/src/utils/cookie.ts
- Proxy: https://github.com/honojs/hono/blob/v4.13.17/src/helper/proxy/index.ts

## oRPC 1.16.2

- Protocol docs: https://v1.orpc.dev/docs/advanced/rpc-protocol
- HTTP docs: https://v1.orpc.dev/docs/adapters/http
- JSON serializer: https://github.com/middleapi/orpc/blob/v1.16.2/packages/client/src/adapters/standard/rpc-json-serializer.ts
- RPC serializer wrapper: https://github.com/middleapi/orpc/blob/v1.16.2/packages/client/src/adapters/standard/rpc-serializer.ts
- Client link codec: https://github.com/middleapi/orpc/blob/v1.16.2/packages/client/src/adapters/standard/rpc-link-codec.ts
- Server codec: https://github.com/middleapi/orpc/blob/v1.16.2/packages/server/src/adapters/standard/rpc-codec.ts
- EventIterator stream: https://github.com/middleapi/orpc/blob/v1.16.2/packages/standard-server-fetch/src/event-iterator.ts
- SSE encoder: https://github.com/middleapi/orpc/blob/v1.16.2/packages/standard-server/src/event-iterator/encoder.ts
- HTTP body conversion: https://github.com/middleapi/orpc/blob/v1.16.2/packages/standard-server-fetch/src/body.ts

## Prisma 7

- Database drivers: https://www.prisma.io/docs/orm/overview/databases/database-drivers
- Prisma 7 upgrade: https://www.prisma.io/docs/orm/more/upgrade-guides/upgrading-versions/upgrading-to-prisma-7
- Query extensions: https://www.prisma.io/docs/orm/prisma-client/client-extensions/query
- No-Rust-engine architecture: https://www.prisma.io/docs/orm/prisma-client/setup-and-configuration/no-rust-engine
- Prisma Client Rust status: https://github.com/Brendonovich/prisma-client-rust#readme

## PostgreSQL

- PostgreSQL 16 RLS: https://www.postgresql.org/docs/16/ddl-rowsecurity.html
- PostgreSQL 18 RLS: https://www.postgresql.org/docs/18/ddl-rowsecurity.html
- PostgreSQL 18 configuration functions: https://www.postgresql.org/docs/18/functions-admin.html#FUNCTIONS-ADMIN-SET
- PostgreSQL 16 NOTIFY: https://www.postgresql.org/docs/16/sql-notify.html
- PostgreSQL 18 NOTIFY: https://www.postgresql.org/docs/18/sql-notify.html
- PostgreSQL 18 LISTEN: https://www.postgresql.org/docs/18/sql-listen.html

## Graphile Worker 0.18.0

- Schema warning: https://worker.graphile.org/docs/schema
- SQL add-job API: https://worker.graphile.org/docs/sql-add-job
- Job keys: https://worker.graphile.org/docs/job-key
- Backoff: https://worker.graphile.org/docs/exponential-backoff
- Configuration: https://worker.graphile.org/docs/config
- Pinned migration 000016: https://github.com/graphile/worker/blob/v0.18.0/sql/000016.sql

## Better Auth 1.7.18

- Cookie defaults: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/cookies/index.ts
- JWT crypto: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/crypto/jwt.ts
- Symmetric crypto: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/crypto/index.ts
- Bearer plugin: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/plugins/bearer/index.ts
- OAuth state: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/oauth2/state.ts
- OAuth token handling: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/oauth2/utils.ts
- Email OTP token: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/plugins/email-otp/otp-token.ts
- Email OTP hashing: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/plugins/email-otp/utils.ts
- Passkey plugin: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/passkey/src/index.ts
- Passkey routes: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/passkey/src/routes.ts
- Expo plugin: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/expo/src/index.ts
- Expo proxy: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/expo/src/routes.ts
- Organization plugin: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/plugins/organization/organization.ts
- Organization roles: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/plugins/organization/access/statement.ts
- Organization member rules: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/better-auth/src/plugins/organization/routes/crud-members.ts
- SCIM transactions: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/scim/src/transaction.ts
- SCIM authentication: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/scim/src/connection-authentication.ts
- OAuth authorization URL: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/core/src/oauth2/create-authorization-url.ts
- ID-token verification: https://github.com/better-auth/better-auth/blob/v1.7.18/packages/core/src/oauth2/verify-id-token.ts
- Password hashing: https://github.com/better-auth/utils/blob/v0.5.1/src/password.node.ts
- Signed-cookie crypto: https://github.com/better-auth/better-call/blob/v1.4.5/packages/better-call/src/crypto.ts

## Rust candidates

- SQLx transaction: https://docs.rs/sqlx/0.9.1/sqlx/struct.Transaction.html
- tokio-postgres client: https://docs.rs/tokio-postgres/0.7.18/tokio_postgres/struct.Client.html
- tokio-postgres transaction: https://docs.rs/tokio-postgres/0.7.18/tokio_postgres/struct.Transaction.html
- tokio-postgres transaction builder: https://docs.rs/tokio-postgres/0.7.18/tokio_postgres/struct.TransactionBuilder.html
- Axum SSE: https://docs.rs/axum/0.8.9/axum/response/sse/
- Axum SSE response: https://docs.rs/axum/0.8.9/axum/response/sse/struct.Sse.html
- Axum SSE event: https://docs.rs/axum/0.8.9/axum/response/sse/struct.Event.html
- Axum SSE keepalive: https://docs.rs/axum/0.8.9/axum/response/sse/struct.KeepAlive.html
- Axum WebSocket upgrade: https://docs.rs/axum/0.8.9/axum/extract/ws/struct.WebSocketUpgrade.html

The Rust crate versions above are current docs.rs versions as of this research. They must be pinned and re-audited when implementation begins.
