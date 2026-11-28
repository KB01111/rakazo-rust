//! `RKZA\x01` sealed artifact header and segmented AES-256-GCM stream.
//!
//! The header is `"RKZA" 0x01`, a `u8` UTF-8 key-id byte length, the key id, and
//! an 8-byte random nonce prefix. Each segment is AES-256-GCM with a nonce of the
//! prefix plus a 4-byte big-endian counter, and its AAD binds the raw header, the
//! space id, the file id, and whether the segment is final.
//!
//! The explicit nonce prefix is a test-only seam. Production-shaped use picks a
//! fresh random prefix.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use rand_core::{OsRng, RngCore};

use crate::error::{
    ARTIFACT_AUTHENTICATION_MESSAGE, ARTIFACT_HEADER_MALFORMED_MESSAGE, ARTIFACT_TOO_LONG_MESSAGE,
    ARTIFACT_TRUNCATED_MESSAGE, ARTIFACT_WRONG_KEY_MESSAGE, ContentCryptoError,
    SPACE_KEY_ID_TOO_LONG_MESSAGE,
};
use crate::text::DataKey;

/// Every sealed artifact starts with these bytes.
pub const ARTIFACT_MAGIC: [u8; 5] = *b"RKZA\x01";
/// Plaintext bytes per full segment.
pub const ARTIFACT_SEGMENT: usize = 64 * 1024;
/// Random bytes at the start of every segment nonce.
pub const ARTIFACT_NONCE_PREFIX: usize = 8;
/// Authentication tag bytes at the end of every sealed segment.
pub const ARTIFACT_TAG: usize = 16;

const NONCE_BYTES: usize = 12;
const HEADER_FIXED: usize = ARTIFACT_MAGIC.len() + 1 + ARTIFACT_NONCE_PREFIX;
const SEALED_SEGMENT: usize = ARTIFACT_SEGMENT + ARTIFACT_TAG;
const SEAL_FAILED: &str = "Encrypted artifact could not be sealed";

/// A parsed artifact header. `raw` is the exact bytes bound into every segment AAD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactHeader {
    /// UTF-8 key id from the header.
    pub key_id: String,
    /// Random 8-byte segment nonce prefix.
    pub nonce_prefix: [u8; ARTIFACT_NONCE_PREFIX],
    /// The complete header bytes.
    pub raw: Vec<u8>,
}

/// Result of reading an artifact header from a possibly partial buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderParse {
    /// The buffer is a prefix of a header; more bytes may complete it.
    NeedMore,
    /// The buffer does not start with the artifact magic.
    NotSealed,
    /// The magic and length are present but the header cannot be used.
    Malformed,
    /// The complete header.
    Complete(ArtifactHeader),
}

/// True when `head` starts with the artifact magic. Shorter prefixes are not sealed.
pub fn is_sealed_artifact(head: &[u8]) -> bool {
    head.starts_with(&ARTIFACT_MAGIC)
}

/// The header key id once `6 + length` bytes exist, or `None` while incomplete.
///
/// Node decodes an invalid UTF-8 id lossily; Rust requires valid UTF-8, so that
/// case is a documented divergence rather than parity.
pub fn artifact_key_id(head: &[u8]) -> Option<&str> {
    if !is_sealed_artifact(head) {
        return None;
    }
    let length = *head.get(ARTIFACT_MAGIC.len())? as usize;
    let start = ARTIFACT_MAGIC.len() + 1;
    let end = start.checked_add(length)?;
    std::str::from_utf8(head.get(start..end)?).ok()
}

/// Parses a header without consuming segment bytes.
pub fn parse_artifact_header(head: &[u8]) -> HeaderParse {
    if head.len() < ARTIFACT_MAGIC.len() {
        return if ARTIFACT_MAGIC.starts_with(head) {
            HeaderParse::NeedMore
        } else {
            HeaderParse::NotSealed
        };
    }
    if !is_sealed_artifact(head) {
        return HeaderParse::NotSealed;
    }
    let Some(&length) = head.get(ARTIFACT_MAGIC.len()) else {
        return HeaderParse::NeedMore;
    };
    let length = length as usize;
    let need = HEADER_FIXED + length;
    if head.len() < need {
        return HeaderParse::NeedMore;
    }
    let id_start = ARTIFACT_MAGIC.len() + 1;
    let id_end = id_start + length;
    let Some(key_id) = head
        .get(id_start..id_end)
        .and_then(|id| std::str::from_utf8(id).ok())
    else {
        return HeaderParse::Malformed;
    };
    let Some(prefix) = head
        .get(id_end..need)
        .and_then(|bytes| <[u8; ARTIFACT_NONCE_PREFIX]>::try_from(bytes).ok())
    else {
        return HeaderParse::Malformed;
    };
    let Some(raw) = head.get(..need) else {
        return HeaderParse::Malformed;
    };
    HeaderParse::Complete(ArtifactHeader {
        key_id: key_id.to_string(),
        nonce_prefix: prefix,
        raw: raw.to_vec(),
    })
}

/// Incremental sealer. `header` is separate from segment output.
pub struct Sealer {
    cipher: Aes256Gcm,
    space_id: String,
    file_id: String,
    header: Vec<u8>,
    prefix: [u8; ARTIFACT_NONCE_PREFIX],
    buffer: Vec<u8>,
    counter: u32,
}

impl Sealer {
    /// Builds a sealer, validating that the key id fits the header length byte.
    ///
    /// The prefix is a test-only seam; pass `None` for a fresh random prefix.
    pub fn new(
        key: &DataKey,
        file_id: &str,
        prefix: Option<[u8; ARTIFACT_NONCE_PREFIX]>,
    ) -> Result<Self, ContentCryptoError> {
        let key_id = key.id.as_bytes();
        if key_id.len() > u8::MAX as usize {
            return Err(ContentCryptoError::ArtifactSeal(
                SPACE_KEY_ID_TOO_LONG_MESSAGE.to_string(),
            ));
        }
        let cipher = Aes256Gcm::new_from_slice(&key.key)
            .map_err(|_| ContentCryptoError::ArtifactSeal(SEAL_FAILED.to_string()))?;
        let prefix = prefix.unwrap_or_else(random_prefix);
        let mut header = Vec::with_capacity(HEADER_FIXED + key_id.len());
        header.extend_from_slice(&ARTIFACT_MAGIC);
        header.push(key_id.len() as u8);
        header.extend_from_slice(key_id);
        header.extend_from_slice(&prefix);
        Ok(Self {
            cipher,
            space_id: key.space_id.clone(),
            file_id: file_id.to_string(),
            header,
            prefix,
            buffer: Vec::with_capacity(ARTIFACT_SEGMENT),
            counter: 0,
        })
    }

    /// The exact header bytes a caller must write before the segment output.
    pub fn header(&self) -> &[u8] {
        &self.header
    }

    /// Adds plaintext and returns every sealed segment completed by this call.
    ///
    /// A full 64 KiB segment is held until more input or `finish` because an exact
    /// multiple needs an extra empty final segment to distinguish it from truncation.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<u8>, ContentCryptoError> {
        let mut output = Vec::new();
        let mut rest = chunk;
        while !rest.is_empty() {
            if self.buffer.len() == ARTIFACT_SEGMENT {
                output.extend_from_slice(&self.seal_segment(false)?);
                self.buffer.clear();
            }
            let room = ARTIFACT_SEGMENT - self.buffer.len();
            let take = room.min(rest.len());
            let (head, tail) = rest.split_at(take);
            self.buffer.extend_from_slice(head);
            rest = tail;
            if self.buffer.len() == ARTIFACT_SEGMENT && !rest.is_empty() {
                output.extend_from_slice(&self.seal_segment(false)?);
                self.buffer.clear();
            }
        }
        Ok(output)
    }

    /// Seals the final segment and returns it. Always emits at least the 16-byte tag.
    pub fn finish(&mut self) -> Result<Vec<u8>, ContentCryptoError> {
        let mut output = Vec::new();
        if self.buffer.len() == ARTIFACT_SEGMENT {
            output.extend_from_slice(&self.seal_segment(false)?);
            self.buffer.clear();
        }
        output.extend_from_slice(&self.seal_segment(true)?);
        self.buffer.clear();
        Ok(output)
    }

    fn seal_segment(&mut self, final_segment: bool) -> Result<Vec<u8>, ContentCryptoError> {
        let next = self.counter.checked_add(1).ok_or_else(|| {
            ContentCryptoError::ArtifactSeal(ARTIFACT_TOO_LONG_MESSAGE.to_string())
        })?;
        let nonce = segment_nonce(self.prefix, self.counter);
        let aad = artifact_aad(&self.header, &self.space_id, &self.file_id, final_segment);
        let sealed = self
            .cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &self.buffer,
                    aad: &aad,
                },
            )
            .map_err(|_| ContentCryptoError::ArtifactSeal(SEAL_FAILED.to_string()))?;
        self.counter = next;
        Ok(sealed)
    }
}

/// Incremental opener. The caller supplies the key directly instead of a `keyFor`.
pub struct Opener {
    key: [u8; 32],
    key_id: String,
    space_id: String,
    file_id: String,
    header: Option<Vec<u8>>,
    prefix: [u8; ARTIFACT_NONCE_PREFIX],
    buffer: Vec<u8>,
    counter: u64,
}

impl Opener {
    /// Builds an opener for one file. The key id is checked against the header first.
    pub fn new(key: DataKey, file_id: &str) -> Self {
        Self {
            key: key.key,
            key_id: key.id,
            space_id: key.space_id,
            file_id: file_id.to_string(),
            header: None,
            prefix: [0u8; ARTIFACT_NONCE_PREFIX],
            buffer: Vec::new(),
            counter: 0,
        }
    }

    /// Adds sealed bytes and returns every authenticated full segment completed.
    ///
    /// Earlier plaintext can be returned before a truncated final segment is
    /// detected, matching the TypeScript generator; callers must stage or discard.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<u8>, ContentCryptoError> {
        self.buffer.extend_from_slice(chunk);
        let mut output = Vec::new();
        if self.header.is_none() {
            match parse_artifact_header(&self.buffer) {
                HeaderParse::NeedMore => return Ok(output),
                HeaderParse::NotSealed | HeaderParse::Malformed => {
                    return Err(header_malformed());
                }
                HeaderParse::Complete(header) => {
                    if header.key_id != self.key_id {
                        return Err(wrong_key());
                    }
                    self.buffer.drain(..header.raw.len());
                    self.prefix = header.nonce_prefix;
                    self.header = Some(header.raw);
                    self.counter = 0;
                }
            }
        }
        while self.buffer.len() > SEALED_SEGMENT {
            let segment = self
                .buffer
                .get(..SEALED_SEGMENT)
                .ok_or_else(header_malformed)?
                .to_vec();
            output.extend_from_slice(&self.open_segment(&segment, false)?);
            self.buffer.drain(..SEALED_SEGMENT);
        }
        Ok(output)
    }

    /// Authenticates the final segment after the source ends.
    pub fn finish(&mut self) -> Result<Vec<u8>, ContentCryptoError> {
        if self.header.is_none() {
            return Err(header_malformed());
        }
        if self.buffer.len() >= SEALED_SEGMENT {
            return Err(truncated());
        }
        let segment = std::mem::take(&mut self.buffer);
        self.open_segment(&segment, true)
    }

    fn open_segment(
        &mut self,
        sealed: &[u8],
        final_segment: bool,
    ) -> Result<Vec<u8>, ContentCryptoError> {
        if sealed.len() < ARTIFACT_TAG {
            return Err(truncated());
        }
        // TypeScript's counter is a Number and its nonce writer only accepts a
        // 32-bit value. It decrypts segment 0xFFFFFFFF, then catches the range
        // error when the next segment is attempted, as an authentication failure.
        let counter = u32::try_from(self.counter).map_err(|_| authentication_failed())?;
        let header = self.header.as_deref().ok_or_else(header_malformed)?;
        let nonce = segment_nonce(self.prefix, counter);
        let aad = artifact_aad(header, &self.space_id, &self.file_id, final_segment);
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| authentication_failed())?;
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: sealed,
                    aad: &aad,
                },
            )
            .map_err(|_| authentication_failed())?;
        self.counter += 1;
        Ok(plaintext)
    }
}

fn random_prefix() -> [u8; ARTIFACT_NONCE_PREFIX] {
    let mut prefix = [0u8; ARTIFACT_NONCE_PREFIX];
    let mut random = OsRng;
    random.fill_bytes(&mut prefix);
    prefix
}

fn segment_nonce(prefix: [u8; ARTIFACT_NONCE_PREFIX], counter: u32) -> [u8; NONCE_BYTES] {
    let mut nonce = [0u8; NONCE_BYTES];
    nonce[..ARTIFACT_NONCE_PREFIX].copy_from_slice(&prefix);
    nonce[ARTIFACT_NONCE_PREFIX..].copy_from_slice(&counter.to_be_bytes());
    nonce
}

fn artifact_aad(header: &[u8], space_id: &str, file_id: &str, final_segment: bool) -> Vec<u8> {
    let mut aad = Vec::with_capacity(header.len() + space_id.len() + file_id.len() + 4);
    aad.extend_from_slice(header);
    aad.push(0);
    aad.extend_from_slice(space_id.as_bytes());
    aad.push(0);
    aad.extend_from_slice(file_id.as_bytes());
    aad.push(0);
    aad.push(u8::from(final_segment));
    aad
}

fn header_malformed() -> ContentCryptoError {
    ContentCryptoError::ArtifactDecryption(ARTIFACT_HEADER_MALFORMED_MESSAGE.to_string())
}

fn truncated() -> ContentCryptoError {
    ContentCryptoError::ArtifactDecryption(ARTIFACT_TRUNCATED_MESSAGE.to_string())
}

fn authentication_failed() -> ContentCryptoError {
    ContentCryptoError::ArtifactDecryption(ARTIFACT_AUTHENTICATION_MESSAGE.to_string())
}

fn wrong_key() -> ContentCryptoError {
    ContentCryptoError::ArtifactDecryption(ARTIFACT_WRONG_KEY_MESSAGE.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREFIX: [u8; ARTIFACT_NONCE_PREFIX] = [0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7];

    fn data_key() -> DataKey {
        DataKey {
            id: "key-1".to_string(),
            space_id: "space-1".to_string(),
            version: 1,
            key: [0x11; 32],
        }
    }

    #[test]
    fn nonce_is_prefix_plus_a_big_endian_counter() {
        assert_eq!(
            segment_nonce(PREFIX, 1),
            [0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0, 0, 0, 1]
        );
        assert_eq!(
            segment_nonce(PREFIX, 0x0102_0304),
            [0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 1, 2, 3, 4]
        );
    }

    #[test]
    fn aad_binds_the_raw_header_space_file_and_final_flag() {
        let header = b"RKZA\x01\x05key-1\xa0\xa1\xa2\xa3\xa4\xa5\xa6\xa7";
        assert_eq!(
            artifact_aad(header, "space-1", "file-1", true),
            [header.as_slice(), b"\0space-1\0file-1\0", &[1u8][..],].concat()
        );
        assert_eq!(
            artifact_aad(header, "space-1", "file-1", false),
            [header.as_slice(), b"\0space-1\0file-1\0", &[0u8][..],].concat()
        );
    }

    #[test]
    fn counter_limits_are_checked_for_sealer_and_opener() {
        let mut sealer = Sealer::new(&data_key(), "file-1", Some(PREFIX)).expect("sealer");
        sealer.counter = u32::MAX;
        let error = sealer.seal_segment(false).expect_err("overflow");
        assert_eq!(error.name(), "Error");
        assert_eq!(error.to_string(), ARTIFACT_TOO_LONG_MESSAGE);

        let key = data_key();
        let sealer = Sealer::new(&key, "file-1", Some(PREFIX)).expect("sealer");
        let header = sealer.header().to_vec();
        let mut opener = Opener::new(key.clone(), "file-1");
        opener.header = Some(header.clone());
        opener.prefix = PREFIX;
        opener.counter = u64::from(u32::MAX);

        let plaintext = b"last segment";
        let nonce = segment_nonce(PREFIX, u32::MAX);
        assert_eq!(
            nonce,
            [
                0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xff, 0xff, 0xff, 0xff
            ]
        );
        let aad = artifact_aad(&header, "space-1", "file-1", true);
        let cipher = Aes256Gcm::new_from_slice(&key.key).expect("cipher");
        let sealed = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .expect("seal");

        assert_eq!(
            opener.open_segment(&sealed, true).expect("last counter"),
            plaintext
        );
        assert_eq!(opener.counter, 1u64 << 32);

        let error = opener
            .open_segment(&sealed, true)
            .expect_err("counter exhausted");
        assert_eq!(error.name(), "ContentDecryptionError");
        assert_eq!(error.to_string(), ARTIFACT_AUTHENTICATION_MESSAGE);
    }

    #[test]
    fn header_limits_match_the_length_byte() {
        assert_eq!(HEADER_FIXED + u8::MAX as usize, 269);
        let header = [&ARTIFACT_MAGIC[..], &[255], &[0x6b; 255], &PREFIX].concat();
        assert_eq!(header.len(), 269);
    }
}
