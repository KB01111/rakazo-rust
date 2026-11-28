//! Proof-only Rust primitives for Rakazo content encryption.
//!
//! This crate is not imported by `rust/app` or any production caller. It proves the
//! `rkz1` text AEAD, local space-key wrap, and `RKZA\x01` artifact stream against
//! the TypeScript implementation. Prisma, the key ring, policy, and callers stay in
//! TypeScript.

pub mod artifact;
pub mod error;
pub mod key_wrap;
pub mod text;

pub use artifact::{
    ARTIFACT_MAGIC, ARTIFACT_NONCE_PREFIX, ARTIFACT_SEGMENT, ARTIFACT_TAG, ArtifactHeader,
    HeaderParse, Opener, Sealer, artifact_key_id, is_sealed_artifact, parse_artifact_header,
};
pub use error::ContentCryptoError;
pub use key_wrap::{WrappedKey, unwrap_key, wrap_key};
pub use text::{
    ContentLocation, DataKey, ciphertext_key_id, decrypt_text, encrypt_text, is_ciphertext,
};
