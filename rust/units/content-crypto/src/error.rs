use std::fmt;

/// Public decryption failure, matching `ContentDecryptionError` in TypeScript.
pub const DEFAULT_DECRYPTION_MESSAGE: &str = "Encrypted content could not be decrypted";
/// Public failure when a ciphertext header names a different data key.
pub const WRONG_KEY_MESSAGE: &str = "Encrypted content names another key";

/// Failures the content-crypto primitives expose to callers.
///
/// Messages are part of the public contract. They never contain key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentCryptoError {
    /// Authenticated decryption failed or the value named another key.
    Decryption(String),
    /// The body is not canonical unpadded base64url.
    InvalidCiphertext,
    /// The caller supplied key material or a key id the format cannot represent.
    InvalidKey(String),
    /// A wrapped space key could not be opened under the supplied master key.
    InvalidWrappedKey(String),
}

impl ContentCryptoError {
    /// The error class name a JavaScript caller would observe.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Decryption(_) | Self::InvalidCiphertext => "ContentDecryptionError",
            Self::InvalidKey(_) => "ContentCryptoError",
            Self::InvalidWrappedKey(_) => "Error",
        }
    }
}

impl fmt::Display for ContentCryptoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decryption(message)
            | Self::InvalidKey(message)
            | Self::InvalidWrappedKey(message) => formatter.write_str(message),
            // Malformed base64 is indistinguishable from a failed decryption to callers.
            Self::InvalidCiphertext => formatter.write_str(DEFAULT_DECRYPTION_MESSAGE),
        }
    }
}

impl std::error::Error for ContentCryptoError {}
