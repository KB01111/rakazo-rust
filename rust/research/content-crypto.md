# Content crypto Rust boundary

## Verdict

GO for a narrow standalone Rust crate at the primitive boundary: `rkz1` text AEAD, local space-key wrap/unwrap, and artifact streaming.

NO-GO for replacing `content-encryption.ts` as a unit. Prisma extension, key ring, PostgreSQL store, migrations, AsyncLocalStorage, and model policy stay TypeScript.

CONDITIONAL for `$sealed` JSON and blind-index tokens. They depend on JavaScript JSON and Unicode/UTF-16 behavior that is not yet proven byte-for-byte.

## Proof status (2026-11-28)

`rust/units/content-crypto` now proves the three portable primitives in both directions against the TypeScript functions: 41 native tests and 16 cross-language cases pass. Fixed synthetic vectors pin the exact AAD, IV/tag layout, and canonical unpadded base64url body for `rkz1` text and key wrap, plus artifact header, segment framing, and SHA-256 values. The production functions still have no IV or nonce seam; the fixed vectors were generated with Node's AES-256-GCM directly and are only test data. Artifact vectors, chunking, tamper cases, and error parity are documented in `rust/research/content-artifact.md`.

This is a primitive and artifact-stream proof, not a Wave 2 completion. No caller-level benchmark exists under ADR-015, no bridge or error-identity design exists, and the key ring, PostgreSQL store, Prisma extension, RLS, policy, artifact stores, asynchronous `keyFor`, and master-key lookup remain TypeScript. `$sealed` JSON and blind-index tokens are unchanged.

One known divergence remains: Rust rejects noncanonical base64url, while Node's `Buffer.from` accepts some padded and noncanonical input. The corpus uses canonical unpadded base64url. Authenticated text that is not valid UTF-8 is read with replacement characters to match Node's `Buffer.toString("utf8")`.

## Portable now

### `rkz1` text ciphertext

Format:

```text
rkz1:<space key id>:<base64url(iv || ciphertext || tag)>
```

- AES-256-GCM, 12-byte IV, 16-byte tag.
- AAD: UTF-8 `rakazo/content/v1\0<table>\0<column>\0<rowId>\0<owner>\0<spaceId>`.
- `ciphertextKeyId` returns the non-empty text between `rkz1:` and the next `:`.
- Node base64url is unpadded.

### Space-key wrapping

- `wrappedKey` = base64url(`iv12 || AES-256-GCM(masterKey, dataKey) || tag16`).
- AAD: UTF-8 `rakazo/space-key/v1\0<spaceId>\0<version>`.
- Derived `env` master key: HKDF-SHA256 over the raw `resolveEncryptionKey` value, salt `rakazo`, info `rakazo/content-master-key/v1`, 32 bytes.
- `ENCRYPTION_MASTER_KEYS` entries are `id:key`, comma-separated, trimmed. IDs match `^[A-Za-z0-9_-]{1,32}$`, cannot be `env`, must be unique. Key material is 64 hex characters or Base64, exactly 32 bytes.
- Vault scopes use `user:<member id>` and `vault:<space id>`.

### Artifact stream

- Magic `RKZA\x01`.
- Header: magic + 1-byte key-id length + key id UTF-8 + 8-byte nonce prefix.
- Segment plaintext: 64 KiB.
- Nonce: 8-byte prefix + 4-byte big-endian counter at offset 8.
- AAD: full header + UTF-8 `\0<spaceId>\0<fileId>\0` + final byte (`1` final, `0` not final).
- Segment body: AES-GCM ciphertext + 16-byte tag.
- Final segment is always shorter than 64 KiB, possibly empty.

## Keep TypeScript

- `ContentKeyRing`, `PgSpaceKeyStore`, TTL cache, in-flight coalescing, `AbortSignal`, `runAsSystem`.
- `withContentEncryption`, `contentEncryptionOf`, `loadSpaceContentKeys`, `verifyContentKeys`.
- `migrateContent`, `rewrapSpaceKeys`, `rotateSpaceDataKeys`, `contentEncryptionStatus`.
- Prisma `$extends`, `_runtimeDataModel`, `Prisma.sql`, `DbNull`/`JsonNull`/`AnyNull`.
- `createRowId`; Rust takes caller-provided key and row IDs.
- `wrapped:v1` and X25519: separate units.

## `$sealed` envelope

`sealJson` seals each array element separately. Each sealed element keeps selected plaintext scalar keys and adds `$sealed` containing the ciphertext of `JSON.stringify(item)`. On read, `$sealed` is authoritative, stripped, and replaced by the parsed original. Unsealed elements pass through.

`JSON.stringify`/`JSON.parse` semantics are not `serde_json`: key order, `1.0`, `-0`, `1e21`, `1e-7`, large integers, `NaN`/`Infinity`, and lone surrogates differ. Prefer a boundary that accepts and returns pre-serialized JSON text, not `serde_json::Value`.

## Blind index

- Search key: HKDF-SHA256 of the data key, empty salt, info `rakazo/search/v1`, 32 bytes.
- Token: HMAC-SHA256 of UTF-8 `<domain>\0<term>`, first 4 bytes as signed big-endian i32.
- Domains: `word`, `prefix`, `han-pair`.
- Terms: NFKC, JavaScript `toLowerCase`, `/[\p{L}\p{N}]+/gu`.
- Prefixes: lengths 2 through `min(term.length, 10)` in UTF-16 units.
- Han pairs: adjacent code points where either is `\p{Script=Han}`, at most 512 distinct pairs per message.
- Index tokens sort ascending; query tokens preserve query order and may duplicate.

Blockers: NFKC and Unicode version, JS lowercase, and UTF-16 prefix slicing that can split an astral pair. Node currently reports ICU 78.2/Unicode 17.0; Rust 1.100 uses Unicode 18.0.0. Do not port until a cross-language corpus passes.

## Error contracts

`ContentDecryptionError` has name `ContentDecryptionError` and default message `Encrypted content could not be decrypted`. Specific messages include:

- `Encrypted content names another key`
- `Encrypted content belongs to another space`
- `Encrypted rows need their id and owner`
- `Encrypted <table> rows need their space`
- `Encrypted artifact is truncated`
- `Encrypted artifact failed authentication`
- `Encrypted artifact header is malformed`
- `Encrypted artifact names another key`
- `Vault item names no key`
- `Vault item names a key that no longer exists`
- `Vault item names another vault's key`
- `Inbound message names another Space's key`

`VaultKeyOwnerGoneError` has its own identity. Key-store, KMS, and database errors must stay plain, not collapse into decryption errors.

## Required first proof

Text-AEAD, key-wrap, and artifact vectors now exist in the proof crate, generated with Node's AES-256-GCM directly using fixed synthetic IVs or nonce prefixes. They are test data, not a production seam. Before any Wave 2 completion claim:

1. Keep any fixed-IV or fixed-nonce seam in test-support code only, never production.
2. Extend the synthetic Node oracle corpus to artifact segment boundaries and the remaining tampering and error cases; done. The artifact oracle, chunking matrix, tamper/splice/truncation cases, and error parity are in `rust/research/content-artifact.md`. Text AEAD and key wrapping remain covered by their existing corpus.
3. Prove Node decrypts Rust output and Rust decrypts Node output for every covered primitive; done for text AEAD, key wrap, and artifacts. No production integration is claimed.
4. Pin the Node/V8/ICU/Unicode versions in corpus metadata when a versioned corpus is committed.
5. Benchmark large text and artifact throughput against ADR-015; no caller-level benchmark exists yet.

## Blockers

- No deterministic IV/nonce seam in production functions.
- JavaScript JSON serialization for `$sealed`.
- NFKC/JS lowercase/UTF-16 blind-index parity.
- Node base64 permissiveness versus strict Rust decoders.
- Prisma/RLS/AsyncLocalStorage coupling.
- Error identity across the bridge.
- Async artifact streams and wasm memory.
- RustCrypto performance versus Node/OpenSSL needs measurement.

## Sources

- `packages/db/src/encryption/content-crypto.ts`
- `packages/db/src/encryption/content-keys.ts`
- `packages/db/src/encryption/content-encryption.ts`
- `packages/db/src/encryption/content-migration.ts`
- `packages/db/src/encryption/content-crypto.test.ts`
- `packages/db/src/encryption/content-keys.test.ts`
- `packages/db/src/encryption/content-encryption.postgres.test.ts`
- `packages/adapters/src/secrets/key-provider-conformance.test.ts`
- `packages/core/src/node/sealed-box.test.ts`
- `rust/research/unicode-lowercase-parity.md`
