# Sealed artifact Rust proof

## Goal

Extend `rust/units/content-crypto` with the `RKZA\x01` artifact sealer/opener and prove it against the TypeScript implementation with fixed and cross-language vectors. Proof-only; no production integration.

Design and exact vectors: `rust/research/content-artifact.md`.

## Status (2026-11-28)

All four tasks are implemented and verified. The proof surface is `src/artifact.rs`, the test-only CLI operations `seal_artifact`, `open_artifact`, and `parse_artifact_head`, and the same-package harness `packages/db/scripts/content-artifact-cross.test.mjs` (imported by `content-crypto-cross.test.mjs`).

- Rust: 41 tests pass (8 unit, 17 artifact integration, 16 existing text/wrap integration).
- Cross-language: 16 Node cases pass (7 new artifact cases plus the existing 9).
- Fixed vectors and SHA-256 values match the research table for all eight sizes.
- Remaining production boundary: asynchronous key lookup and `ContentKeyRing`, PostgreSQL key storage, Prisma/RLS, artifact stores and rewrite/migration, `AbortSignal`, packaging, `$sealed` JSON, and a caller benchmark. No production import, traffic, or performance claim.

## Global constraints

- No production TypeScript, Prisma, storage, or caller change.
- No N-API or Wasm packaging.
- Rust 1.100.0, edition 2024, no unsafe, no reachable panics.
- Valid UTF-8 key ids only for parity; document the invalid-UTF-8 divergence.
- Synthetic keys and payloads only.
- No performance claim.

## Task 1: Header and error surface

Implement:

```rust
pub const ARTIFACT_MAGIC: [u8; 5] = *b"RKZA\x01";
pub const ARTIFACT_SEGMENT: usize = 64 * 1024;

pub struct ArtifactHeader { key_id, nonce_prefix, raw }

pub enum HeaderParse { NeedMore, NotSealed, Malformed, Complete(ArtifactHeader) }

pub fn is_sealed_artifact(head: &[u8]) -> bool;
pub fn artifact_key_id(head: &[u8]) -> Option<&str>;
pub fn parse_artifact_header(head: &[u8]) -> HeaderParse;
```

Tests first:

- empty and partial magic
- exact `6+L` key-id availability
- empty, colon, NUL, multibyte, and 255-byte key ids
- >255-byte header / bad length
- truncated header at every length
- bad magic

## Task 2: Sealer and opener

Implement incremental `Sealer` and `Opener` from the research doc. Test:

- sizes 0, 1, 31, 65,535, 65,536, 65,537, 131,072, 200,001
- one chunk, 1-byte, 9,973-byte, zero chunks, and boundary splits
- fixed-prefix bytes and SHA-256 values
- extra empty final segment at exact multiples
- wrong key, space, file; tamper; drop; append; reorder; duplicate; splice; truncation
- wrong key-id error before decrypt
- 255-byte key id succeeds; 256 fails with `Space key id is too long`
- counter overflow checked
- no secret material in errors

## Task 3: CLI and cross-language proof

Extend the test-only CLI with:

```json
{"op":"seal_artifact","key":{...},"fileId":"file-1","prefix":"a0...","chunks":["hex"]}
{"op":"open_artifact","key":{...},"fileId":"file-1","chunks":["hex"]}
{"op":"parse_artifact_head","head":"hex"}
```

Extend the same-package proof:

- Rust fixed-prefix seal against an independent Node `createCipheriv` oracle
- Rust seal -> TypeScript `openArtifact`
- TypeScript `sealArtifact` -> Rust open
- header helpers both ways
- error name/message parity
- random-prefix structural parity
- the chunking matrix

## Task 4: Verification and checkpoint

```sh
cargo fmt --check --manifest-path rust/units/content-crypto/Cargo.toml
cargo clippy --manifest-path rust/units/content-crypto/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/units/content-crypto/Cargo.toml --locked
cargo build --manifest-path rust/units/content-crypto/Cargo.toml --locked
CONTENT_CRYPTO_CLI=<absolute path> node --import=tsx --test packages/db/scripts/content-crypto-cross.test.mjs
rtk pnpm exec biome check packages/db/scripts/content-crypto-cross.test.mjs
rtk pnpm checks
git diff --check
```

Update `rust/MAP.md`, `rust/HANDOFF.md`, this plan, and `rust/research/content-artifact.md` with exact counts and the remaining production boundary.

Verified 2026-11-28:

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --locked` (41/41), and `cargo build --locked` pass.
- The cross-language harness passes 16/16 through `content-crypto-cross.test.mjs`.
- Biome passes both Node scripts; `pnpm checks` passes 161/161; `git diff --check` is clean.
- `pnpm exec`/`pnpm checks` added unrelated `@pnpm/exe` entries to `pnpm-lock.yaml`; the file was restored and is not part of the commit.

Commit with a public-safe message. Do not push. Return status, commit SHA, test summary, and concerns.
