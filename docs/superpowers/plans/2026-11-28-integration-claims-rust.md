# Public integration claims in Rust

## Goal

Move the public `GET /api/v1/integration-claims` route from Node to the Rust API service in the disposable topology, preserving its database query, ordering, deduplication, JSON, and cache header exactly. Everything else stays Node.

## Global constraints

- Topology-only; no production Compose, Caddy, deploy, updater, or health-check change.
- No auth, encryption, or write path. The route reads two plaintext columns.
- Edge routes exact `GET`/`HEAD /api/v1/integration-claims` only; all other methods/paths stay Node.
- Rust 1.100.0; edition 2024.
- No unsafe, no reachable panics, no secrets in logs.
- Synthetic test rows only.

## Node contract

`GET /api/v1/integration-claims` returns:

```json
{"claims":[{"slug":"acme","website":"https://acme.test"}]}
```

- Query: `status = 'approved'`, `claim IS NOT NULL`, order `reviewedAt DESC`.
- Keep the first row per non-empty claim; skip rows with no website.
- `website` is returned exactly as stored.
- Status 200.
- `cache-control: public, max-age=300`.
- `content-type: application/json`.
- Hono dispatches HEAD through GET without a body.
- Other methods are not this route.

## Task 1: Rust query and pure dedupe

In `rust/api`:

- Add `src/claims.rs`.
- Use SQLx against the existing pool.
- Query:

```sql
SELECT claim, website
FROM plugin_submissions
WHERE status = 'approved' AND claim IS NOT NULL
ORDER BY "reviewedAt" DESC
```

- Deduplicate by claim in returned order; skip `website IS NULL`; preserve `slug`, `website` field order.
- Add a pure `dedupe_claims(rows) -> Vec<IntegrationClaim>` tested without a database.
- Add the route `GET/HEAD /api/v1/integration-claims`.
- Add the exact cache header.
- A recognised database outage returns 503 `Service Unavailable` with `Retry-After: 5`; other DB or query failures return 500 `Internal Server Error`. Neither exposes SQL or connection text.

Tests:

- empty result
- one claim
- duplicate claim keeps newest
- null website skipped
- claim with empty website? Preserve behavior (Node `!row.website` skips empty string, so skip empty)
- null `reviewedAt` ordering matches PostgreSQL
- field order and exact JSON
- HEAD no body
- cache header
- DB failure sanitized

## Task 2: Edge route

Add the exact route:

```toml
"GET /api/v1/integration-claims" = { mode = "on", upstream = "health" }
```

- Allow HEAD via the GET route.
- Reject wildcard or other methods.
- Tests prove POST, `OPTIONS`, `/API/...`, trailing slash, encoded path, and query variants stay Node.
- Preserve raw query/path for the exact route.

## Task 3: Topology seed and proof

- In `packages/testkit/src/cli/edge-topology.ts`, seed synthetic `plugin_submissions` rows before the proof:

```text
pending claim ignored
approved claim with website, older
approved same claim with newer website
approved claim with null website
approved no claim
```

- Use `docker compose exec postgres psql` with a transaction-safe insert; no production data.
- Extend `scripts/edge/topology-proof.mjs` to:
  - fetch direct Node `/api/v1/integration-claims`
  - fetch through edge
  - assert exact body equality
  - assert one claim, newest website wins, null website skipped
  - assert `cache-control`, content type, HEAD no body
  - assert a POST and encoded path still reach Node behavior

## Task 4: Verification and docs

```sh
cargo fmt --check --manifest-path rust/api/Cargo.toml
cargo clippy --manifest-path rust/api/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/api/Cargo.toml --locked
cargo fmt --check --manifest-path rust/edge/Cargo.toml
cargo clippy --manifest-path rust/edge/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/edge/Cargo.toml --locked
pnpm test:edge-topology --skip-build
rtk pnpm --filter @rakazo/testkit check
rtk pnpm checks
git diff --check
```

Run the full Compose gate if images rebuild cleanly; otherwise report it blocked and keep the static proof current.

Update `rust/MAP.md`, `rust/HANDOFF.md`, and the plan with evidence. Commit only intended files. Do not push. Return status, commit SHA, test summary, and concerns.

## Evidence (2026-11-28)

- Implementation: `rust/api/src/claims.rs` adds the exact `GET`/`HEAD` route, SQLx query, pure dedupe, cache header, HEAD behavior, and Node's error split: a recognised database outage is 503 `Service Unavailable` with `Retry-After: 5`, and any other failure is 500 `Internal Server Error`, both without driver text. `rust/api/src/lib.rs` exposes the combined router; `rust/api/src/db.rs` shares the existing pool; `rust/api/src/main.rs` serves both route groups.
- Edge: `rust/edge/src/config.rs` accepts the exact raw claims path in addition to `/health` and `/ready`, and rejects every other method or path. `infra/compose/edge-topology.toml` adds only the exact GET route to the existing `health` upstream.
- Tests: 37 `rust/api` tests pass on Windows (7 unit, 3 bin, 27 integration) and 97 `rust/edge` tests pass. New coverage: pure dedupe (empty, one, duplicate, null/empty claim, null/empty website, order), exact JSON bytes, cache header, HEAD, method/path boundaries, the sanitized 503 outage and 500 failure responses, exact claims routing, and rejected POST/OPTIONS/uppercase/trailing-slash/encoded/query/wildcard variants.
- PostgreSQL parity: `CLAIMS_PARITY=1 DATABASE_URL=<local disposable migrated database> node --import=tsx --test apps/api/scripts/claims-parity.test.mjs` passed 1/1 on PostgreSQL 18, comparing Node's real `approvedIntegrationClaims` with the Rust service byte for byte, including null-`reviewedAt` ordering.
- Topology: `packages/testkit/src/cli/edge-topology.ts` seeds the five synthetic rows in one transaction; `scripts/edge/topology-proof.mjs` compares direct Node and edge, asserts one claim, newest website, null-website skip, field order, cache/content-type, HEAD, and Node fallback for POST, an encoded path, and a query.
- Verification: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass for both crates; `cargo test --locked` passes for both; `pnpm --filter @rakazo/testkit check` passes; `pnpm checks` passes 161/161; `git diff --check` is clean; `pnpm test:edge-topology` passes the full gate.
- Not changed: production Compose, Caddy, deploy scripts, the updater, container health checks, auth, encryption, and every write path.

### Database-error parity fix (2026-11-28)

- The first implementation answered a generic sanitized 500 for every loader failure. Node's `handleHttpError` answers a recognised `databaseOutage.failed` error with `503 Service Unavailable` and `Retry-After: 5`, and any other failure with `500 Internal Server Error`; both are `text/plain; charset=UTF-8`.
- `rust/api/src/claims.rs` now classifies pool timeout/close, worker crash, database I/O, and PostgreSQL codes `08000`, `08001`, `08003`, `08004`, `08006`, `25006`, `53300`, `57P01`, `57P02`, and `57P03` as the recognised outage. Everything else stays 500. The body and headers are constant, so no driver text can appear.
- Tests: classifier cases for every recognised code and the non-outage codes; route responses assert 503 with `Service Unavailable`, `text/plain; charset=UTF-8`, `Retry-After: 5`, and 500 with `Internal Server Error`, `text/plain; charset=UTF-8`, no `Retry-After`, and no synthetic driver detail.
- Verification: `rust/api` now has 40 tests (9 unit, 3 bin, 28 integration); fmt, clippy, PostgreSQL claims parity, and the rebuilt topology gate pass.
