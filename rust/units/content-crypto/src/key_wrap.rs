//! Local space-key wrap under a 32-byte master key.
//!
//! Format: unpadded base64url of `iv12 || AES-256-GCM(master key, data key) || tag16`.
//! The AAD binds the Space id and key version. Missing master-key handling, the
//! derived `env` key, and provider selection stay in TypeScript.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;

use crate::error::ContentCryptoError;

const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const KEY_BYTES: usize = 32;
const AAD_VERSION: &str = "rakazo/space-key/v1";
const INVALID_KEY: &str = "Master key must be 32 bytes";
const WRAP_FAILED: &str = "Space key could not be wrapped";

/// A data key sealed under a master key, with the master key id a caller must resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrappedKey {
    pub master_key_id: String,
    pub wrapped_key: String,
}

/// Wraps a 32-byte data key with a fresh random IV.
pub fn wrap_key(
    master_key_id: &str,
    master_key: &[u8; 32],
    data_key: &[u8; 32],
    space_id: &str,
    version: u32,
) -> Result<WrappedKey, ContentCryptoError> {
    let mut iv = [0u8; IV_BYTES];
    let mut random = OsRng;
    random.fill_bytes(&mut iv);
    let body = seal_key(master_key, data_key, space_id, version, iv)?;
    Ok(WrappedKey {
        master_key_id: master_key_id.to_string(),
        wrapped_key: URL_SAFE_NO_PAD.encode(body),
    })
}

/// Opens a wrapped data key under the supplied master key material.
pub fn unwrap_key(
    master_key: &[u8; 32],
    wrapped: &WrappedKey,
    space_id: &str,
    version: u32,
) -> Result<[u8; 32], ContentCryptoError> {
    let message = unwrap_message(&wrapped.master_key_id);
    let body = URL_SAFE_NO_PAD
        .decode(&wrapped.wrapped_key)
        .map_err(|_| ContentCryptoError::InvalidWrappedKey(message.clone()))?;
    if body.len() < IV_BYTES + TAG_BYTES {
        return Err(ContentCryptoError::InvalidWrappedKey(message));
    }

    let (iv, sealed) = body.split_at(IV_BYTES);
    let aad = wrap_aad(space_id, version);
    let cipher = cipher_for(master_key, &message)?;
    let plaintext = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(iv),
                Payload {
                    msg: sealed,
                    aad: &aad,
                },
            )
            .map_err(|_| ContentCryptoError::InvalidWrappedKey(message.clone()))?,
    );
    if plaintext.len() != KEY_BYTES {
        return Err(ContentCryptoError::InvalidWrappedKey(message));
    }

    let mut key = [0u8; KEY_BYTES];
    key.copy_from_slice(plaintext.as_slice());
    Ok(key)
}

fn unwrap_message(master_key_id: &str) -> String {
    format!("Space key could not be unwrapped with master key {master_key_id}")
}

fn cipher_for(master_key: &[u8; 32], message: &str) -> Result<Aes256Gcm, ContentCryptoError> {
    Aes256Gcm::new_from_slice(master_key)
        .map_err(|_| ContentCryptoError::InvalidWrappedKey(message.to_string()))
}

fn wrap_aad(space_id: &str, version: u32) -> Vec<u8> {
    format!("{AAD_VERSION}\0{space_id}\0{version}").into_bytes()
}

/// Seals with the supplied IV. Production always passes a fresh random IV.
fn seal_key(
    master_key: &[u8; 32],
    data_key: &[u8; 32],
    space_id: &str,
    version: u32,
    iv: [u8; IV_BYTES],
) -> Result<Vec<u8>, ContentCryptoError> {
    let cipher = Aes256Gcm::new_from_slice(master_key)
        .map_err(|_| ContentCryptoError::InvalidKey(INVALID_KEY.to_string()))?;
    let aad = wrap_aad(space_id, version);
    let sealed = cipher
        .encrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: data_key,
                aad: &aad,
            },
        )
        .map_err(|_| ContentCryptoError::InvalidKey(WRAP_FAILED.to_string()))?;

    let mut body = Vec::with_capacity(IV_BYTES + sealed.len());
    body.extend_from_slice(&iv);
    body.extend_from_slice(&sealed);
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER_KEY: [u8; 32] = [
        0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xab, 0xac, 0xad, 0xae,
        0xaf, 0xb0, 0xb1, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xbb, 0xbc, 0xbd,
        0xbe, 0xbf,
    ];
    const DATA_KEY: [u8; 32] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d,
        0x1e, 0x1f,
    ];
    const WRAP_VECTOR_BODY: &str =
        "DA0ODxAREhMUFRYXftV-uk9LS9gVLWMXhZTlG7e9H943K33moQKdvTytbKMB5mNLWt7rFGFxcHjAPbA-";

    #[test]
    fn aad_is_byte_exact() {
        assert_eq!(
            wrap_aad("space-1", 1),
            b"rakazo/space-key/v1\0space-1\x001".to_vec()
        );
    }

    #[test]
    fn fixed_iv_wrap_matches_the_node_vector() {
        let iv = [12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23];
        let body = seal_key(&MASTER_KEY, &DATA_KEY, "space-1", 1, iv).expect("seal");
        assert_eq!(URL_SAFE_NO_PAD.encode(body), WRAP_VECTOR_BODY);
    }
}
