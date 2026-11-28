//! `rkz1` text ciphertext.
//!
//! Format: `rkz1:<space key id>:<unpadded base64url(iv12 || ciphertext || tag16)>`.
//! AES-256-GCM binds the table, column, row id, owner, and the key's Space into the
//! AAD, so a value copied or moved anywhere else fails authentication.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand_core::{OsRng, RngCore};

use crate::error::{ContentCryptoError, DEFAULT_DECRYPTION_MESSAGE, WRONG_KEY_MESSAGE};

/// Header every versioned content ciphertext starts with.
pub const CIPHERTEXT_PREFIX: &str = "rkz1:";

const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const AAD_VERSION: &str = "rakazo/content/v1";
const INVALID_KEY_ID: &str = "Space key id must be nonempty and contain no colon";
const INVALID_KEY: &str = "Space key must be 32 bytes";
const ENCRYPT_FAILED: &str = "Content could not be encrypted";

/// AES-256-GCM data key for one Space, with the stored key row id that travels in headers.
#[derive(Clone, PartialEq, Eq)]
pub struct DataKey {
    pub id: String,
    pub space_id: String,
    pub version: u32,
    pub key: [u8; 32],
}

/// Where an encrypted value lives. Every field is bound into the AAD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentLocation {
    pub table: String,
    pub column: String,
    pub row_id: String,
    pub owner: String,
}

/// The nonempty key id between `rkz1:` and the next colon, or `None` when there is none.
pub fn ciphertext_key_id(value: &str) -> Option<&str> {
    let rest = value.strip_prefix(CIPHERTEXT_PREFIX)?;
    let end = rest.find(':')?;
    if end == 0 { None } else { Some(&rest[..end]) }
}

/// True when the value carries a usable `rkz1` header.
pub fn is_ciphertext(value: &str) -> bool {
    ciphertext_key_id(value).is_some()
}

/// Encrypts UTF-8 text for one location with a fresh random IV.
pub fn encrypt_text(
    key: &DataKey,
    location: &ContentLocation,
    plaintext: &str,
) -> Result<String, ContentCryptoError> {
    if key.id.is_empty() || key.id.contains(':') {
        return Err(ContentCryptoError::InvalidKey(INVALID_KEY_ID.to_string()));
    }
    let mut iv = [0u8; IV_BYTES];
    let mut random = OsRng;
    random.fill_bytes(&mut iv);
    let body = seal_text(key, location, plaintext, iv)?;
    let encoded = URL_SAFE_NO_PAD.encode(body);
    Ok(format!("{CIPHERTEXT_PREFIX}{}:{encoded}", key.id))
}

/// Decrypts a value after checking the header names this key.
pub fn decrypt_text(
    key: &DataKey,
    location: &ContentLocation,
    value: &str,
) -> Result<String, ContentCryptoError> {
    let key_id = ciphertext_key_id(value);
    if key_id != Some(key.id.as_str()) {
        return Err(ContentCryptoError::Decryption(
            WRONG_KEY_MESSAGE.to_string(),
        ));
    }

    let header_bytes = CIPHERTEXT_PREFIX.len() + key.id.len() + 1;
    let encoded = value
        .get(header_bytes..)
        .ok_or(ContentCryptoError::InvalidCiphertext)?;
    let body = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| ContentCryptoError::InvalidCiphertext)?;
    if body.len() < IV_BYTES + TAG_BYTES {
        return Err(ContentCryptoError::Decryption(
            DEFAULT_DECRYPTION_MESSAGE.to_string(),
        ));
    }

    let (iv, sealed) = body.split_at(IV_BYTES);
    let aad = content_aad(location, &key.space_id);
    let cipher = cipher_for(&key.key)?;
    let plaintext = cipher
        .decrypt(
            Nonce::from_slice(iv),
            Payload {
                msg: sealed,
                aad: &aad,
            },
        )
        .map_err(|_| ContentCryptoError::Decryption(DEFAULT_DECRYPTION_MESSAGE.to_string()))?;
    // Node's Buffer.toString("utf8") replaces invalid sequences instead of failing.
    Ok(String::from_utf8_lossy(&plaintext).into_owned())
}

fn cipher_for(key: &[u8; 32]) -> Result<Aes256Gcm, ContentCryptoError> {
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| ContentCryptoError::InvalidKey(INVALID_KEY.to_string()))
}

fn content_aad(location: &ContentLocation, space_id: &str) -> Vec<u8> {
    format!(
        "{AAD_VERSION}\0{}\0{}\0{}\0{}\0{space_id}",
        location.table, location.column, location.row_id, location.owner
    )
    .into_bytes()
}

/// Seals with the supplied IV. Production always passes a fresh random IV.
fn seal_text(
    key: &DataKey,
    location: &ContentLocation,
    plaintext: &str,
    iv: [u8; IV_BYTES],
) -> Result<Vec<u8>, ContentCryptoError> {
    let aad = content_aad(location, &key.space_id);
    let cipher = cipher_for(&key.key)?;
    let sealed = cipher
        .encrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: plaintext.as_bytes(),
                aad: &aad,
            },
        )
        .map_err(|_| ContentCryptoError::InvalidKey(ENCRYPT_FAILED.to_string()))?;

    let mut body = Vec::with_capacity(IV_BYTES + sealed.len());
    body.extend_from_slice(&iv);
    body.extend_from_slice(&sealed);
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT_VECTOR_KEY: [u8; 32] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d,
        0x1e, 0x1f,
    ];
    const TEXT_VECTOR_PLAINTEXT: &str = "hello\nworld \0 café 😀 漢字 e\u{301}";
    const TEXT_VECTOR_BODY: &str =
        "AAECAwQFBgcICQoLL2e6d6rvtXT_LfOrsckbDOUVLhQA5Mf8GIFZJ_jEl5Jk3C-ZbHdC3HjWSKGsciCauFuS";

    fn location() -> ContentLocation {
        ContentLocation {
            table: "messages".to_string(),
            column: "blocks".to_string(),
            row_id: "row-1".to_string(),
            owner: "thread-1".to_string(),
        }
    }

    #[test]
    fn aad_is_byte_exact() {
        assert_eq!(
            content_aad(&location(), "space-1"),
            b"rakazo/content/v1\0messages\0blocks\0row-1\0thread-1\0space-1".to_vec()
        );
    }

    #[test]
    fn fixed_iv_encryption_matches_the_node_vector() {
        let key = DataKey {
            id: "key-1".to_string(),
            space_id: "space-1".to_string(),
            version: 1,
            key: TEXT_VECTOR_KEY,
        };
        let iv = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        let body = seal_text(&key, &location(), TEXT_VECTOR_PLAINTEXT, iv).expect("seal");
        assert_eq!(URL_SAFE_NO_PAD.encode(body), TEXT_VECTOR_BODY);
    }
}
