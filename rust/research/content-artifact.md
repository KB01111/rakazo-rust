# Sealed artifact Rust proof

## Verdict

GO for a proof-only Rust implementation of `RKZA\x01` artifact sealing and opening. NO-GO for production replacement or N-API. Extend `rust/units/content-crypto` and its test-only CLI; keep all stores, key rings, Prisma, and callers in TypeScript.

## Proof status (2026-11-28)

Implemented in `rust/units/content-crypto/src/artifact.rs` with the test-only CLI operations `seal_artifact`, `open_artifact`, and `parse_artifact_head`.

- Rust: 41 tests pass (8 unit, 17 artifact integration, 16 existing text/wrap integration). They cover every header prefix length, empty/colon/NUL/multibyte/255-byte ids, invalid UTF-8, bad magic, the eight fixed sizes, one/zero/1-byte/9,973-byte chunking, header and segment boundary splits, exact-multiple empty final segments, wrong key/space/file, tamper, drop, append, reorder, duplicate, cross-file splice, truncation, wrong key id before decrypt, the 255/256-byte limit, both counter limits, and secret-free errors.
- Cross-language: 16 Node cases pass (7 new artifact cases plus the existing 9). The new cases cover the fixed-prefix seal against an independent Node `createCipheriv` oracle with the full bytes for 0/1 and SHA-256 for all eight sizes, Rust seal to TypeScript `openArtifact`, TypeScript `sealArtifact` to Rust open, header helpers both ways, error name/message parity across 19 malformed/tampered/wrong-context cases, random-prefix structure, the chunking matrix, and header/segment boundary splits.
- Fixed vectors, full hex for 0/1, and all SHA-256 values match the table below.
- Remaining production boundary: asynchronous `keyFor` resolution and `ContentKeyRing`, PostgreSQL key storage and Prisma/RLS, all artifact stores and rewrite/migration, `AbortSignal` plumbing, N-API or Wasm packaging, `$sealed` JSON, and a caller-inclusive benchmark. There is no performance claim and no production import.
- Known limits and differences: invalid UTF-8 key ids (Node lossy, Rust malformed); the seal-side counter limit is a plain `Error`, the opener counter limit reports authentication like TypeScript; and whole-segment splicing within the same space/file id/key/prefix is accepted by design (cross-file splicing fails because the file id is in the AAD).

## Format

Header:

```text
"RKZA" 0x01
u8 key-id UTF-8 byte length L (0..=255)
L key-id UTF-8 bytes
8 random nonce-prefix bytes
```

Header length `14 + L`; maximum 269 bytes.

Segment:

- Plaintext segment: 65,536 bytes, except the final segment, which is `0..65,535` bytes. An exact multiple therefore has an extra empty final segment.
- Nonce: 8-byte prefix + 4-byte big-endian counter starting at 0.
- AAD: raw header bytes + `0x00` + space id + `0x00` + file id + `0x00` + final flag (`1` final, `0` not).
- Body: AES-256-GCM ciphertext + 16-byte tag.
- Sealed output: header, full segments (`65,552` bytes), final segment (`plaintext + 16`).
- Open output: full 65,536-byte plaintext chunks, then final `0..65,535`.

## Behavior

- `isSealedArtifact(head)` checks magic only.
- `artifactKeyId(head)` returns the id once `6+L` bytes exist; empty ids are allowed, as are colons, NULs, and multibyte UTF-8.
- `sealArtifact` validates key-id UTF-8 length <= 255 before emitting anything. Error is plain `Error("Space key id is too long")`.
- Seal is lazy and chunk-agnostic. First yield is the header, then sealed segments.
- Open buffers the header, calls `keyFor` once, and rejects a key whose `id` differs before decrypting.
- Open yields authenticated full segments immediately; the final segment is authenticated at EOF. Callers must stage/discard because earlier plaintext can be emitted before a truncated final is detected.
- Segments are independently authenticated. Whole-segment splicing between files with different file ids fails because the file id is in the AAD; splicing whole valid segments within one space/file id/key/prefix is accepted by design, because the format has no whole-stream MAC.
- Neither side accepts `AbortSignal`; cancellation is by stopping iteration.
- Counter overflow above `u32::MAX` must be a checked error, not a wrap. The sealer rejects a stream that would need more than `u32::MAX` segments with plain `Error("Encrypted artifact is too long")`, because sealing has no decryption failure to report. The opener accepts counter `0xFFFFFFFF` and reports the next counter as `ContentDecryptionError("Encrypted artifact failed authentication")`, matching TypeScript's caught range error. No real file approaches this limit.
- Use a growing buffer, not quadratic repeated concatenation, for tiny chunks.

## Errors

All artifact decryption failures, including opener counter exhaustion, are `ContentDecryptionError`:

- `Encrypted artifact header is malformed`
  - EOF before a header completes.
  - No key id by EOF.
  - Non-sealed input by EOF or after 269 buffered bytes.
- `Encrypted artifact is truncated`
  - Final segment has fewer than 16 bytes.
  - At EOF a full 65,552-byte segment remains.
- `Encrypted artifact failed authentication`
  - GCM failure, wrong space/file/key, tampered prefix/ciphertext/tag, reordered/dropped/duplicated segments, cross-file splicing, final-flag mismatch, or opener counter exhaustion past `0xFFFFFFFF`.
- `Encrypted artifact names another key`
  - `keyFor` returns a key with a different id.

Seal-side overlong key id and seal-side counter exhaustion are plain `Error`, not `ContentDecryptionError`.

## Rust boundary

```rust
pub const ARTIFACT_MAGIC: [u8; 5] = *b"RKZA\x01";
pub const ARTIFACT_SEGMENT: usize = 64 * 1024;
pub const ARTIFACT_NONCE_PREFIX: usize = 8;
pub const ARTIFACT_TAG: usize = 16;

pub struct ArtifactHeader {
    pub key_id: String,
    pub nonce_prefix: [u8; 8],
    pub raw: Vec<u8>,
}

pub enum HeaderParse {
    NeedMore,
    NotSealed,
    Malformed,
    Complete(ArtifactHeader),
}

pub fn is_sealed_artifact(head: &[u8]) -> bool;
pub fn artifact_key_id(head: &[u8]) -> Option<&str>;
pub fn parse_artifact_header(head: &[u8]) -> HeaderParse;

pub struct Sealer { /* ... */ }
impl Sealer {
    pub fn new(key: &DataKey, file_id: &str, prefix: Option<[u8; 8]>) -> Result<Self, ContentCryptoError>;
    pub fn header(&self) -> &[u8];
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<u8>, ContentCryptoError>;
    pub fn finish(&mut self) -> Result<Vec<u8>, ContentCryptoError>;
}

pub struct Opener { /* ... */ }
impl Opener {
    pub fn new(key: DataKey, file_id: &str) -> Self;
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<u8>, ContentCryptoError>;
    pub fn finish(&mut self) -> Result<Vec<u8>, ContentCryptoError>;
}
```

The explicit prefix is a test-only seam; random by default in production-shaped use.

## Invalid UTF-8 decision

The required proof uses valid UTF-8 key ids. Node decodes the id lossily and recomputes header length from the replacement string for invalid bytes, which can diverge from raw `L`. Document that divergence; do not claim parity for invalid UTF-8 ids without a dedicated corpus.

## Fixed vectors

Parameters:

- key id `key-1`, space `space-1`, version 1
- key bytes `00..1f`
- file id `file-1`
- prefix `a0 a1 a2 a3 a4 a5 a6 a7`
- header hex `524b5a4101056b65792d31a0a1a2a3a4a5a6a7`
- plaintext byte `i = (i * 131 + 7) & 0xff`

| Plaintext | Full segments | Final | Sealed bytes | SHA-256 |
| --- | --- | --- | --- | --- |
| 0 | 0 | 0 | 35 | `a8e0d7280efdbf39396ade8c64928c98598a961721dbc9f90673bef9bd5c9cdf` |
| 1 | 0 | 1 | 36 | `2dcc8f0cf26915e3cd6c05c1a230ed753a4859c0cd84159aca695d9171139804` |
| 31 | 0 | 31 | 66 | `703329785c49bfa35bb33be3a3956c16ef94739634f0f5c3c4db793d0f6b70f4` |
| 65,535 | 0 | 65,535 | 65,570 | `b930b1b98219e19e1fc7dd892f4f2cde2ace3bc1db3b3b939cc6d928bab941fc` |
| 65,536 | 1 | 0 | 65,587 | `ba52a268c03365bddadb5d222f7d765ecdde6a6903503a8a5490a07361232848` |
| 65,537 | 1 | 1 | 65,588 | `d73cec2646a498f5a7f930c1f2d78a128da134512caf68d6f11bae1043128155` |
| 131,072 | 2 | 0 | 131,139 | `42bb8a857e5e72ff43fe13829a977317daca621a4fd5ede82a958d74d8dc0870` |
| 200,001 | 3 | 3,393 | 200,084 | `46300bae161c8bfb7a0a49de00b7422bbe9640e8ffd2610409cb76dee95a8ec1` |

Full hex:

- 0 bytes: `524b5a4101056b65792d31a0a1a2a3a4a5a6a7aa87932249dd351954c02cfcf7958355`
- 1 byte (`0x07`): `524b5a4101056b65792d31a0a1a2a3a4a5a6a7f9310c08155e3d681709cd728e3d99c8df`

## Test corpus

Rust:

- header parse at every length and bad magic
- sizes `0, 1, 31, 65,535, 65,536, 65,537, 131,072, 200,001`
- chunking: one chunk, 1-byte, 9,973-byte, zero chunks, splits around header/segment boundaries
- exact output framing and fixed vectors
- wrong key/space/file, tamper, drop, append, reorder, duplicate, splice, truncation
- empty final segment for exact multiples
- 255-byte key id succeeds; 256 fails as plain Error
- counter overflow checked
- no secrets in errors

Cross-language:

- Rust fixed-prefix seal against independent Node `createCipheriv` oracle (full bytes for 0/1, hashes for the rest)
- Rust seal -> production `openArtifact`
- production `sealArtifact` -> Rust open
- header helpers both ways
- error name/message parity
- structural parity for random-prefix output
- chunkings as above

## Harness

Extend `packages/db/scripts/content-crypto-cross.test.mjs` or add a sibling in the same package. Extend the existing test-only CLI:

```json
{"op":"seal_artifact","key":{...},"fileId":"file-1","prefix":"a0...","chunks":["hex"]}
{"op":"open_artifact","key":{...},"fileId":"file-1","chunks":["hex"]}
{"op":"parse_artifact_head","head":"hex"}
```

Return bytes as hex. Set an explicit `maxBuffer`. No database, network, or filesystem state.

## Out of scope

- `ContentKeyRing`, `PgSpaceKeyStore`, Prisma, RLS, migrations
- local/object/home artifact stores and rewrite/migration
- `AbortSignal` plumbing, production import, Wasm/N-API packaging
- `$sealed` JSON and blind-index tokens
- performance claims

## Sources

- `packages/db/src/encryption/content-crypto.ts:226-366`
- `packages/db/src/encryption/content-crypto.test.ts:168-213`
- `packages/adapters/src/storage/{artifacts,artifact-store-factory,home-object-store}.ts`
- `packages/adapter-kit/src/interfaces.ts:526-565`
- `rust/units/content-crypto`
- `packages/db/scripts/content-crypto-cross.test.mjs`
- `rust/research/content-crypto.md`
