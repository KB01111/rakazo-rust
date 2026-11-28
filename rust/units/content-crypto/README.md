# content-crypto

Proof-only Rust primitives for Rakazo content encryption. This crate is not imported
by `rust/app` or any production caller, and it does not replace the TypeScript
implementation.

Ported surface:

- `rkz1` text AES-256-GCM encryption and decryption.
- Local space-key wrap and unwrap under a 32-byte master key.

Stays TypeScript: `content-encryption.ts`, `ContentKeyRing`, the PostgreSQL key store,
Prisma, RLS, model policy, `env` master-key derivation (`HKDF-SHA256`), provider
selection, artifact streaming, `$sealed` JSON, and blind-index tokens.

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

Public errors preserve the TypeScript text:

- `Encrypted content could not be decrypted`
- `Encrypted content names another key`
- `Space key could not be unwrapped with master key <id>`

## Proof CLI

`src/cli.rs` and `content-crypto-cli` exist only for
`packages/db/scripts/content-crypto-cross.test.mjs`. The binary reads one JSON request per
stdin line and writes one response per stdout line. It is test-only: never import,
spawn, or ship it from a product path.

```json
{"op":"encrypt_text","key":{...},"location":{...},"plaintext":"..."}
{"op":"decrypt_text","key":{...},"location":{...},"value":"..."}
{"op":"wrap_key","master_key_id":"...","master_key":"hex","data_key":"hex","space_id":"...","version":1}
{"op":"unwrap_key","master_key":"hex","wrapped":{...},"space_id":"...","version":1}
```

Responses are `{"ok":true,"result":...}` or
`{"ok":false,"error":{"name":"...","message":"..."}}`. Request objects use camelCase
for `spaceId`, `rowId`, `masterKeyId`, and `wrappedKey`.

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
- Artifact streaming (`RKZA\x01`), key-ring caching, and master-key lookup are not
  part of this crate.
