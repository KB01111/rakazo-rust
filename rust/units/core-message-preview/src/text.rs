//! Shared JavaScript string, number, whitespace, and reversible UTF-16 behavior.

#![forbid(unsafe_code)]

use serde_json::Value;

use crate::js::is_undefined;

pub(crate) const ESCAPE_MARK: char = '\u{10ffff}';
pub(crate) const ESCAPE_LITERAL: &str = "\u{10ffff}x";
const MAX_PREVIEW_SOURCE: f64 = 4_096.0;

pub(crate) fn max_source(options: Value) -> Result<f64, String> {
    if is_undefined(&options) {
        return Ok(MAX_PREVIEW_SOURCE);
    }
    if matches!(options, Value::Null) {
        return Err("TypeError: Cannot read properties of null (reading 'maxSource')".to_string());
    }
    let Value::Object(object) = options else {
        return Ok(MAX_PREVIEW_SOURCE);
    };
    match object.get("maxSource") {
        None => Ok(MAX_PREVIEW_SOURCE),
        Some(value) if is_undefined(value) => Ok(MAX_PREVIEW_SOURCE),
        Some(value) => Ok(js_to_number(value)),
    }
}

pub(crate) fn js_to_number(value: &Value) -> f64 {
    if let Some(number) = crate::js::as_number(value) {
        return number;
    }
    match value {
        Value::Null => 0.0,
        Value::Bool(value) => f64::from(u8::from(*value)),
        Value::String(value) => parse_js_number(value),
        Value::Object(object) => object
            .get("$bigint")
            .and_then(Value::as_str)
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(f64::NAN),
        Value::Array(_) | Value::Number(_) => f64::NAN,
    }
}

pub(crate) fn parse_js_number(value: &str) -> f64 {
    let value = value.trim_matches(is_js_whitespace);
    if value.is_empty() {
        return 0.0;
    }
    if value == "Infinity" || value == "+Infinity" {
        return f64::INFINITY;
    }
    if value == "-Infinity" {
        return f64::NEG_INFINITY;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0b", 2),
        ("0B", 2),
        ("0o", 8),
        ("0O", 8),
    ] {
        if let Some(digits) = value.strip_prefix(prefix) {
            if digits.is_empty() || !digits.chars().all(|ch| ch.is_digit(radix)) {
                return f64::NAN;
            }
            return digits.chars().fold(0.0, |number, ch| {
                number * f64::from(radix) + f64::from(ch.to_digit(radix).unwrap_or(0))
            });
        }
    }
    if !valid_js_decimal(value) {
        return f64::NAN;
    }
    value.parse::<f64>().unwrap_or(f64::NAN)
}

pub(crate) fn valid_js_decimal(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let integer_start = index;
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    let mut digits = index > integer_start;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let fraction_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        digits |= index > fraction_start;
    }
    if !digits {
        return false;
    }
    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        index += 1;
        if matches!(bytes.get(index), Some(b'+' | b'-')) {
            index += 1;
        }
        let exponent_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == exponent_start {
            return false;
        }
    }
    index == bytes.len()
}

pub(crate) fn number_at_most_length(number: f64, length: usize) -> bool {
    !number.is_nan() && number >= length as f64
}

pub(crate) fn normalize_newlines(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    let mut index = 0;
    while index < units.len() {
        if units[index] == b'\r' as u16 {
            out.push(b'\n' as u16);
            index += 1;
            if units.get(index) == Some(&(b'\n' as u16)) {
                index += 1;
            }
        } else {
            out.push(units[index]);
            index += 1;
        }
    }
    out
}

pub(crate) fn truncate_units(units: &[u16], offset: f64) -> Vec<u16> {
    let end = js_slice_end(offset, units.len());
    let before = js_char_code_at(units, offset - 1.0);
    let after = js_char_code_at(units, offset);
    let adjusted =
        if matches!(before, Some(0xd800..=0xdbff)) && matches!(after, Some(0xdc00..=0xdfff)) {
            js_slice_end(offset - 1.0, units.len())
        } else {
            end
        };
    units[..adjusted].to_vec()
}

pub(crate) fn js_slice_end(offset: f64, length: usize) -> usize {
    if offset.is_nan() || offset == f64::NEG_INFINITY {
        return 0;
    }
    if offset == f64::INFINITY {
        return length;
    }
    let integer = offset.trunc() as i128;
    if integer < 0 {
        (length as i128 + integer).clamp(0, length as i128) as usize
    } else {
        (integer.min(length as i128)) as usize
    }
}

pub(crate) fn js_char_code_at(units: &[u16], index: f64) -> Option<u16> {
    if index.is_infinite() {
        return None;
    }
    let integer = if index.is_nan() {
        0
    } else {
        index.trunc() as i128
    };
    if integer < 0 {
        return None;
    }
    units.get(integer as usize).copied()
}

pub(crate) fn encode_units(units: &[u16]) -> String {
    let mut out = String::with_capacity(units.len());
    let mut index = 0;
    while index < units.len() {
        let high = units[index];
        if (0xd800..=0xdbff).contains(&high) {
            if let Some(low) = units
                .get(index + 1)
                .copied()
                .filter(|unit| (0xdc00..=0xdfff).contains(unit))
            {
                let point = 0x1_0000 + (((high - 0xd800) as u32) << 10) + (low - 0xdc00) as u32;
                if let Some(ch) = char::from_u32(point) {
                    if ch == ESCAPE_MARK {
                        out.push_str(ESCAPE_LITERAL);
                    } else {
                        out.push(ch);
                    }
                }
                index += 2;
                continue;
            }
            push_escaped_unit(&mut out, high);
        } else if (0xdc00..=0xdfff).contains(&high) {
            push_escaped_unit(&mut out, high);
        } else if let Some(ch) = char::from_u32(high as u32) {
            if ch == ESCAPE_MARK {
                out.push_str(ESCAPE_LITERAL);
            } else {
                out.push(ch);
            }
        }
        index += 1;
    }
    out
}

pub(crate) fn push_escaped_unit(out: &mut String, unit: u16) {
    out.push(ESCAPE_MARK);
    out.push_str(&format!("{unit:04x}"));
}

pub(crate) fn decode_units(text: &str) -> Vec<u16> {
    decode_units_with_offsets(text).0
}

/// Decodes to UTF-16 units and records the decoded unit offset at every consumed byte
/// boundary. Markdown parsing still needs the encoded byte positions for slicing.
pub(crate) fn decode_units_with_offsets(text: &str) -> (Vec<u16>, Vec<usize>) {
    let chars: Vec<char> = text.chars().collect();
    let mut offsets = vec![0usize; text.len() + 1];
    let mut out = Vec::with_capacity(chars.len());
    let mut index = 0;
    let mut byte = 0;
    while index < chars.len() {
        let ch = chars[index];
        let mut consumed = 1;
        let mut byte_width = ch.len_utf8();
        if ch == ESCAPE_MARK {
            if chars.get(index + 1) == Some(&'x') {
                let mut buffer = [0u16; 2];
                out.extend_from_slice(ESCAPE_MARK.encode_utf16(&mut buffer));
                consumed = 2;
                byte_width += 'x'.len_utf8();
            } else {
                let digits = chars.get(index + 1..index + 5);
                let parsed = digits
                    .filter(|digits| {
                        digits.len() == 4 && digits.iter().all(|ch| ch.is_ascii_hexdigit())
                    })
                    .and_then(|digits| {
                        let value: String = digits.iter().collect();
                        u16::from_str_radix(&value, 16).ok()
                    });
                if let Some(unit) = parsed {
                    out.push(unit);
                    consumed = 5;
                    byte_width += chars[index + 1..index + 5]
                        .iter()
                        .map(|ch| ch.len_utf8())
                        .sum::<usize>();
                } else {
                    let mut buffer = [0u16; 2];
                    out.extend_from_slice(ESCAPE_MARK.encode_utf16(&mut buffer));
                }
            }
        } else {
            let mut buffer = [0u16; 2];
            out.extend_from_slice(ch.encode_utf16(&mut buffer));
        }
        index += consumed;
        byte += byte_width;
        offsets[byte] = out.len();
    }
    (out, offsets)
}

pub(crate) fn is_js_whitespace(ch: char) -> bool {
    matches!(ch, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn is_js_whitespace_unit(unit: u16) -> bool {
    char::from_u32(unit as u32).is_some_and(is_js_whitespace)
}

pub(crate) fn trim_js_str(value: &str) -> &str {
    value.trim_matches(|ch: char| is_js_whitespace(ch))
}

pub(crate) fn trim_start_units(units: &[u16]) -> Vec<u16> {
    let start = units
        .iter()
        .position(|unit| !is_js_whitespace_unit(*unit))
        .unwrap_or(units.len());
    units[start..].to_vec()
}

pub(crate) fn trim_units(units: &[u16]) -> Vec<u16> {
    let start = units
        .iter()
        .position(|unit| !is_js_whitespace_unit(*unit))
        .unwrap_or(units.len());
    let end = units
        .iter()
        .rposition(|unit| !is_js_whitespace_unit(*unit))
        .map_or(start, |index| index + 1);
    units[start..end].to_vec()
}

pub(crate) fn collapse_js_whitespace(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    let mut pending_space = false;
    for unit in units {
        if is_js_whitespace_unit(*unit) {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(b' ' as u16);
                pending_space = false;
            }
            out.push(*unit);
        }
    }
    out
}
