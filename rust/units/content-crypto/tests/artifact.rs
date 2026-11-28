//! Public-behavior tests for `RKZA\x01` artifact sealing and opening.
//!
//! All keys, ids, and plaintext are synthetic. Fixed vectors were produced with
//! Node's AES-256-GCM using the documented header, nonce, and AAD rules, so they
//! pin the exact byte format independently of the Rust code under test.

use content_crypto::artifact::{
    ARTIFACT_MAGIC, ARTIFACT_SEGMENT, HeaderParse, Opener, Sealer, artifact_key_id,
    is_sealed_artifact, parse_artifact_header,
};
use content_crypto::error::{
    ARTIFACT_AUTHENTICATION_MESSAGE, ARTIFACT_HEADER_MALFORMED_MESSAGE, ARTIFACT_TOO_LONG_MESSAGE,
    ARTIFACT_TRUNCATED_MESSAGE, ARTIFACT_WRONG_KEY_MESSAGE, SPACE_KEY_ID_TOO_LONG_MESSAGE,
};
use content_crypto::{ContentCryptoError, DataKey};
use sha2::{Digest, Sha256};

/// Bytes 0x00 through 0x1f.
const KEY_BYTES: [u8; 32] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
];
const PREFIX: [u8; 8] = [0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7];
const FILE_ID: &str = "file-1";
const HEADER_HEX: &str = "524b5a4101056b65792d31a0a1a2a3a4a5a6a7";
const EMPTY_SEALED_HEX: &str =
    "524b5a4101056b65792d31a0a1a2a3a4a5a6a7aa87932249dd351954c02cfcf7958355";
const ONE_BYTE_SEALED_HEX: &str =
    "524b5a4101056b65792d31a0a1a2a3a4a5a6a7f9310c08155e3d681709cd728e3d99c8df";

/// Plaintext size, full segments, final plaintext bytes, sealed bytes, SHA-256.
const VECTORS: &[(usize, usize, usize, usize, &str)] = &[
    (
        0,
        0,
        0,
        35,
        "a8e0d7280efdbf39396ade8c64928c98598a961721dbc9f90673bef9bd5c9cdf",
    ),
    (
        1,
        0,
        1,
        36,
        "2dcc8f0cf26915e3cd6c05c1a230ed753a4859c0cd84159aca695d9171139804",
    ),
    (
        31,
        0,
        31,
        66,
        "703329785c49bfa35bb33be3a3956c16ef94739634f0f5c3c4db793d0f6b70f4",
    ),
    (
        65_535,
        0,
        65_535,
        65_570,
        "b930b1b98219e19e1fc7dd892f4f2cde2ace3bc1db3b3b939cc6d928bab941fc",
    ),
    (
        65_536,
        1,
        0,
        65_587,
        "ba52a268c03365bddadb5d222f7d765ecdde6a6903503a8a5490a07361232848",
    ),
    (
        65_537,
        1,
        1,
        65_588,
        "d73cec2646a498f5a7f930c1f2d78a128da134512caf68d6f11bae1043128155",
    ),
    (
        131_072,
        2,
        0,
        131_139,
        "42bb8a857e5e72ff43fe13829a977317daca621a4fd5ede82a958d74d8dc0870",
    ),
    (
        200_001,
        3,
        3_393,
        200_084,
        "46300bae161c8bfb7a0a49de00b7422bbe9640e8ffd2610409cb76dee95a8ec1",
    ),
];

fn data_key() -> DataKey {
    DataKey {
        id: "key-1".to_string(),
        space_id: "space-1".to_string(),
        version: 1,
        key: KEY_BYTES,
    }
}

fn vector_plaintext(size: usize) -> Vec<u8> {
    (0..size)
        .map(|index| ((index * 131 + 7) & 0xff) as u8)
        .collect()
}

fn header_for(key_id: &[u8], prefix: [u8; 8]) -> Vec<u8> {
    let mut header = Vec::with_capacity(ARTIFACT_MAGIC.len() + 1 + key_id.len() + prefix.len());
    header.extend_from_slice(&ARTIFACT_MAGIC);
    header.push(key_id.len() as u8);
    header.extend_from_slice(key_id);
    header.extend_from_slice(&prefix);
    header
}

fn chunks_of(data: &[u8], size: usize) -> Vec<Vec<u8>> {
    data.chunks(size).map(<[u8]>::to_vec).collect()
}

fn seal_bytes(
    key: &DataKey,
    file_id: &str,
    prefix: Option<[u8; 8]>,
    chunks: &[Vec<u8>],
) -> Vec<u8> {
    let mut sealer = Sealer::new(key, file_id, prefix).expect("sealer");
    let mut sealed = sealer.header().to_vec();
    for chunk in chunks {
        sealed.extend_from_slice(&sealer.push(chunk).expect("push"));
    }
    sealed.extend_from_slice(&sealer.finish().expect("finish"));
    sealed
}

fn open_chunks(
    key: &DataKey,
    file_id: &str,
    chunks: &[Vec<u8>],
) -> Result<(Vec<u8>, Vec<Vec<u8>>), ContentCryptoError> {
    let mut opener = Opener::new(key.clone(), file_id);
    let mut plaintext = Vec::new();
    let mut produced = Vec::new();
    for chunk in chunks {
        let part = opener.push(chunk)?;
        if !part.is_empty() {
            produced.push(part.clone());
            plaintext.extend_from_slice(&part);
        }
    }
    let part = opener.finish()?;
    produced.push(part.clone());
    plaintext.extend_from_slice(&part);
    Ok((plaintext, produced))
}

fn open_error(chunks: &[Vec<u8>], key: &DataKey, file_id: &str) -> ContentCryptoError {
    match open_chunks(key, file_id, chunks) {
        Ok(_) => panic!("expected an error"),
        Err(error) => error,
    }
}

/// Splits a sealed artifact into its header and its 65,552-byte segments.
fn segments_of(sealed: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
    let header_length = ARTIFACT_MAGIC.len() + 1 + sealed[ARTIFACT_MAGIC.len()] as usize + 8;
    let header = sealed[..header_length].to_vec();
    let mut rest = &sealed[header_length..];
    let mut segments = Vec::new();
    while rest.len() > ARTIFACT_SEGMENT + 16 {
        segments.push(rest[..ARTIFACT_SEGMENT + 16].to_vec());
        rest = &rest[ARTIFACT_SEGMENT + 16..];
    }
    segments.push(rest.to_vec());
    (header, segments)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn header_helpers_check_magic_and_key_id_availability() {
    assert!(!is_sealed_artifact(b""));
    assert!(!is_sealed_artifact(b"R"));
    assert!(!is_sealed_artifact(b"RKZA"));
    assert!(is_sealed_artifact(b"RKZA\x01"));
    assert!(!is_sealed_artifact(b"RKZA\x02"));
    assert!(!is_sealed_artifact(b"rkza\x01"));
    assert!(is_sealed_artifact(b"RKZA\x01whatever"));

    assert_eq!(artifact_key_id(b""), None);
    assert_eq!(artifact_key_id(b"RKZA\x01"), None);
    assert_eq!(artifact_key_id(&header_for(b"", PREFIX)[..5]), None);
    assert_eq!(artifact_key_id(&header_for(b"", PREFIX)[..6]), Some(""));
    assert_eq!(
        artifact_key_id(&header_for(b"key-1", PREFIX)),
        Some("key-1")
    );
    assert_eq!(
        artifact_key_id(&header_for(b"key-1", PREFIX)[..10]),
        None,
        "the full 6+L id bytes are required"
    );
    assert_eq!(
        artifact_key_id(&[b"RKZA\x01".as_slice(), &[5], b"ab", &[0xff, 0xfe]].concat()),
        None,
        "invalid UTF-8 is not a usable id"
    );
}

#[test]
fn header_parse_waits_for_every_prefix_byte() {
    let header = header_for(b"key-1", PREFIX);
    for length in 0..header.len() {
        assert_eq!(
            parse_artifact_header(&header[..length]),
            HeaderParse::NeedMore,
            "prefix length {length}"
        );
    }
    match parse_artifact_header(&header) {
        HeaderParse::Complete(parsed) => {
            assert_eq!(parsed.key_id, "key-1");
            assert_eq!(parsed.nonce_prefix, PREFIX);
            assert_eq!(parsed.raw, header);
        }
        other => panic!("expected a complete header, got {other:?}"),
    }
}

#[test]
fn header_parse_accepts_empty_colon_nul_multibyte_and_max_ids() {
    let ids: [&[u8]; 5] = [b"", b":", b"\0", "café😀".as_bytes(), &[b'k'; 255]];
    for id in ids {
        let header = header_for(id, PREFIX);
        assert_eq!(header.len(), 14 + id.len());
        for length in 0..header.len() {
            assert_eq!(
                parse_artifact_header(&header[..length]),
                HeaderParse::NeedMore,
                "id length {}, prefix length {length}",
                id.len()
            );
        }
        match parse_artifact_header(&header) {
            HeaderParse::Complete(parsed) => {
                assert_eq!(parsed.key_id.as_bytes(), id);
                assert_eq!(parsed.nonce_prefix, PREFIX);
                assert_eq!(parsed.raw, header);
            }
            other => panic!("expected a complete header, got {other:?}"),
        }
    }

    // The length byte counts UTF-8 bytes, not characters.
    let multibyte = header_for("é".as_bytes(), PREFIX);
    assert_eq!(multibyte[5], 2);
    assert_eq!(multibyte.len(), 16);
    assert_eq!(
        parse_artifact_header(&multibyte[..15]),
        HeaderParse::NeedMore
    );
}

#[test]
fn header_parse_rejects_bad_magic_and_invalid_utf8() {
    assert_eq!(parse_artifact_header(b""), HeaderParse::NeedMore);
    assert_eq!(parse_artifact_header(b"R"), HeaderParse::NeedMore);
    assert_eq!(parse_artifact_header(b"RKZA"), HeaderParse::NeedMore);
    assert_eq!(parse_artifact_header(b"X"), HeaderParse::NotSealed);
    assert_eq!(parse_artifact_header(b"RKZB"), HeaderParse::NotSealed);
    assert_eq!(parse_artifact_header(b"rkza\x01"), HeaderParse::NotSealed);
    assert_eq!(
        parse_artifact_header(&vec![0u8; 269]),
        HeaderParse::NotSealed
    );

    let mut header = header_for(b"key-1", PREFIX);
    header[7] = 0xff;
    assert_eq!(parse_artifact_header(&header), HeaderParse::Malformed);
    assert_eq!(artifact_key_id(&header), None);

    // A 269-byte buffer with a valid 255-byte id is complete; trailing bytes are
    // not part of the header.
    let mut padded = header_for(&[b'k'; 255], PREFIX);
    padded.push(0x7f);
    assert_eq!(padded.len(), 270);
    match parse_artifact_header(&padded) {
        HeaderParse::Complete(parsed) => assert_eq!(parsed.raw.len(), 269),
        other => panic!("expected a complete header, got {other:?}"),
    }
}

#[test]
fn fixed_vectors_match_node_framing_and_hashes() {
    assert_eq!(hex::encode(header_for(b"key-1", PREFIX)), HEADER_HEX);
    for &(size, full, final_bytes, total, hash) in VECTORS {
        let plaintext = vector_plaintext(size);
        let sealed = seal_bytes(
            &data_key(),
            FILE_ID,
            Some(PREFIX),
            std::slice::from_ref(&plaintext),
        );
        assert_eq!(sealed.len(), total, "sealed size {size}");
        assert_eq!(sha256_hex(&sealed), hash, "sha256 for {size}");

        let (header, segments) = segments_of(&sealed);
        assert_eq!(header.len(), 19);
        assert_eq!(segments.len(), full + 1, "segment count for {size}");
        for segment in &segments[..full] {
            assert_eq!(segment.len(), ARTIFACT_SEGMENT + 16);
        }
        assert_eq!(segments[full].len(), final_bytes + 16);
        if size == 0 {
            assert_eq!(hex::encode(&sealed), EMPTY_SEALED_HEX);
        }
        if size == 1 {
            assert_eq!(hex::encode(&sealed), ONE_BYTE_SEALED_HEX);
        }

        let opened = open_chunks(&data_key(), FILE_ID, &[sealed]).expect("open");
        assert_eq!(opened.0, plaintext, "round trip for {size}");
    }
}

#[test]
fn exact_multiples_end_with_an_empty_final_segment() {
    for size in [65_536, 131_072] {
        let sealed = seal_bytes(
            &data_key(),
            FILE_ID,
            Some(PREFIX),
            &[vector_plaintext(size)],
        );
        let (_, segments) = segments_of(&sealed);
        assert_eq!(segments.len(), size / ARTIFACT_SEGMENT + 1);
        assert_eq!(segments.last().expect("final").len(), 16);
        assert_eq!(
            open_chunks(&data_key(), FILE_ID, &[sealed])
                .expect("open")
                .0,
            vector_plaintext(size)
        );
    }
}

#[test]
fn seal_is_chunk_agnostic_and_open_reassembles() {
    for &(size, _, _, _, hash) in VECTORS {
        let plaintext = vector_plaintext(size);
        let one = seal_bytes(
            &data_key(),
            FILE_ID,
            Some(PREFIX),
            std::slice::from_ref(&plaintext),
        );
        let many = seal_bytes(
            &data_key(),
            FILE_ID,
            Some(PREFIX),
            &chunks_of(&plaintext, 9_973),
        );
        let empty_chunks = seal_bytes(&data_key(), FILE_ID, Some(PREFIX), &[]);
        assert_eq!(sha256_hex(&one), hash, "one chunk for {size}");
        if size == 0 {
            assert_eq!(empty_chunks, one, "zero chunks equal one empty chunk");
        }
        assert_eq!(many, one, "9973-byte chunks for {size}");

        for chunking in [1, 7, 9_973, 65_536, 65_537] {
            if chunking == 1 && size > 1_000 {
                continue;
            }
            let opened = open_chunks(&data_key(), FILE_ID, &chunks_of(&one, chunking))
                .unwrap_or_else(|error| panic!("open {size} in {chunking}-byte chunks: {error}"));
            assert_eq!(opened.0, plaintext, "open {size} in {chunking}-byte chunks");
            let produced = &opened.1;
            for part in &produced[..produced.len() - 1] {
                assert_eq!(part.len(), ARTIFACT_SEGMENT);
            }
            assert!(produced.last().expect("final output").len() < ARTIFACT_SEGMENT);
        }
    }
}

#[test]
fn one_byte_chunks_and_header_splits_round_trip() {
    let plaintext = vector_plaintext(31);
    let sealed = seal_bytes(
        &data_key(),
        FILE_ID,
        Some(PREFIX),
        &chunks_of(&plaintext, 1),
    );
    assert_eq!(
        open_chunks(&data_key(), FILE_ID, &chunks_of(&sealed, 1))
            .expect("open")
            .0,
        plaintext
    );

    let header_length = 19;
    for split in 0..=header_length + 2 {
        let chunks = if split == 0 {
            vec![sealed.clone()]
        } else {
            vec![sealed[..split].to_vec(), sealed[split..].to_vec()]
        };
        assert_eq!(
            open_chunks(&data_key(), FILE_ID, &chunks)
                .unwrap_or_else(|error| panic!("split at {split}: {error}"))
                .0,
            plaintext,
            "split at {split}"
        );
    }
}

#[test]
fn random_prefixes_differ_and_round_trip() {
    let first = seal_bytes(&data_key(), FILE_ID, None, &[vector_plaintext(65_536)]);
    let second = seal_bytes(&data_key(), FILE_ID, None, &[vector_plaintext(65_536)]);
    assert_ne!(first, second);
    let (first_header, first_segments) = segments_of(&first);
    let (second_header, second_segments) = segments_of(&second);
    assert_eq!(first_header.len(), 19);
    assert_ne!(first_header[11..], second_header[11..]);
    assert_eq!(first_segments.len(), 2);
    assert_eq!(second_segments.len(), 2);
    for sealed in [first, second] {
        assert_eq!(
            open_chunks(&data_key(), FILE_ID, &[sealed])
                .expect("open")
                .0,
            vector_plaintext(65_536)
        );
    }
}

#[test]
fn rejects_wrong_key_space_and_file() {
    let sealed = seal_bytes(
        &data_key(),
        FILE_ID,
        Some(PREFIX),
        &[vector_plaintext(200_001)],
    );

    let mut wrong_key = data_key();
    wrong_key.key = [0x22; 32];
    assert_eq!(
        open_error(std::slice::from_ref(&sealed), &wrong_key, FILE_ID).to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE
    );

    let mut wrong_space = data_key();
    wrong_space.space_id = "space-2".to_string();
    assert_eq!(
        open_error(std::slice::from_ref(&sealed), &wrong_space, FILE_ID).to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE
    );

    assert_eq!(
        open_error(&[sealed], &data_key(), "file-2").to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE
    );
}

#[test]
fn rejects_tampered_prefix_ciphertext_and_tags() {
    let sealed = seal_bytes(
        &data_key(),
        FILE_ID,
        Some(PREFIX),
        &[vector_plaintext(65_537)],
    );
    let (header, segments) = segments_of(&sealed);

    let mut prefix = header.clone();
    prefix[18] ^= 1;
    let tampered_prefix = [prefix, segments.concat()].concat();
    assert_eq!(
        open_error(&[tampered_prefix], &data_key(), FILE_ID).to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE
    );

    let full = &segments[0];
    let final_segment = &segments[1];
    for index in [0, full.len() / 2, full.len() - 17, full.len() - 1] {
        let mut copy = segments.concat();
        copy[index] ^= 1;
        assert_eq!(
            open_error(&[[header.clone(), copy].concat()], &data_key(), FILE_ID).to_string(),
            ARTIFACT_AUTHENTICATION_MESSAGE,
            "tampered full byte {index}"
        );
    }
    for index in [0, final_segment.len() - 17, final_segment.len() - 1] {
        let mut copy = segments.concat();
        let offset = full.len() + index;
        copy[offset] ^= 1;
        assert_eq!(
            open_error(&[[header.clone(), copy].concat()], &data_key(), FILE_ID).to_string(),
            ARTIFACT_AUTHENTICATION_MESSAGE,
            "tampered final byte {index}"
        );
    }
}

#[test]
fn rejects_drop_append_reorder_duplicate_and_splice() {
    let plaintext = vector_plaintext(200_001);
    let sealed = seal_bytes(&data_key(), FILE_ID, Some(PREFIX), &[plaintext]);
    let (header, segments) = segments_of(&sealed);
    assert_eq!(segments.len(), 4);

    let drop_first: Vec<u8> = [header.clone(), segments[1..].concat()].concat();
    assert_eq!(
        open_error(&[drop_first], &data_key(), FILE_ID).to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE
    );

    let mut without_final = segments[..3].concat();
    without_final = [header.clone(), without_final].concat();
    assert_eq!(
        open_error(&[without_final], &data_key(), FILE_ID).to_string(),
        ARTIFACT_TRUNCATED_MESSAGE
    );

    let mut appended = sealed.clone();
    appended.push(0x7f);
    assert_eq!(
        open_error(&[appended], &data_key(), FILE_ID).to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE
    );

    let reordered: Vec<u8> = [
        header.clone(),
        segments[1].clone(),
        segments[0].clone(),
        segments[2..].concat(),
    ]
    .concat();
    assert_eq!(
        open_error(&[reordered], &data_key(), FILE_ID).to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE
    );

    let duplicated: Vec<u8> = [
        header.clone(),
        segments[0].clone(),
        segments[0].clone(),
        segments[1..].concat(),
    ]
    .concat();
    assert_eq!(
        open_error(&[duplicated], &data_key(), FILE_ID).to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE
    );

    let other = seal_bytes(
        &data_key(),
        "file-2",
        Some(PREFIX),
        &[vector_plaintext(200_001)
            .into_iter()
            .map(|byte| byte ^ 0xff)
            .collect::<Vec<_>>()],
    );
    let (_, other_segments) = segments_of(&other);
    let spliced: Vec<u8> = [
        header.clone(),
        segments[0].clone(),
        other_segments[1..].concat(),
    ]
    .concat();
    assert_eq!(
        open_error(&[spliced], &data_key(), FILE_ID).to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE
    );
}

#[test]
fn truncation_reports_header_malformed_or_truncated() {
    let plaintext = vector_plaintext(31);
    let sealed = seal_bytes(&data_key(), FILE_ID, Some(PREFIX), &[plaintext]);
    let (header, segments) = segments_of(&sealed);
    let header_length = header.len();

    for length in 0..header_length {
        assert_eq!(
            open_error(&[sealed[..length].to_vec()], &data_key(), FILE_ID).to_string(),
            ARTIFACT_HEADER_MALFORMED_MESSAGE,
            "truncated header at {length}"
        );
    }
    assert_eq!(
        open_error(&[sealed[..header_length].to_vec()], &data_key(), FILE_ID).to_string(),
        ARTIFACT_TRUNCATED_MESSAGE
    );
    assert_eq!(
        open_error(
            &[sealed[..header_length + 15].to_vec()],
            &data_key(),
            FILE_ID
        )
        .to_string(),
        ARTIFACT_TRUNCATED_MESSAGE
    );
    assert_eq!(
        open_error(
            &[sealed[..header_length + segments[0].len() - 1].to_vec()],
            &data_key(),
            FILE_ID
        )
        .to_string(),
        ARTIFACT_AUTHENTICATION_MESSAGE,
        "a shortened final segment keeps at least 16 bytes"
    );

    // A full non-final segment with no final segment is a truncation at EOF.
    let exact = seal_bytes(
        &data_key(),
        FILE_ID,
        Some(PREFIX),
        &[vector_plaintext(65_536)],
    );
    let (exact_header, exact_segments) = segments_of(&exact);
    let full_only = [exact_header, exact_segments[0].clone()].concat();
    assert_eq!(
        open_error(&[full_only], &data_key(), FILE_ID).to_string(),
        ARTIFACT_TRUNCATED_MESSAGE
    );
}

#[test]
fn wrong_key_id_fails_before_decrypting() {
    let sealed = seal_bytes(&data_key(), FILE_ID, Some(PREFIX), &[vector_plaintext(31)]);
    let (header, _) = segments_of(&sealed);

    let mut other_id = data_key();
    other_id.id = "key-2".to_string();
    assert_eq!(
        open_error(&[header], &other_id, FILE_ID).to_string(),
        ARTIFACT_WRONG_KEY_MESSAGE
    );
    assert_eq!(
        open_error(&[sealed], &other_id, FILE_ID).to_string(),
        ARTIFACT_WRONG_KEY_MESSAGE
    );
}

#[test]
fn key_id_limits_and_special_values() {
    let long_id = "k".repeat(255);
    let mut key = data_key();
    key.id = long_id.clone();
    let sealed = seal_bytes(&key, FILE_ID, Some(PREFIX), &[b"hello".to_vec()]);
    assert_eq!(sealed[5], 255);
    assert_eq!(sealed.len(), 269 + 21);
    assert_eq!(
        open_chunks(&key, FILE_ID, &[sealed]).expect("open").0,
        b"hello"
    );

    for id in ["", ":", "\0", "café😀"] {
        let mut key = data_key();
        key.id = id.to_string();
        let plaintext = b"special key id".to_vec();
        let sealed = seal_bytes(
            &key,
            FILE_ID,
            Some(PREFIX),
            std::slice::from_ref(&plaintext),
        );
        assert_eq!(sealed[5] as usize, id.len());
        assert_eq!(
            open_chunks(&key, FILE_ID, &[sealed]).expect("open").0,
            plaintext
        );
    }

    let error = Sealer::new(
        &DataKey {
            id: "k".repeat(256),
            ..data_key()
        },
        FILE_ID,
        Some(PREFIX),
    )
    .err()
    .expect("256-byte id must fail");
    assert_eq!(error.name(), "Error");
    assert_eq!(error.to_string(), SPACE_KEY_ID_TOO_LONG_MESSAGE);
}

#[test]
fn open_rejects_non_sealed_or_header_only_input() {
    assert_eq!(
        open_error(&[], &data_key(), FILE_ID).to_string(),
        ARTIFACT_HEADER_MALFORMED_MESSAGE
    );
    for input in [
        b"R".to_vec(),
        b"RKZA".to_vec(),
        b"not an artifact".to_vec(),
        vec![0u8; 269],
    ] {
        assert_eq!(
            open_error(&[input], &data_key(), FILE_ID).to_string(),
            ARTIFACT_HEADER_MALFORMED_MESSAGE
        );
    }

    let header = header_for(b"key-1", PREFIX);
    assert_eq!(
        open_error(&[header], &data_key(), FILE_ID).to_string(),
        ARTIFACT_TRUNCATED_MESSAGE
    );
}

#[test]
fn errors_do_not_include_key_material_or_plaintext() {
    let key = data_key();
    let marker = b"SECRET-MARKER-DO-NOT-LEAK";
    let sealed = seal_bytes(&key, FILE_ID, Some(PREFIX), &[marker.to_vec()]);
    let mut wrong = key.clone();
    wrong.key = [0x22; 32];
    let messages = [
        open_error(std::slice::from_ref(&sealed), &wrong, FILE_ID).to_string(),
        open_error(&[vec![0u8; 269]], &key, FILE_ID).to_string(),
        open_error(&[sealed[..5].to_vec()], &key, FILE_ID).to_string(),
        {
            let mut other_id = key.clone();
            other_id.id = "key-2".to_string();
            open_error(&[sealed], &other_id, FILE_ID).to_string()
        },
        Sealer::new(
            &DataKey {
                id: "k".repeat(256),
                ..key.clone()
            },
            FILE_ID,
            Some(PREFIX),
        )
        .err()
        .expect("long id")
        .to_string(),
    ];
    let encoded_key = hex::encode(key.key);
    for message in messages {
        assert!(!message.contains(&encoded_key));
        assert!(!message.contains(&hex::encode(marker)));
        assert!(!message.contains("SECRET-MARKER-DO-NOT-LEAK"));
    }
    assert_eq!(ARTIFACT_TOO_LONG_MESSAGE, "Encrypted artifact is too long");
}
