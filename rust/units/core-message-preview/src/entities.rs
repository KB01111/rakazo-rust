//! HTML entity decoding used by the preview pipeline.

#![forbid(unsafe_code)]

use crate::port::text::{ESCAPE_LITERAL, ESCAPE_MARK};

pub(crate) fn decode_html_entities(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        if let Some(end) = tail.find(';') {
            let entity = &tail[..=end];
            if let Some(decoded) = decode_entity(entity) {
                if decoded == ESCAPE_MARK {
                    out.push_str(ESCAPE_LITERAL);
                } else {
                    out.push(decoded);
                }
                rest = &tail[end + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn decode_entity(entity: &str) -> Option<char> {
    let body = entity.strip_prefix('&')?.strip_suffix(';')?;
    if let Some(code) = body.strip_prefix('#') {
        let (radix, digits) = if let Some(hex) = code.strip_prefix(['x', 'X']) {
            (16, hex)
        } else {
            (10, code)
        };
        if digits.is_empty() || !digits.bytes().all(|byte| (byte as char).is_digit(radix)) {
            return None;
        }
        let mut point = 0u32;
        for ch in digits.chars() {
            let digit = ch.to_digit(radix)?;
            let Some(next) = point
                .checked_mul(radix)
                .and_then(|value| value.checked_add(digit))
            else {
                return Some('\u{fffd}');
            };
            point = next;
        }
        if point == 0 || point > 0x10_ffff || (0xd800..=0xdfff).contains(&point) {
            return Some('\u{fffd}');
        }
        return char::from_u32(point);
    }
    match body.to_ascii_lowercase().as_str() {
        "amp" => Some('&'),
        "apos" => Some('\''),
        "gt" => Some('>'),
        "lt" => Some('<'),
        "nbsp" => Some('\u{a0}'),
        "quot" => Some('"'),
        _ => None,
    }
}
