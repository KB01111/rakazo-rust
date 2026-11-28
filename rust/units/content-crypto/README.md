# content-crypto

Proof-only Rust primitives for Rakazo content encryption. This crate is not imported
by `rust/app` or any production caller, and it does not replace the TypeScript
implementation.

Ported surface:

- `rkz1` text AES-256-GCM encryption and decryption.
- Local space-key wrap and unwrap under a 32-byte master key.
- `RKZA\x01` artifact header parsing, sealing, and opening.

Stays TypeScript: `content-encryption.ts`, `ContentKeyRing`, the PostgreSQL key store,
Prisma, RLS, model policy, `env` master-key derivation (`HKDF-SHA256`), provider
selection, asynchronously resolved artifact keys, artifact stores, `$sealed` JSON,
and blind-index tokens.

## Formats

Text ciphertext:

```text
rkz1:<space key id>:<unpadded base64url(iv12 || ciphertext || tag16)>
```

- Header key id is the nonempty text between the first and second colon.
- AAD: UTF-8 `rakazo/content/v1\0<table>\0<column>\0<rowId>\0<owner>\0<spaceId>`.
- A fresh random 12-byte IV per call.
- Decryption checks the key id before decoding the body, then rejects bodies shorter
  than 28 bytes and authentication failures with the default public message.

Space-key wrap:

```text
<unpadded base64url(iv12 || AES-256-GCM(masterKey, dataKey) || tag16)>
```

- AAD: UTF-8 `rakazo/space-key/v1\0<spaceId>\0<version>`.
- A fresh random 12-byte IV per call.
- Unwrap rejects bodies shorter than 28 bytes, authentication failures, and any
  authenticated plaintext that is not 32 bytes.

Artifact stream:

```text
"RKZA" 0x01 | u8 keyIdLength L | L key-id bytes | 8-byte nonce prefix
segment = AES-256-GCM(plaintext 0..65536, nonce = prefix || u32be counter, tag 16)
```

- Header length is `14 + L`, at most 269 bytes.
- A full plaintext segment is 65,536 bytes. The final segment is shorter, possibly
  empty, so an exact multiple emits an extra empty final segment.
- AAD: raw header bytes, then `0x00`, space id, `0x00`, file id, `0x00`, and the
  final flag (`1` final, `0` not).
- Opening checks the header key id before decrypting any segment, yields authenticated
  full segments as they complete, and authenticates the final segment at end of input.
- The explicit nonce prefix is a test-only seam; `Sealer::new(..., None)` picks a
  fresh random prefix.

Public errors preserve the TypeScript text:

- `Encrypted content could not be decrypted`
- `Encrypted content names another key`
- `Space key could not be unwrapped with master key <id>`
- `Encrypted artifact header is malformed`
- `Encrypted artifact is truncated`
- `Encrypted artifact failed authentication`
- `Encrypted artifact names another key`
- `Space key id is too long` (plain `Error`, seal side)

## Proof CLI

`src/cli.rs` and `content-crypto-cli` exist only for
`packages/db/scripts/content-crypto-cross.test.mjs`, which imports the artifact
sibling `content-artifact-cross.test.mjs`. The binary reads one JSON request per
stdin line and writes one response per stdout line. It is test-only: never import,
spawn, or ship it from a product path.

```json
{"op":"encrypt_text","key":{...},"location":{...},"plaintext":"..."}
{"op":"decrypt_text","key":{...},"location":{...},"value":"..."}
{"op":"wrap_key","master_key_id":"...","master_key":"hex","data_key":"hex","space_id":"...","version":1}
{"op":"unwrap_key","master_key":"hex","wrapped":{...},"space_id":"...","version":1}
{"op":"seal_artifact","key":{...},"fileId":"file-1","prefix":"hex8","chunks":["hex"]}
{"op":"open_artifact","key":{...},"fileId":"file-1","chunks":["hex"]}
{"op":"parse_artifact_head","head":"hex"}
```

`seal_artifact` returns `{"header":"hex","segments":["hex"],"bytes":"hex"}` and omits
`prefix` to use a random one. `open_artifact` returns the plaintext hex. The
`parse_artifact_head` result reports `sealed`, `keyId`, `state`
(`need_more`, `not_sealed`, `malformed`, or `complete`), `raw`, and `noncePrefix`.
Responses are `{"ok":true,"result":...}` or
`{"ok":false,"error":{"name":"...","message":"..."}}`. Request objects use camelCase
for `spaceId`, `rowId`, `masterKeyId`, `wrappedKey`, and `fileId`.

## Verification

```sh
cargo fmt --check --manifest-path rust/units/content-crypto/Cargo.toml
cargo clippy --manifest-path rust/units/content-crypto/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/units/content-crypto/Cargo.toml --locked
cargo build --manifest-path rust/units/content-crypto/Cargo.toml --locked
CONTENT_CRYPTO_CLI=<absolute path> node --import=tsx --test packages/db/scripts/content-crypto-cross.test.mjs
```

All keys and plaintext are synthetic. The crate makes no performance claim: there is
no caller-level benchmark and no production bridge in this unit.

## Known limits

- The Rust decoder requires canonical unpadded base64url. Node's `Buffer.from`
  accepts some noncanonical and padded input, so the two differ on malformed bodies.
  The cross-language corpus uses canonical base64url.
- Authenticated text that is not valid UTF-8 is read with replacement characters,
  matching Node's `Buffer.toString("utf8")`.
- Encryption rejects an empty key id or one containing a colon, because such a value
  cannot round-trip through the `rkz1` header. Stored key ids are nonempty and
  colon-free.
- Artifact key ids may be empty, contain colons or NULs, or be multibyte; only the
  UTF-8 byte length (0..=255) matters. Valid UTF-8 is required for parity. Node
  decodes an invalid UTF-8 id lossily and recomputes the header length from the
  replacement string, while Rust reports the header malformed; that divergence is
  documented and excluded from the parity corpus.
- Artifact segments are independently authenticated. Whole-segment splicing between
  two files with different file ids fails authentication; splicing whole valid
  segments within the same space, file id, key, and prefix is accepted by design,
  because the format does not add a whole-stream MAC.
- Segment counters are checked without wrapping. The sealer returns plain
  `Error("Encrypted artifact is too long")` for a stream beyond `u32::MAX` segments.
  The opener accepts counter `0xFFFFFFFF` and reports the next counter as
  `ContentDecryptionError("Encrypted artifact failed authentication")`, matching
  TypeScript's caught range error. This is proof-only; no real file approaches the
  limit.
- Asynchronous `keyFor` lookup, the key ring, artifact stores, `AbortSignal`
  cancellation, N-API/Wasm packaging, and `$sealed` JSON are not part of this crate.
  There is no caller-level benchmark or performance claim.
