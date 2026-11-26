//! The Rust port of `packages/contracts/src/text/`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

use unicode_categories::UnicodeCategories;

/// Port of `linkLabel` (`packages/contracts/src/text/link-label.ts:41`).
pub fn link_label(text: String, href: String) -> Result<String, String> {
    let Some(url) = parse_http_url(&href) else {
        return Ok(text);
    };
    let label = comparable_url(&text);
    if label != comparable_url(&href) && label != comparable_url(&decode_uri(&href)) {
        return Ok(text);
    }

    let mut host = url.host_str().unwrap_or_default().to_owned();
    if let Some(port) = url.port() {
        host.push(':');
        host.push_str(&port.to_string());
    }
    if host.len() >= 4 && host[..4].eq_ignore_ascii_case("www.") {
        host.drain(..4);
    }

    let path = decode_uri(url.path().trim_end_matches('/'))
        .chars()
        .filter(|ch| !ch.is_other_control() && !ch.is_other_format())
        .collect::<String>();
    let host_len = crate::utf16::units(&host).len();
    let room = 40usize.saturating_sub(host_len).max(12);
    let path_units = crate::utf16::units(&path);
    if path_units.len() <= room {
        return Ok(format!("{host}{path}"));
    }

    let mut end = room - 1;
    let before = path_units[end - 1];
    let after = path_units[end];
    if (0xd800..=0xdbff).contains(&before) && (0xdc00..=0xdfff).contains(&after) {
        end -= 1;
    }
    Ok(format!(
        "{host}{}…",
        crate::utf16::slice(&path_units, 0, end)
    ))
}

fn parse_http_url(href: &str) -> Option<url::Url> {
    let url = url::Url::parse(href).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn comparable_url(value: &str) -> String {
    let mut value = trim_js(value);
    if value.len() >= 7 && value[..7].eq_ignore_ascii_case("http://") {
        value = &value[7..];
    } else if value.len() >= 8 && value[..8].eq_ignore_ascii_case("https://") {
        value = &value[8..];
    }
    let value = value.strip_suffix('/').unwrap_or(value);
    value.to_lowercase()
}

fn trim_js(value: &str) -> &str {
    let start = value
        .char_indices()
        .find(|(_, ch)| !is_js_whitespace(*ch))
        .map_or(value.len(), |(index, _)| index);
    let end = value
        .char_indices()
        .rfind(|(_, ch)| !is_js_whitespace(*ch))
        .map_or(start, |(index, ch)| index + ch.len_utf8());
    &value[start..end]
}

fn decode_uri(value: &str) -> String {
    const RESERVED: &[u8] = b";/?:@&=+$,#";
    let mut out = String::with_capacity(value.len());
    let mut bytes = Vec::new();
    let mut cursor = 0;
    while cursor < value.len() {
        let rest = &value[cursor..];
        if rest.starts_with('%') {
            let Some(byte) = parse_percent_byte(rest) else {
                return value.to_owned();
            };
            if RESERVED.contains(&byte) {
                if !flush_percent_bytes(&mut bytes, &mut out) {
                    return value.to_owned();
                }
                out.push_str(&rest[..3]);
            } else {
                bytes.push(byte);
            }
            cursor += 3;
            continue;
        }
        if !flush_percent_bytes(&mut bytes, &mut out) {
            return value.to_owned();
        }
        let ch = rest.chars().next().unwrap_or('\0');
        out.push(ch);
        cursor += ch.len_utf8();
    }
    if !flush_percent_bytes(&mut bytes, &mut out) {
        return value.to_owned();
    }
    out
}

fn parse_percent_byte(value: &str) -> Option<u8> {
    let bytes = value.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'%' {
        return None;
    }
    let high = (bytes[1] as char).to_digit(16)?;
    let low = (bytes[2] as char).to_digit(16)?;
    Some((high * 16 + low) as u8)
}

fn flush_percent_bytes(bytes: &mut Vec<u8>, out: &mut String) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let decoded = match String::from_utf8(std::mem::take(bytes)) {
        Ok(decoded) => decoded,
        Err(_) => return false,
    };
    out.push_str(&decoded);
    true
}

/// Port of `droppedTableHtmlText` (`packages/contracts/src/text/markdown-text.ts:8`).
pub fn dropped_table_html_text(html: String) -> Result<serde_json::Value, String> {
    let bytes = html.as_bytes();
    if bytes.len() >= 4
        && bytes[0].eq_ignore_ascii_case(&b'<')
        && bytes[1].eq_ignore_ascii_case(&b'b')
        && bytes[2].eq_ignore_ascii_case(&b'r')
        && bytes[3].is_ascii()
    {
        let next = html[3..].chars().next().unwrap_or('\0');
        if next == '/' || next == '>' || is_js_whitespace(next) {
            return Ok(serde_json::json!(" "));
        }
    }

    let attributes = image_attributes(&html)?;
    for (name, value) in attributes {
        if name.eq_ignore_ascii_case("alt") {
            return Ok(serde_json::json!(decode_html_entities(value)?));
        }
    }
    Ok(serde_json::Value::Null)
}

/// Port of `decodeHtmlEntities` (`packages/contracts/src/text/markdown-text.ts:24`).
pub fn decode_html_entities(value: String) -> Result<String, String> {
    let mut out = String::with_capacity(value.len());
    let mut rest = value.as_str();
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        if let Some(end) = tail.find(';') {
            let entity = &tail[..=end];
            if let Some(decoded) = decode_entity(entity) {
                out.push(decoded);
                rest = &tail[end + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &tail[1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Port of `trimEndChars` (`packages/contracts/src/text/trim-chars.ts:5`).
pub fn trim_end_chars(
    text: serde_json::Value,
    chars: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let text_units = string_units(&text)?;
    let char_units = string_units(&chars)?;
    let mut end = text_units.len();
    while end > 0 && char_units.contains(&text_units[end - 1]) {
        end -= 1;
    }
    Ok(crate::js::utf16_string(&text_units[..end]))
}

/// Port of `trimStartChars` (`packages/contracts/src/text/trim-chars.ts:12`).
pub fn trim_start_chars(
    text: serde_json::Value,
    chars: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let text_units = string_units(&text)?;
    let char_units = string_units(&chars)?;
    let mut start = 0;
    while start < text_units.len() && char_units.contains(&text_units[start]) {
        start += 1;
    }
    Ok(crate::js::utf16_string(&text_units[start..]))
}

fn string_units(value: &serde_json::Value) -> Result<Vec<u16>, String> {
    crate::js::string_units(value)
        .ok_or_else(|| "TypeError: trim input must be a string".to_string())
}

fn image_attributes(html: &str) -> Result<Vec<(String, String)>, String> {
    let bytes = html.as_bytes();
    if bytes.len() < 4
        || !bytes[0].eq_ignore_ascii_case(&b'<')
        || !bytes[1].eq_ignore_ascii_case(&b'i')
        || !bytes[2].eq_ignore_ascii_case(&b'm')
        || !bytes[3].eq_ignore_ascii_case(&b'g')
    {
        return Ok(Vec::new());
    }
    let next = html[4..].chars().next().unwrap_or('\0');
    if next != '/' && next != '>' && !is_js_whitespace(next) {
        return Ok(Vec::new());
    }

    let mut cursor = 4;
    let mut quote = None;
    while cursor < html.len() {
        let ch = html[cursor..].chars().next().unwrap_or('\0');
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
        } else {
            match ch {
                '"' | '\'' => quote = Some(ch),
                '>' => {
                    let attributes = &html[4..cursor];
                    return Ok(parse_attributes(attributes));
                }
                '<' => return Ok(Vec::new()),
                _ => {}
            }
        }
        cursor += ch.len_utf8();
    }
    Ok(Vec::new())
}

fn parse_attributes(input: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let mut cursor = 0;
    while cursor < input.len() {
        let whitespace_start = cursor;
        while cursor < input.len() {
            let ch = input[cursor..].chars().next().unwrap_or('\0');
            if !is_js_whitespace(ch) {
                break;
            }
            cursor += ch.len_utf8();
        }
        if cursor == whitespace_start {
            // The source regex only recognizes an attribute after whitespace.
            cursor += input[cursor..].chars().next().unwrap_or('\0').len_utf8();
            continue;
        }
        if cursor >= input.len() {
            break;
        }

        let name_start = cursor;
        while cursor < input.len() {
            let ch = input[cursor..].chars().next().unwrap_or('\0');
            if is_js_whitespace(ch) || matches!(ch, '"' | '\'' | '<' | '>' | '/' | '=') {
                break;
            }
            cursor += ch.len_utf8();
        }
        if cursor == name_start {
            cursor += input[cursor..].chars().next().unwrap_or('\0').len_utf8();
            continue;
        }
        let name = &input[name_start..cursor];

        let mut look = cursor;
        while look < input.len() {
            let ch = input[look..].chars().next().unwrap_or('\0');
            if !is_js_whitespace(ch) {
                break;
            }
            look += ch.len_utf8();
        }

        let mut value = String::new();
        if input[look..].starts_with('=') {
            cursor = look + 1;
            while cursor < input.len() {
                let ch = input[cursor..].chars().next().unwrap_or('\0');
                if !is_js_whitespace(ch) {
                    break;
                }
                cursor += ch.len_utf8();
            }
            if let Some(quote) = input[cursor..]
                .chars()
                .next()
                .filter(|ch| matches!(ch, '"' | '\''))
            {
                cursor += quote.len_utf8();
                let value_start = cursor;
                while cursor < input.len() {
                    let ch = input[cursor..].chars().next().unwrap_or('\0');
                    if ch == quote {
                        break;
                    }
                    cursor += ch.len_utf8();
                }
                value.push_str(&input[value_start..cursor]);
                if cursor < input.len() {
                    cursor += quote.len_utf8();
                }
            } else {
                let value_start = cursor;
                while cursor < input.len() {
                    let ch = input[cursor..].chars().next().unwrap_or('\0');
                    if is_js_whitespace(ch) || matches!(ch, '"' | '\'' | '=' | '<' | '>' | '`') {
                        break;
                    }
                    cursor += ch.len_utf8();
                }
                value.push_str(&input[value_start..cursor]);
            }
        }
        attributes.push((name.into(), value));
    }
    attributes
}

fn decode_entity(entity: &str) -> Option<char> {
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

fn is_js_whitespace(ch: char) -> bool {
    matches!(ch, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_only_the_requested_utf16_run() {
        assert_eq!(
            trim_end_chars(serde_json::json!("a--b---"), serde_json::json!("-")).unwrap(),
            serde_json::json!("a--b")
        );
        assert_eq!(
            trim_end_chars(serde_json::json!("---"), serde_json::json!("-")).unwrap(),
            serde_json::json!("")
        );
        assert_eq!(
            trim_end_chars(serde_json::json!("abc"), serde_json::json!("")).unwrap(),
            serde_json::json!("abc")
        );
        assert_eq!(
            trim_start_chars(serde_json::json!("//a/b"), serde_json::json!("/")).unwrap(),
            serde_json::json!("a/b")
        );
        assert_eq!(
            trim_start_chars(serde_json::json!("---"), serde_json::json!("-")).unwrap(),
            serde_json::json!("")
        );
    }

    #[test]
    fn trim_membership_uses_utf16_code_units() {
        assert_eq!(
            trim_end_chars(serde_json::json!("a😀"), serde_json::json!("😀")).unwrap(),
            serde_json::json!("a")
        );
        assert_eq!(
            trim_start_chars(serde_json::json!("😀a"), serde_json::json!("😀")).unwrap(),
            serde_json::json!("a")
        );
    }

    #[test]
    fn trim_preserves_lone_surrogates_from_raw_units() {
        assert_eq!(
            trim_end_chars(
                serde_json::json!({"$utf16":[65,55296]}),
                serde_json::json!({"$utf16":[55296]}),
            )
            .unwrap(),
            serde_json::json!("A")
        );
        assert_eq!(
            trim_start_chars(
                serde_json::json!({"$utf16":[55296,65]}),
                serde_json::json!({"$utf16":[55296]}),
            )
            .unwrap(),
            serde_json::json!("A")
        );
    }

    #[test]
    fn decodes_only_supported_single_pass_entities() {
        assert_eq!(
            decode_html_entities("&amp;lt; &#67; &#x1f600;".into()).unwrap(),
            "&lt; C 😀"
        );
        assert_eq!(
            decode_html_entities("&unknown; &amp &#-1;".into()).unwrap(),
            "&unknown; &amp &#-1;"
        );
        assert_eq!(
            decode_html_entities("&#0;&#xD800;&#x110000;".into()).unwrap(),
            "\u{fffd}\u{fffd}\u{fffd}"
        );
    }

    #[test]
    fn shortens_only_bare_web_addresses() {
        assert_eq!(
            link_label(
                "https://x.com/elonmusk/status/123?s=20".into(),
                "https://x.com/elonmusk/status/123?s=20".into(),
            )
            .unwrap(),
            "x.com/elonmusk/status/123"
        );
        assert_eq!(
            link_label("Post".into(), "https://x.com/a".into()).unwrap(),
            "Post"
        );
        assert_eq!(
            link_label(
                "https://example.com/café".into(),
                "https://example.com/caf%C3%A9".into(),
            )
            .unwrap(),
            "example.com/café"
        );
        assert_eq!(
            link_label(
                "https://аpple.com/login".into(),
                "https://аpple.com/login".into(),
            )
            .unwrap(),
            "xn--pple-43d.com/login"
        );
    }

    #[test]
    fn salvages_only_leading_br_or_img_alt() {
        assert_eq!(
            dropped_table_html_text("<BR />".into()).unwrap(),
            serde_json::json!(" ")
        );
        assert_eq!(
            dropped_table_html_text("<img title=\"alt=no\" alt=\"Chart &amp; graph\">".into())
                .unwrap(),
            serde_json::json!("Chart & graph")
        );
        assert_eq!(
            dropped_table_html_text("<img data-alt=\"no\">".into()).unwrap(),
            serde_json::Value::Null
        );
        assert_eq!(
            dropped_table_html_text("<img foo=\"x\"alt=\"no\">".into()).unwrap(),
            serde_json::Value::Null
        );
        assert_eq!(
            dropped_table_html_text("<img-custom alt=\"no\">".into()).unwrap(),
            serde_json::Value::Null
        );
    }
}
