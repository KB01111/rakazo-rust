//! Public-behavior tests for the content-crypto primitives.
//!
//! All keys and plaintext here are synthetic. The fixed vectors were produced with
//! Node's AES-256-GCM implementation using the documented AAD and IV, so they pin
//! the exact byte format independently of the Rust code under test.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use content_crypto::error::{DEFAULT_DECRYPTION_MESSAGE, WRONG_KEY_MESSAGE};
use content_crypto::{
    ContentCryptoError, ContentLocation, DataKey, WrappedKey, ciphertext_key_id, decrypt_text,
    encrypt_text, is_ciphertext, unwrap_key, wrap_key,
};

/// Bytes 0x00 through 0x1f.
const TEXT_VECTOR_KEY: [u8; 32] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
];
/// Bytes 0xa0 through 0xbf.
const MASTER_KEY: [u8; 32] = [
    0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xab, 0xac, 0xad, 0xae, 0xaf,
    0xb0, 0xb1, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xbb, 0xbc, 0xbd, 0xbe, 0xbf,
];
const DATA_KEY: [u8; 32] = TEXT_VECTOR_KEY;
const TEXT_VECTOR_PLAINTEXT: &str = "hello\nworld \0 café 😀 漢字 e\u{301}";
const TEXT_VECTOR_BODY: &str =
    "AAECAwQFBgcICQoLL2e6d6rvtXT_LfOrsckbDOUVLhQA5Mf8GIFZJ_jEl5Jk3C-ZbHdC3HjWSKGsciCauFuS";
const WRAP_VECTOR_BODY: &str =
    "DA0ODxAREhMUFRYXftV-uk9LS9gVLWMXhZTlG7e9H943K33moQKdvTytbKMB5mNLWt7rFGFxcHjAPbA-";

fn data_key() -> DataKey {
    DataKey {
        id: "key-1".to_string(),
        space_id: "space-1".to_string(),
        version: 1,
        key: [0x11; 32],
    }
}

fn location() -> ContentLocation {
    ContentLocation {
        table: "messages".to_string(),
        column: "blocks".to_string(),
        row_id: "row-1".to_string(),
        owner: "thread-1".to_string(),
    }
}

fn body(value: &str) -> Vec<u8> {
    let encoded = value.splitn(3, ':').nth(2).expect("ciphertext body");
    URL_SAFE_NO_PAD.decode(encoded).expect("base64url body")
}

fn with_body(value: &str, body: &[u8]) -> String {
    let mut parts = value.splitn(3, ':');
    let prefix = parts.next().expect("prefix");
    let id = parts.next().expect("key id");
    format!("{prefix}:{id}:{}", URL_SAFE_NO_PAD.encode(body))
}

fn flipped(value: &str, index: usize) -> String {
    let mut decoded = body(value);
    decoded[index] ^= 1;
    with_body(value, &decoded)
}

fn flipped_from_end(value: &str, offset: usize) -> String {
    let decoded = body(value);
    flipped(value, decoded.len() - offset)
}

fn flipped_encoded(value: &str, index: usize) -> String {
    let mut decoded = URL_SAFE_NO_PAD.decode(value).expect("base64url value");
    decoded[index] ^= 1;
    URL_SAFE_NO_PAD.encode(decoded)
}

fn unwrap_failure(id: &str) -> ContentCryptoError {
    ContentCryptoError::InvalidWrappedKey(format!(
        "Space key could not be unwrapped with master key {id}"
    ))
}

#[test]
fn ciphertext_key_id_reads_only_the_header() {
    assert_eq!(ciphertext_key_id("rkz1:key-1:AAAA"), Some("key-1"));
    assert_eq!(ciphertext_key_id("rkz1:k:AAAA:BBBB"), Some("k"));
    assert_eq!(ciphertext_key_id("rkz1:key-1:"), Some("key-1"));

    assert_eq!(ciphertext_key_id(""), None);
    assert_eq!(ciphertext_key_id("plain"), None);
    assert_eq!(ciphertext_key_id("rkz1:"), None);
    assert_eq!(ciphertext_key_id("rkz1::AAAA"), None);
    assert_eq!(ciphertext_key_id("rkz1:key-1"), None);
    assert_eq!(ciphertext_key_id("rkz2:key-1:AAAA"), None);
    assert_eq!(ciphertext_key_id("xrkz1:key-1:AAAA"), None);

    assert!(is_ciphertext("rkz1:key-1:AAAA"));
    assert!(!is_ciphertext("rkz1::AAAA"));
    assert!(!is_ciphertext("rkz1:key-1"));
}

#[test]
fn round_trips_ascii_unicode_and_nul_text() {
    let cases = [
        "",
        "hello",
        "line\nbreak",
        "nul\0byte",
        "café",
        "😀",
        "漢字",
        "e\u{301}",
        "a\0b\0c",
        "mixed 😀 漢字 café e\u{301} \0 end",
    ];
    for plaintext in cases {
        let sealed = encrypt_text(&data_key(), &location(), plaintext).expect("encrypt");
        assert!(
            sealed.starts_with("rkz1:key-1:"),
            "unexpected header: {sealed}"
        );
        assert_eq!(body(&sealed).len(), 12 + plaintext.len() + 16);
        assert_eq!(
            decrypt_text(&data_key(), &location(), &sealed),
            Ok(plaintext.to_string())
        );
    }
}

#[test]
fn uses_a_fresh_iv_for_every_encryption() {
    let first = encrypt_text(&data_key(), &location(), "same plaintext").expect("first");
    let second = encrypt_text(&data_key(), &location(), "same plaintext").expect("second");
    assert_ne!(first, second);
    assert_ne!(body(&first)[..12], body(&second)[..12]);
    assert_eq!(
        decrypt_text(&data_key(), &location(), &first),
        Ok("same plaintext".to_string())
    );
    assert_eq!(
        decrypt_text(&data_key(), &location(), &second),
        Ok("same plaintext".to_string())
    );
}

#[test]
fn rejects_another_key_id_before_touching_the_body() {
    let sealed = encrypt_text(&data_key(), &location(), "hello").expect("encrypt");
    let mut wrong_id = data_key();
    wrong_id.id = "key-2".to_string();
    assert_eq!(
        decrypt_text(&wrong_id, &location(), &sealed),
        Err(ContentCryptoError::Decryption(
            WRONG_KEY_MESSAGE.to_string()
        ))
    );
    assert_eq!(
        decrypt_text(&data_key(), &location(), "not a ciphertext"),
        Err(ContentCryptoError::Decryption(
            WRONG_KEY_MESSAGE.to_string()
        ))
    );
    assert_eq!(
        decrypt_text(&data_key(), &location(), "rkz1:key-1"),
        Err(ContentCryptoError::Decryption(
            WRONG_KEY_MESSAGE.to_string()
        ))
    );
}

#[test]
fn rejects_another_space_or_location() {
    let sealed = encrypt_text(&data_key(), &location(), "hello").expect("encrypt");
    let mut other_space = data_key();
    other_space.space_id = "space-2".to_string();
    assert_eq!(
        decrypt_text(&other_space, &location(), &sealed),
        Err(ContentCryptoError::Decryption(
            DEFAULT_DECRYPTION_MESSAGE.to_string()
        ))
    );

    let moved = [
        ContentLocation {
            table: "events".to_string(),
            ..location()
        },
        ContentLocation {
            column: "payload".to_string(),
            ..location()
        },
        ContentLocation {
            row_id: "row-2".to_string(),
            ..location()
        },
        ContentLocation {
            owner: "thread-2".to_string(),
            ..location()
        },
    ];
    for place in moved {
        assert_eq!(
            decrypt_text(&data_key(), &place, &sealed),
            Err(ContentCryptoError::Decryption(
                DEFAULT_DECRYPTION_MESSAGE.to_string()
            ))
        );
    }

    let mut other_key = data_key();
    other_key.key = [0x22; 32];
    assert_eq!(
        decrypt_text(&other_key, &location(), &sealed),
        Err(ContentCryptoError::Decryption(
            DEFAULT_DECRYPTION_MESSAGE.to_string()
        ))
    );
}

#[test]
fn rejects_tampered_iv_ciphertext_and_tag() {
    let sealed = encrypt_text(&data_key(), &location(), "hello").expect("encrypt");
    let decoded = body(&sealed);
    let indexes = [0, 11, 12, decoded.len() - 17, decoded.len() - 1];
    for index in indexes {
        assert_eq!(
            decrypt_text(&data_key(), &location(), &flipped(&sealed, index)),
            Err(ContentCryptoError::Decryption(
                DEFAULT_DECRYPTION_MESSAGE.to_string()
            )),
            "tampered byte {index}"
        );
    }
    assert_eq!(
        decrypt_text(&data_key(), &location(), &flipped_from_end(&sealed, 16)),
        Err(ContentCryptoError::Decryption(
            DEFAULT_DECRYPTION_MESSAGE.to_string()
        ))
    );
}

#[test]
fn rejects_short_or_malformed_bodies() {
    for length in 0..=28 {
        let value = format!("rkz1:key-1:{}", URL_SAFE_NO_PAD.encode(vec![0u8; length]));
        assert_eq!(
            decrypt_text(&data_key(), &location(), &value),
            Err(ContentCryptoError::Decryption(
                DEFAULT_DECRYPTION_MESSAGE.to_string()
            )),
            "body length {length}"
        );
    }
    assert_eq!(
        decrypt_text(&data_key(), &location(), "rkz1:key-1:!!!!"),
        Err(ContentCryptoError::InvalidCiphertext)
    );
}

#[test]
fn encrypt_rejects_key_ids_the_header_cannot_carry() {
    let mut empty = data_key();
    empty.id = String::new();
    let error = encrypt_text(&empty, &location(), "hello").expect_err("empty id");
    assert!(matches!(error, ContentCryptoError::InvalidKey(_)));

    let mut colon = data_key();
    colon.id = "a:b".to_string();
    let error = encrypt_text(&colon, &location(), "hello").expect_err("colon id");
    assert!(matches!(error, ContentCryptoError::InvalidKey(_)));
    assert!(!error.to_string().contains(&hex::encode(colon.key)));
}

#[test]
fn errors_never_include_key_material() {
    let key = data_key();
    let sealed = encrypt_text(&key, &location(), "hello").expect("encrypt");
    let mut other_space = key.clone();
    other_space.space_id = "space-2".to_string();
    let error = decrypt_text(&other_space, &location(), &sealed).expect_err("wrong space");
    let message = error.to_string();
    assert_eq!(message, DEFAULT_DECRYPTION_MESSAGE);
    assert!(!message.contains(&hex::encode(key.key)));
    assert!(!message.contains(&URL_SAFE_NO_PAD.encode(key.key)));

    let wrapped = wrap_key("master-test", &MASTER_KEY, &DATA_KEY, "space-1", 1).expect("wrap");
    let error = unwrap_key(&[0x33; 32], &wrapped, "space-1", 1).expect_err("wrong master");
    let message = error.to_string();
    assert!(message.contains("master-test"));
    assert!(!message.contains(&hex::encode(MASTER_KEY)));
    assert!(!message.contains(&hex::encode(DATA_KEY)));
    assert!(!message.contains(&URL_SAFE_NO_PAD.encode(DATA_KEY)));
}

#[test]
fn decrypts_the_fixed_text_vector() {
    let key = DataKey {
        id: "key-1".to_string(),
        space_id: "space-1".to_string(),
        version: 1,
        key: TEXT_VECTOR_KEY,
    };
    let value = format!("rkz1:key-1:{TEXT_VECTOR_BODY}");
    assert_eq!(
        decrypt_text(&key, &location(), &value),
        Ok(TEXT_VECTOR_PLAINTEXT.to_string())
    );
}

#[test]
fn wraps_and_unwraps_a_space_key() {
    let wrapped = wrap_key("master-test", &MASTER_KEY, &DATA_KEY, "space-1", 1).expect("wrap");
    assert_eq!(wrapped.master_key_id, "master-test");
    assert!(!wrapped.wrapped_key.is_empty());
    let decoded = URL_SAFE_NO_PAD
        .decode(&wrapped.wrapped_key)
        .expect("base64url wrap");
    assert_eq!(decoded.len(), 12 + 32 + 16);
    assert_eq!(
        unwrap_key(&MASTER_KEY, &wrapped, "space-1", 1),
        Ok(DATA_KEY)
    );
}

#[test]
fn wrap_uses_a_fresh_iv_and_never_stores_the_data_key() {
    let first = wrap_key("master-test", &MASTER_KEY, &DATA_KEY, "space-1", 1).expect("first");
    let second = wrap_key("master-test", &MASTER_KEY, &DATA_KEY, "space-1", 1).expect("second");
    assert_ne!(first.wrapped_key, second.wrapped_key);
    let first_body = URL_SAFE_NO_PAD
        .decode(&first.wrapped_key)
        .expect("first body");
    let second_body = URL_SAFE_NO_PAD
        .decode(&second.wrapped_key)
        .expect("second body");
    assert_ne!(first_body[..12], second_body[..12]);
    assert!(
        !first
            .wrapped_key
            .contains(&URL_SAFE_NO_PAD.encode(DATA_KEY))
    );
    assert_eq!(unwrap_key(&MASTER_KEY, &first, "space-1", 1), Ok(DATA_KEY));
    assert_eq!(unwrap_key(&MASTER_KEY, &second, "space-1", 1), Ok(DATA_KEY));
}

#[test]
fn rejects_wrong_master_key_space_version_and_tampering() {
    let wrapped = wrap_key("master-test", &MASTER_KEY, &DATA_KEY, "space-1", 1).expect("wrap");
    assert_eq!(
        unwrap_key(&[0x33; 32], &wrapped, "space-1", 1),
        Err(unwrap_failure("master-test"))
    );
    assert_eq!(
        unwrap_key(&MASTER_KEY, &wrapped, "space-2", 1),
        Err(unwrap_failure("master-test"))
    );
    assert_eq!(
        unwrap_key(&MASTER_KEY, &wrapped, "space-1", 2),
        Err(unwrap_failure("master-test"))
    );

    let decoded = URL_SAFE_NO_PAD
        .decode(&wrapped.wrapped_key)
        .expect("wrap body");
    let indexes = [0, 11, 12, decoded.len() - 17, decoded.len() - 1];
    for index in indexes {
        let tampered = WrappedKey {
            master_key_id: wrapped.master_key_id.clone(),
            wrapped_key: flipped_encoded(&wrapped.wrapped_key, index),
        };
        assert_eq!(
            unwrap_key(&MASTER_KEY, &tampered, "space-1", 1),
            Err(unwrap_failure("master-test")),
            "tampered wrap byte {index}"
        );
    }

    for length in 0..=28 {
        let tampered = WrappedKey {
            master_key_id: wrapped.master_key_id.clone(),
            wrapped_key: URL_SAFE_NO_PAD.encode(vec![0u8; length]),
        };
        assert_eq!(
            unwrap_key(&MASTER_KEY, &tampered, "space-1", 1),
            Err(unwrap_failure("master-test")),
            "wrapped body length {length}"
        );
    }
}

#[test]
fn names_the_master_key_from_the_wrapped_record() {
    let wrapped = WrappedKey {
        master_key_id: "older-master".to_string(),
        wrapped_key: WRAP_VECTOR_BODY.to_string(),
    };
    assert_eq!(
        unwrap_key(&[0x33; 32], &wrapped, "space-1", 1),
        Err(unwrap_failure("older-master"))
    );
}

#[test]
fn unwraps_the_fixed_wrap_vector() {
    let wrapped = WrappedKey {
        master_key_id: "master-test".to_string(),
        wrapped_key: WRAP_VECTOR_BODY.to_string(),
    };
    assert_eq!(
        unwrap_key(&MASTER_KEY, &wrapped, "space-1", 1),
        Ok(DATA_KEY)
    );
}

#[test]
fn rejects_authenticated_wraps_that_are_not_32_bytes() {
    let cipher = Aes256Gcm::new_from_slice(&MASTER_KEY).expect("cipher");
    let iv = [0u8; 12];
    let mut aad = b"rakazo/space-key/v1\0space-1\0".to_vec();
    aad.push(b'1');
    let sealed = cipher
        .encrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: &[0x44; 31],
                aad: &aad,
            },
        )
        .expect("seal");
    let mut body = iv.to_vec();
    body.extend_from_slice(&sealed);
    let wrapped = WrappedKey {
        master_key_id: "master-test".to_string(),
        wrapped_key: URL_SAFE_NO_PAD.encode(body),
    };
    assert_eq!(
        unwrap_key(&MASTER_KEY, &wrapped, "space-1", 1),
        Err(unwrap_failure("master-test"))
    );
}
