use std::fmt;

/// Public decryption failure, matching `ContentDecryptionError` in TypeScript.
pub const DEFAULT_DECRYPTION_MESSAGE: &str = "Encrypted content could not be decrypted";
/// Public failure when a ciphertext header names a different data key.
pub const WRONG_KEY_MESSAGE: &str = "Encrypted content names another key";
/// Artifact header is absent, incomplete, or not an artifact at end of input.
pub const ARTIFACT_HEADER_MALFORMED_MESSAGE: &str = "Encrypted artifact header is malformed";
/// Artifact final segment is missing or shorter than its tag.
pub const ARTIFACT_TRUNCATED_MESSAGE: &str = "Encrypted artifact is truncated";
/// Artifact segment failed authentication.
pub const ARTIFACT_AUTHENTICATION_MESSAGE: &str = "Encrypted artifact failed authentication";
/// Artifact header names a different data key than the opener was given.
pub const ARTIFACT_WRONG_KEY_MESSAGE: &str = "Encrypted artifact names another key";
/// Seal-side key id longer than the header length byte can carry.
pub const SPACE_KEY_ID_TOO_LONG_MESSAGE: &str = "Space key id is too long";
/// Proof-only limit when a stream would need more than `u32::MAX` segments.
pub const ARTIFACT_TOO_LONG_MESSAGE: &str = "Encrypted artifact is too long";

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
    /// Artifact decryption failed; the message is one of the public artifact errors.
    ArtifactDecryption(String),
    /// Artifact sealing failed before any segment was written.
    ArtifactSeal(String),
}

impl ContentCryptoError {
    /// The error class name a JavaScript caller would observe.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Decryption(_) | Self::InvalidCiphertext | Self::ArtifactDecryption(_) => {
                "ContentDecryptionError"
            }
            Self::InvalidKey(_) => "ContentCryptoError",
            Self::InvalidWrappedKey(_) | Self::ArtifactSeal(_) => "Error",
        }
    }
}

impl fmt::Display for ContentCryptoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decryption(message)
            | Self::InvalidKey(message)
            | Self::InvalidWrappedKey(message)
            | Self::ArtifactDecryption(message)
            | Self::ArtifactSeal(message) => formatter.write_str(message),
            // Malformed base64 is indistinguishable from a failed decryption to callers.
            Self::InvalidCiphertext => formatter.write_str(DEFAULT_DECRYPTION_MESSAGE),
        }
    }
}

impl std::error::Error for ContentCryptoError {}
