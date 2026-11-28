# Content crypto primitive Rust port

## Goal

Build a standalone Rust crate for the narrow, portable content-crypto primitives:

- `rkz1` text AES-256-GCM encryption and decryption.
- Local space-key wrap and unwrap under a master key.

Prove both directions against the TypeScript implementation with synthetic vectors. Do not replace `content-encryption.ts`, `ContentKeyRing`, Prisma, or any production caller.

## Global constraints

- No production TypeScript or database change.
- No bridge/enable step in this unit.
- Rust 1.100.0, edition 2024, no unsafe.
- No `unwrap`/`expect`/`panic!` on reachable errors.
- Preserve exact AAD, base64url, IV/tag sizes, key IDs, and public error text.
- Use synthetic keys and plaintext only.
- Keep proof-only code clearly marked; it must not be imported by `rust/app`.
- No performance claim without a caller-level benchmark.

## Crate

Create `rust/units/content-crypto/` as an isolated package with `[workspace]`.

```text
Cargo.toml
Cargo.lock
src/lib.rs
src/error.rs
src/text.rs
src/key_wrap.rs
src/cli.rs
src/main.rs
tests/vectors.rs
README.md
```

Dependencies:

- `aes-gcm`
- `base64`
- `hex`
- `rand_core` with `getrandom`
- `serde`, `serde_json` for the proof CLI only
- `zeroize`

## Public types

```rust
pub struct DataKey {
    pub id: String,
    pub space_id: String,
    pub version: u32,
    pub key: [u8; 32],
}

pub struct ContentLocation {
    pub table: String,
    pub column: String,
    pub row_id: String,
    pub owner: String,
}

pub struct WrappedKey {
    pub master_key_id: String,
    pub wrapped_key: String,
}

pub enum ContentCryptoError {
    Decryption(String),
    InvalidCiphertext,
    InvalidKey(String),
    InvalidWrappedKey(String),
}
```

Names and messages:

- `ContentDecryptionError` maps to `Decryption`.
- Default decryption message: `Encrypted content could not be decrypted`.
- Wrong key id: `Encrypted content names another key`.
- Short body or authentication failure: default message.
- Unwrap failure: `Space key could not be unwrapped with master key <id>`.

## Text format

- Prefix `rkz1:`.
- Header key id is the nonempty text between the first and second colon.
- Body is unpadded base64url of `iv12 || ciphertext || tag16`.
- AES-256-GCM.
- AAD is UTF-8 `rakazo/content/v1\0<table>\0<column>\0<rowId>\0<owner>\0<spaceId>`.
- Encryption generates a fresh random 12-byte IV per call.
- Decryption rejects a key-id mismatch before decoding the body.
- Decryption rejects bodies shorter than 28 bytes.
- UTF-8 plaintext in and out.

Functions:

```rust
pub fn ciphertext_key_id(value: &str) -> Option<&str>;
pub fn is_ciphertext(value: &str) -> bool;
pub fn encrypt_text(
    key: &DataKey,
    location: &ContentLocation,
    plaintext: &str,
) -> Result<String, ContentCryptoError>;
pub fn decrypt_text(
    key: &DataKey,
    location: &ContentLocation,
    value: &str,
) -> Result<String, ContentCryptoError>;
```

## Key-wrap format

- AES-256-GCM under a 32-byte master key.
- Body is unpadded base64url of `iv12 || ciphertext || tag16`.
- AAD is UTF-8 `rakazo/space-key/v1\0<spaceId>\0<version>`.
- Wrap generates a fresh random 12-byte IV.
- Unwrap rejects bodies shorter than 28 bytes.
- Missing master-key handling stays in TypeScript; Rust receives the key material.

Functions:

```rust
pub fn wrap_key(
    master_key_id: &str,
    master_key: &[u8; 32],
    data_key: &[u8; 32],
    space_id: &str,
    version: u32,
) -> Result<WrappedKey, ContentCryptoError>;

pub fn unwrap_key(
    master_key: &[u8; 32],
    wrapped: &WrappedKey,
    space_id: &str,
    version: u32,
) -> Result<[u8; 32], ContentCryptoError>;
```

## Tests

Rust tests:

- Ciphertext key-id parsing for empty/valid/malformed values.
- Encrypt/decrypt round trip for ASCII, emoji, CJK, combining marks, and NUL bytes.
- Wrong key id, wrong space, wrong location field, tampered IV/ciphertext/tag, short body.
- Key-wrap round trip; wrong master key, space, version, tampered body, short body.
- Random IV differs across calls.
- AAD byte-exact construction.
- No secret material in error text.

Cross-language harness:

`packages/db/scripts/content-crypto-cross.test.mjs`

- Spawns `rust/units/content-crypto/target/debug/content-crypto-cli` or a path from `CONTENT_CRYPTO_CLI`.
- Imports the real TypeScript functions via `tsx`.
- Generates synthetic fixed keys, locations, and plaintexts.
- Node encrypt to Rust decrypt, Rust encrypt to Node decrypt.
- Node wrap to Rust unwrap, Rust wrap to Node unwrap.
- Tamper and wrong-context cases assert the same public messages.
- Asserts Rust ciphertext has the `rkz1:<id>:` prefix and valid base64url.
- No network, database, or filesystem state beyond temp stdout.

CLI protocol, test-only:

```json
{"op":"encrypt_text","key":{...},"location":{...},"plaintext":"..."}
{"op":"decrypt_text","key":{...},"location":{...},"value":"..."}
{"op":"wrap_key","master_key_id":"...","master_key":"hex","data_key":"hex","space_id":"...","version":1}
{"op":"unwrap_key","master_key":"hex","wrapped":{...},"space_id":"...","version":1}
```

Outputs `{ "ok": true, "result": ... }` or `{ "ok": false, "error": { "name": "...", "message": "..." } }`.

## Verification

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

## Docs and checkpoint

- Update `rust/MAP.md` with the narrow unit state and the production boundary.
- Update `rust/HANDOFF.md` with exact proof results and next blockers.
- Add `rust/GLOSSARY.md` terms if new.
- Update `rust/research/content-crypto.md` only if evidence changes.
- Commit with a public-safe message. Do not push. Return status, commit SHA, test summary, and concerns.
