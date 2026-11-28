//! Proof-only Rust primitives for Rakazo content encryption.
//!
//! This crate is not imported by `rust/app` or any production caller. It proves the
//! `rkz1` text AEAD and local space-key wrap formats against the TypeScript
//! implementation. Prisma, the key ring, policy, and callers stay in TypeScript.

pub mod error;
pub mod key_wrap;
pub mod text;

pub use error::ContentCryptoError;
pub use key_wrap::{WrappedKey, unwrap_key, wrap_key};
pub use text::{
    ContentLocation, DataKey, ciphertext_key_id, decrypt_text, encrypt_text, is_ciphertext,
};
