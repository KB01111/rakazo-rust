//! The Rust port of `packages/core/src/messages/preview-message-text.ts`.
//!
//! The Markdown preview is deliberately a small heuristic pipeline, not a CommonMark parser.
//! JavaScript strings cross as UTF-16 values; lone surrogates are carried through a temporary
//! private-use mapping so Rust's Unicode scalar strings do not change observable output.

#![forbid(unsafe_code)]

use regex::{Captures, Regex};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

const PAYLOAD_MARK: char = '\u{e000}';
const MARK_TOKEN: &str = "\u{e000}0\u{e000}";
const MAX_PREVIEW_SOURCE: f64 = 4_096.0;
const MAX_QUOTABLE_SOURCE_LENGTH: usize = 100_000;
const SURROGATE_COUNT: u32 = 2_048;
const PUA_START: u32 = 0xe100;
const PUA_END: u32 = 0xf8ff;

#[derive(Debug)]
struct Patterns {
    autolink: Regex,
    email: Regex,
    empty_emphasis: Regex,
    strike: Regex,
    non_payload: Regex,
    table_row: Regex,
    separator_cell: Regex,
    heading_marker: Regex,
    quote_marker: Regex,
    list_marker: Regex,
    ordered_marker: Regex,
    break_marker: Regex,
    underscore_runs: Regex,
    html_tag_start: Regex,
    open_fence: Regex,
    escape: Regex,
    letter_start: Regex,
    letter_end: Regex,
    nonspace_end: Regex,
    nonspace_start: Regex,
}

impl Patterns {
    fn new() -> Result<Self, String> {
        let compile = |pattern: &str| Regex::new(pattern).map_err(|error| error.to_string());
        Ok(Self {
            autolink: compile(r"<([A-Za-z][A-Za-z0-9+.-]{1,31}:[^<>\s]*)>")?,
            email: compile(r"<([^<>\s]+@[^<>\s]+\.[^<>\s]+)>")?,
            empty_emphasis: compile(r"(?m)^\s*(?:\*\*[ \t]*\*\*|\*[ \t]+\*)\s*$")?,
            strike: compile(r"~~(.*?)~~")?,
            non_payload: compile(r"[^\x{e000}]+")?,
            table_row: compile(r"^\s*\|([^\r\n]+)\|\s*$")?,
            separator_cell: compile(r"^:?-+:?$")?,
            heading_marker: compile(r"^\s{0,3}#{1,6}\s+")?,
            quote_marker: compile(r"^\s*>\s?")?,
            list_marker: compile(r"^\s*[-*+]\s+(?:\[[ xX]\](?:\s+|$))?")?,
            ordered_marker: compile(r"^\s*\d+[.)]\s+(?:\[[ xX]\](?:\s+|$))?")?,
            break_marker: compile(r"^\s*[-*_]{3,}\s*$")?,
            underscore_runs: compile(r"_+")?,
            html_tag_start: compile(
                r#"(?:[!?]|/?[A-Za-z][A-Za-z0-9-]*(?:[/>]|\s+(?:[/>]|[A-Za-z_:@][^\s"'<>/=&]*(?:[\s=/>]|$))))"#,
            )?,
            open_fence: compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")?,
            escape: compile(r##"\\([!"#$%&'()*+,\-./:;<=>?@\[\\\]^_`{|}~])"##)?,
            letter_start: compile(r"^[\p{L}\p{N}\p{M}]")?,
            letter_end: compile(r"[\p{L}\p{N}\p{M}]$")?,
            nonspace_end: compile(r"\S$")?,
            nonspace_start: compile(r"^\S")?,
        })
    }
}

static PATTERNS: OnceLock<Patterns> = OnceLock::new();

fn patterns() -> Result<&'static Patterns, String> {
    if let Some(patterns) = PATTERNS.get() {
        return Ok(patterns);
    }
    let patterns = Patterns::new()?;
    let _ = PATTERNS.set(patterns);
    PATTERNS
        .get()
        .ok_or_else(|| "TypeError: regular expression initialization failed".to_string())
}

/// Port of `plainTextFromMarkdown` (`packages/core/src/messages/preview-message-text.ts:5`).
pub fn plain_text_from_markdown(markdown: Value, options: Value) -> Result<Value, String> {
    let input = js_string_units(&markdown).ok_or_else(|| {
        if is_undefined(&markdown) {
            "TypeError: Cannot read properties of undefined (reading 'replace')".to_string()
        } else {
            "TypeError: markdown.replace is not a function".to_string()
        }
    })?;
    let max_source = max_source(options)?;
    let normalized = normalize_newlines(&input);
    let (source, truncated) = if number_at_most_length(max_source, normalized.len()) {
        (normalized, false)
    } else {
        let body = trim_start_units(&normalized);
        if number_at_most_length(max_source, body.len()) {
            (body, false)
        } else {
            (truncate_units(&body, max_source), true)
        }
    };
    let (sentinel_base, mut text) = encode_units(&source);
    let patterns = patterns()?;
    text = text.replace(PAYLOAD_MARK, MARK_TOKEN);
    let mut payloads = vec![PAYLOAD_MARK.to_string()];
    text = take_fenced_code(&text, &mut payloads, truncated, patterns)?;
    text = strip_closing_heading_markers(&text, truncated);
    text = take_inline_code(&text, &mut payloads);
    text = take_escapes(&text, &mut payloads, patterns)?;
    text = take_links(&text);
    text = replace_matches(&text, &patterns.autolink, |captures| {
        let url = capture(captures, 1);
        let restored = restore_payload(url, &payloads)?;
        Ok(stash(restored, &mut payloads))
    })?;
    text = replace_matches(&text, &patterns.email, |captures| {
        let email = capture(captures, 1);
        let restored = restore_payload(email, &payloads)?;
        Ok(stash(restored, &mut payloads))
    })?;
    text = strip_html_tags(&text, patterns)?;
    text = strip_underscore_emphasis(&text, patterns)?;
    text = flatten_table_rows(&text, patterns)?;
    text = patterns.empty_emphasis.replace_all(&text, "").into_owned();
    text = strip_strong_emphasis(&text);
    text = strip_single_emphasis(&text);
    text = patterns.strike.replace_all(&text, "$1").into_owned();
    text = replace_matches(&text, &patterns.non_payload, |part| {
        Ok(decode_html_entities(capture(part, 0)).replace(PAYLOAD_MARK, MARK_TOKEN))
    })?;
    text = restore_payload(&text, &payloads)?;
    let units = collapse_js_whitespace(&decode_units(&text, sentinel_base));
    Ok(crate::js::utf16_string(&units))
}

/// Port of `previewMessageText` (`packages/core/src/messages/preview-message-text.ts:45`).
pub fn preview_message_text(message: Value, labels: Value) -> Result<Value, String> {
    preview_message_text_ref(&message, &labels)
}

fn preview_message_text_ref(message: &Value, labels: &Value) -> Result<Value, String> {
    let blocks_value = property_value(message, "blocks")?;
    let blocks = array_property(&blocks_value, "some")?;
    for block in blocks {
        let kind = property_value(block, "kind")?;
        if matches!(kind, Value::String(value) if value == "delivery") {
            return property_value(labels, "message");
        }
    }

    let role = property(message, "role")?;
    let mut joined: Vec<u16> = Vec::new();
    for block in blocks {
        let kind = property(block, "kind")?;
        let is_channel = matches!(kind, Some(Value::String(value)) if value == "channel_message");
        let is_text = matches!(kind, Some(Value::String(value)) if value == "text");
        if !is_channel && !is_text {
            continue;
        }
        let raw = clone_or_undefined(property(block, "text")?);
        if is_text && matches!(role, Some(Value::String(value)) if value == "bot") {
            let plain = plain_text_from_markdown(raw, crate::js::undefined())?;
            let units = js_string_units(&plain).unwrap_or_default();
            if !units.is_empty() {
                if !joined.is_empty() {
                    joined.push(b' ' as u16);
                }
                joined.extend_from_slice(&units);
            }
        } else if truthy(raw.clone()) {
            let units = js_to_units(raw);
            if !joined.is_empty() {
                joined.push(b' ' as u16);
            }
            joined.extend_from_slice(&units);
        }
    }
    let text = trim_units(&joined);
    if !text.is_empty() {
        return Ok(crate::js::utf16_string(&text));
    }

    for block in blocks {
        let kind = property(block, "kind")?;
        if !matches!(kind, Some(Value::String(value)) if value == "ask") {
            continue;
        }
        let input = property(block, "input")?;
        let approval = property(block, "approvalEffectId")?;
        let instruction = property(block, "instructionUpdate")?;
        let secret = matches!(input, Some(Value::String(value)) if value == "secret");
        if secret || truthy(clone_or_undefined(approval)) || truthy(clone_or_undefined(instruction))
        {
            continue;
        }
        let value = property_value(block, "text")?;
        let text = js_string_units(&value).ok_or_else(|| {
            if is_undefined(&value) {
                "TypeError: Cannot read properties of undefined (reading 'slice')".to_string()
            } else {
                "TypeError: block.text.slice is not a function".to_string()
            }
        })?;
        let excerpt = compact_reply_excerpt(&text[..text.len().min(MAX_QUOTABLE_SOURCE_LENGTH)]);
        if !excerpt.is_empty() {
            return Ok(crate::js::utf16_string(&excerpt));
        }
    }

    let image = blocks.iter().find(|block| {
        property(block, "kind")
            .map(|kind| matches!(kind, Some(Value::String(value)) if value == "image"))
            .unwrap_or(false)
    });
    let file = blocks.iter().find(|block| {
        property(block, "kind")
            .map(|kind| matches!(kind, Some(Value::String(value)) if value == "file"))
            .unwrap_or(false)
    });
    if let Some(block) = image.or(file) {
        let kind = property(block, "kind")?;
        if matches!(kind, Some(Value::String(value)) if value == "image") {
            return property_value(labels, "photo");
        }
        let name = property_value(block, "name")?;
        if truthy(name.clone()) {
            return Ok(name);
        }
        return property_value(labels, "attachment");
    }
    property_value(labels, "message")
}

fn reply_attachment(blocks: &[Value]) -> Result<Value, String> {
    let mut selected = None;
    for block in blocks {
        if matches!(property(block, "kind")?, Some(Value::String(value)) if value == "image") {
            selected = Some(block);
            break;
        }
    }
    if selected.is_none() {
        for block in blocks {
            if matches!(property(block, "kind")?, Some(Value::String(value)) if value == "file") {
                selected = Some(block);
                break;
            }
        }
    }
    let Some(block) = selected else {
        return Ok(crate::js::undefined());
    };
    Ok(json!({
        "kind": property_value(block, "kind")?,
        "artifactId": clone_or_undefined(property(block, "artifactId")?),
        "mimeType": clone_or_undefined(property(block, "mimeType")?),
        "name": clone_or_undefined(property(block, "name")?),
    }))
}

pub fn normalize_bot_messages(messages: Value, labels: Value) -> Result<Value, String> {
    let messages = match messages {
        Value::Array(messages) => messages,
        Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'map')".to_string());
        }
        value if is_undefined(&value) => {
            return Err(
                "TypeError: Cannot read properties of undefined (reading 'map')".to_string(),
            );
        }
        _ => return Err("TypeError: messages.map is not a function".to_string()),
    };
    let mut out = Vec::with_capacity(messages.len());
    for message in messages {
        let text = preview_message_text_ref(&message, &labels)?;
        let blocks_value = property_value(&message, "blocks")?;
        let blocks = array_property(&blocks_value, "some")?;
        let attachment = reply_attachment(blocks)?;
        let mut item = Map::new();
        item.insert("text".to_string(), text);
        if !is_undefined(&attachment) {
            item.insert("attachment".to_string(), attachment);
        }
        out.push(Value::Object(item));
    }
    Ok(Value::Array(out))
}

fn max_source(options: Value) -> Result<f64, String> {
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
        Some(value) => crate::js::as_number(value)
            .ok_or_else(|| "TypeError: maxSource must be a number".to_string()),
    }
}

fn number_at_most_length(number: f64, length: usize) -> bool {
    !number.is_nan() && number >= length as f64
}

fn normalize_newlines(units: &[u16]) -> Vec<u16> {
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

fn truncate_units(units: &[u16], offset: f64) -> Vec<u16> {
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

fn js_slice_end(offset: f64, length: usize) -> usize {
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

fn js_char_code_at(units: &[u16], index: f64) -> Option<u16> {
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

fn choose_sentinel_base(units: &[u16]) -> Option<u32> {
    let mut used: Vec<u16> = units
        .iter()
        .copied()
        .filter(|unit| (*unit as u32) >= PUA_START && (*unit as u32) <= PUA_END)
        .collect();
    used.sort_unstable();
    used.dedup();
    (PUA_START..=PUA_END - SURROGATE_COUNT + 1).find(|base| {
        used.iter()
            .all(|unit| (*unit as u32) < *base || (*unit as u32) >= *base + SURROGATE_COUNT)
    })
}

fn encode_units(units: &[u16]) -> (Option<u32>, String) {
    let Some(base) = choose_sentinel_base(units) else {
        return (None, String::from_utf16_lossy(units).to_string());
    };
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
                    out.push(ch);
                }
                index += 2;
                continue;
            }
            if let Some(ch) = char::from_u32(base + (high - 0xd800) as u32) {
                out.push(ch);
            }
        } else if (0xdc00..=0xdfff).contains(&high) {
            if let Some(ch) = char::from_u32(base + (high - 0xd800) as u32) {
                out.push(ch);
            }
        } else if let Some(ch) = char::from_u32(high as u32) {
            out.push(ch);
        }
        index += 1;
    }
    (Some(base), out)
}

fn decode_units(text: &str, base: Option<u32>) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.encode_utf16().count());
    for ch in text.chars() {
        if let Some(base) = base {
            let point = ch as u32;
            if point >= base && point < base + SURROGATE_COUNT {
                out.push((0xd800 + (point - base)) as u16);
                continue;
            }
        }
        let mut buffer = [0u16; 2];
        out.extend_from_slice(ch.encode_utf16(&mut buffer));
    }
    out
}

fn strip_closing_heading_markers(text: &str, truncated: bool) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let last_line = lines.len().saturating_sub(1);
    let mut out = Vec::with_capacity(lines.len());
    for (index, line) in lines.into_iter().enumerate() {
        if truncated && index == last_line {
            out.push(line.to_string());
            continue;
        }
        let bytes = line.as_bytes();
        let mut pos = 0;
        while pos < bytes.len() && bytes[pos] == b' ' && pos < 3 {
            pos += 1;
        }
        let hash_start = pos;
        while pos < bytes.len() && bytes[pos] == b'#' && pos - hash_start < 6 {
            pos += 1;
        }
        if pos == hash_start || pos >= bytes.len() || !matches!(bytes[pos], b' ' | b'\t') {
            out.push(line.to_string());
            continue;
        }
        let content_start = pos;
        let mut end = bytes.len();
        while end > content_start && matches!(bytes[end - 1], b' ' | b'\t') {
            end -= 1;
        }
        let hash_end = end;
        while end > content_start && bytes[end - 1] == b'#' {
            end -= 1;
        }
        if end == hash_end || end == content_start || !matches!(bytes[end - 1], b' ' | b'\t') {
            out.push(line.to_string());
            continue;
        }
        while end > content_start && matches!(bytes[end - 1], b' ' | b'\t') {
            end -= 1;
        }
        let mut heading = line[..end].to_string();
        heading.push(' ');
        out.push(heading);
    }
    out.join("\n")
}

fn strip_strong_emphasis(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    let mut search = 0;
    while let Some(relative) = text[search..].find("**") {
        let open = search + relative;
        let after = open + 2;
        if text[after..].chars().next().is_none_or(is_js_whitespace) {
            search = after;
            continue;
        }
        let mut close_search = after;
        let mut close = None;
        while let Some(relative) = text[close_search..].find("**") {
            let candidate = close_search + relative;
            let content = &text[after..candidate];
            if !content.contains('\n')
                && content
                    .chars()
                    .next_back()
                    .is_some_and(|ch| !is_js_whitespace(ch))
            {
                close = Some(candidate);
                break;
            }
            close_search = candidate + 2;
        }
        if let Some(close) = close {
            out.push_str(&text[from..open]);
            out.push_str(&text[after..close]);
            from = close + 2;
            search = from;
        } else {
            search = after;
        }
    }
    out.push_str(&text[from..]);
    out
}

fn strip_single_emphasis(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    let mut search = 0;
    while let Some(relative) = text[search..].find('*') {
        let open = search + relative;
        let after = open + 1;
        if text[after..].chars().next().is_none_or(is_js_whitespace) {
            search = after;
            continue;
        }
        let Some(relative) = text[after..].find('*') else {
            break;
        };
        let close = after + relative;
        let content = &text[after..close];
        if !content.contains('\n')
            && content
                .chars()
                .next_back()
                .is_some_and(|ch| !is_js_whitespace(ch))
        {
            out.push_str(&text[from..open]);
            out.push_str(content);
            from = close + 1;
            search = from;
        } else {
            search = after;
        }
    }
    out.push_str(&text[from..]);
    out
}

fn take_fenced_code(
    text: &str,
    payloads: &mut Vec<String>,
    truncated: bool,
    patterns: &Patterns,
) -> Result<String, String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].to_string();
        let Some(open) = patterns.open_fence.captures(line.as_str()) else {
            out.push(line);
            index += 1;
            continue;
        };
        let marker = capture(&open, 1);
        if marker.is_empty() {
            out.push(line);
            index += 1;
            continue;
        }
        let fence_char = marker.as_bytes()[0];
        if fence_char == b'`' && capture(&open, 2).contains('`') {
            out.push(line);
            index += 1;
            continue;
        }
        let mut body = Vec::new();
        let mut closed = false;
        let mut saw_closer = false;
        let mut next = index + 1;
        while next < lines.len() {
            let close = patterns.open_fence.captures(lines[next]);
            if let Some(close) = close {
                let close_marker = capture(&close, 1);
                if !close_marker.is_empty() && trim_js_str(capture(&close, 2)).is_empty() {
                    saw_closer = true;
                    if close_marker.as_bytes()[0] == fence_char
                        && close_marker.len() >= marker.len()
                    {
                        closed = true;
                        break;
                    }
                }
            }
            body.push(lines[next].to_string());
            next += 1;
        }
        if !closed {
            if truncated && next == lines.len() {
                out.push(stash(body.join("\n"), payloads));
                break;
            }
            out.push(line);
            if !saw_closer {
                out.extend(lines[index + 1..].iter().map(|line| (*line).to_string()));
                break;
            }
            index += 1;
            continue;
        }
        out.push(stash(body.join("\n"), payloads));
        index = next + 1;
    }
    Ok(out.join("\n"))
}

fn take_inline_code(text: &str, payloads: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        if text.as_bytes()[index] != b'`' {
            let Some(ch) = text[index..].chars().next() else {
                break;
            };
            out.push(ch);
            index += ch.len_utf8();
            continue;
        }
        let start = index;
        while index < text.len() && text.as_bytes()[index] == b'`' {
            index += 1;
        }
        let count = index - start;
        let Some(close) = find_inline_code_close(text, index, count) else {
            out.push_str(&text[start..index]);
            continue;
        };
        out.push_str(&stash(text[index..close].to_string(), payloads));
        index = close + count;
    }
    out
}

fn find_inline_code_close(text: &str, from: usize, count: usize) -> Option<usize> {
    let mut index = from;
    while index < text.len() {
        if text.as_bytes()[index] != b'`' {
            index += text[index..].chars().next()?.len_utf8();
            continue;
        }
        let start = index;
        while index < text.len() && text.as_bytes()[index] == b'`' {
            index += 1;
        }
        if index - start == count {
            return Some(start);
        }
    }
    None
}

fn take_escapes(
    text: &str,
    payloads: &mut Vec<String>,
    patterns: &Patterns,
) -> Result<String, String> {
    replace_matches(text, &patterns.escape, |captures| {
        Ok(stash(capture(captures, 1).to_string(), payloads))
    })
}

fn take_links(text: &str) -> String {
    let close_bracket = closer_at(text, '[', ']');
    let close_paren = closer_at(text, '(', ')');
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        let image = text[index..].starts_with("![");
        if image || text.as_bytes().get(index) == Some(&b'[') {
            let open = if image { index + 1 } else { index };
            if let Some(label_end) = close_bracket.get(open).copied().flatten()
                && text.as_bytes().get(label_end + 1) == Some(&b'(')
                && let Some(dest_end) = close_paren.get(label_end + 1).copied().flatten()
            {
                out.push_str(&text[open + 1..label_end]);
                index = dest_end + 1;
                continue;
            }
        }
        let Some(ch) = text[index..].chars().next() else {
            break;
        };
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn closer_at(text: &str, open: char, close: char) -> Vec<Option<usize>> {
    let mut close_at = vec![None; text.len()];
    let mut stack = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if ch == '\\' {
            chars.next();
            continue;
        }
        if ch == open {
            stack.push(index);
        } else if ch == close
            && let Some(start) = stack.pop()
        {
            close_at[start] = Some(index);
        }
    }
    close_at
}

fn strip_html_tags(text: &str, patterns: &Patterns) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        if text.as_bytes()[index] == b'<'
            && is_html_tag_start(text, index + 1, patterns)?
            && let Some(close) = html_tag_close(text, index)
        {
            out.push(' ');
            index = close + 1;
            continue;
        }
        let Some(ch) = text[index..].chars().next() else {
            break;
        };
        out.push(ch);
        index += ch.len_utf8();
    }
    Ok(out)
}

fn is_html_tag_start(text: &str, at: usize, patterns: &Patterns) -> Result<bool, String> {
    Ok(patterns
        .html_tag_start
        .find(&text[at..])
        .is_some_and(|matched| matched.start() == 0))
}

fn html_tag_close(text: &str, open: usize) -> Option<usize> {
    if text[open..].starts_with("<!--") {
        return text[open + 4..]
            .find("-->")
            .map(|relative| open + 4 + relative + 2)
            .or_else(|| text.len().checked_sub(1));
    }
    let mut quote = None;
    let mut gt_in_open_quote = None;
    let mut index = open + 1;
    while index < text.len() {
        let ch = text[index..].chars().next()?;
        if let Some(active) = quote {
            if ch == active {
                quote = None;
                gt_in_open_quote = None;
            } else if ch == '>' && gt_in_open_quote.is_none() {
                gt_in_open_quote = Some(index);
            }
        } else if matches!(ch, '"' | '\'') {
            quote = Some(ch);
        } else if ch == '>' {
            return Some(index);
        }
        index += ch.len_utf8();
    }
    if let Some(index) = gt_in_open_quote {
        return Some(index);
    }
    if quote.is_some() && text.len() > open + 1 {
        return text.len().checked_sub(1);
    }
    None
}

fn strip_underscore_emphasis(text: &str, patterns: &Patterns) -> Result<String, String> {
    #[derive(Clone, Copy)]
    struct Delimiter {
        start: usize,
        end: usize,
        removed: usize,
    }
    let units = crate::utf16::units(text);
    let mut delimiters: Vec<Delimiter> = Vec::new();
    let mut openers: Vec<usize> = Vec::new();
    let mut previous_end = 0;
    for matched in patterns.underscore_runs.find_iter(text) {
        let start = matched.start();
        let end = matched.end();
        if text[previous_end..start].contains('\n') {
            openers.clear();
        }
        previous_end = end;
        let start_utf16 = crate::utf16::utf16_offset(text, start);
        let end_utf16 = crate::utf16::utf16_offset(text, end);
        let before = crate::utf16::slice(&units, start_utf16.saturating_sub(2), start_utf16);
        let after = crate::utf16::slice(&units, end_utf16, end_utf16 + 2);
        let can_close =
            !patterns.letter_start.is_match(&after) && patterns.nonspace_end.is_match(&before);
        let delimiter = Delimiter {
            start,
            end,
            removed: 0,
        };
        let delimiter_index = delimiters.len();
        delimiters.push(delimiter);
        let mut remaining = end - start;
        while can_close && remaining > 0 {
            let Some(opener_index) = openers.last_mut() else {
                break;
            };
            let opener = delimiters[*opener_index];
            let available = opener.end - opener.start - opener.removed;
            let paired = available.min(remaining);
            delimiters[*opener_index].removed += paired;
            delimiters[delimiter_index].removed += paired;
            remaining -= paired;
            if paired == available {
                openers.pop();
            }
        }
        if remaining > 0
            && !patterns.letter_end.is_match(&before)
            && patterns.nonspace_start.is_match(&after)
        {
            openers.push(delimiter_index);
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for delimiter in delimiters {
        if delimiter.removed == 0 {
            continue;
        }
        out.push_str(&text[from..delimiter.start]);
        out.push_str(&"_".repeat(delimiter.end - delimiter.start - delimiter.removed));
        from = delimiter.end;
    }
    out.push_str(&text[from..]);
    Ok(out)
}

fn flatten_table_rows(text: &str, patterns: &Patterns) -> Result<String, String> {
    let mut out: Vec<String> = Vec::new();
    let mut in_table = false;
    let mut prev_had_pipe = false;
    let mut prev_flattened = false;
    for raw_line in text.split('\n') {
        let line = strip_line_marker(raw_line, patterns)?;
        if line != raw_line {
            in_table = false;
            prev_had_pipe = false;
            prev_flattened = false;
            if !is_table_separator(&line, patterns)? {
                out.push(if patterns.table_row.is_match(&line) {
                    table_cells(&line)
                } else {
                    line
                });
            }
            continue;
        }
        if !line.contains('|') {
            in_table = false;
            prev_had_pipe = false;
            prev_flattened = false;
            out.push(line);
            continue;
        }
        if in_table {
            out.push(table_cells(&line));
            prev_had_pipe = true;
            prev_flattened = true;
            continue;
        }
        if is_table_separator(&line, patterns)? {
            if prev_had_pipe {
                in_table = true;
                if !prev_flattened {
                    let last = out.len().saturating_sub(1);
                    if let Some(slot) = out.get_mut(last) {
                        *slot = table_cells(slot);
                    }
                }
            }
            continue;
        }
        if patterns.table_row.is_match(&line) {
            out.push(table_cells(&line));
            prev_flattened = true;
        } else {
            out.push(line);
            prev_flattened = false;
        }
        prev_had_pipe = true;
    }
    Ok(out.join("\n"))
}

fn strip_line_marker(line: &str, patterns: &Patterns) -> Result<String, String> {
    let stripped = patterns.heading_marker.replace(line, "").into_owned();
    let stripped = patterns.quote_marker.replace(&stripped, "").into_owned();
    let stripped = patterns.list_marker.replace(&stripped, "").into_owned();
    let stripped = patterns.ordered_marker.replace(&stripped, "").into_owned();
    Ok(if patterns.break_marker.is_match(&stripped) {
        String::new()
    } else {
        stripped
    })
}

fn is_table_separator(line: &str, patterns: &Patterns) -> Result<bool, String> {
    let trimmed = trim_js_str(line);
    if !trimmed.contains('-') {
        return Ok(false);
    }
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    for cell in trimmed.split('|') {
        if !patterns.separator_cell.is_match(trim_js_str(cell)) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn table_cells(line: &str) -> String {
    line.split('|')
        .map(trim_js_str)
        .filter(|cell| !cell.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn replace_matches<F>(text: &str, pattern: &Regex, mut replacement: F) -> Result<String, String>
where
    F: FnMut(&Captures<'_>) -> Result<String, String>,
{
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for captures in pattern.captures_iter(text) {
        let Some(full) = captures.get(0) else {
            continue;
        };
        if full.start() < last {
            continue;
        }
        out.push_str(&text[last..full.start()]);
        out.push_str(&replacement(&captures)?);
        last = full.end();
    }
    out.push_str(&text[last..]);
    Ok(out)
}

fn capture<'a>(captures: &'a Captures<'_>, index: usize) -> &'a str {
    captures.get(index).map_or("", |matched| matched.as_str())
}

fn restore_payload(text: &str, payloads: &[String]) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(PAYLOAD_MARK) {
        out.push_str(&rest[..start]);
        let after = &rest[start + PAYLOAD_MARK.len_utf8()..];
        let Some(end) = after.find(PAYLOAD_MARK) else {
            out.push_str(&rest[start..]);
            return Ok(out);
        };
        if let Some(payload) = after[..end]
            .parse::<usize>()
            .ok()
            .and_then(|index| payloads.get(index))
        {
            out.push_str(&restore_payload(payload, payloads)?);
        }
        rest = &after[end + PAYLOAD_MARK.len_utf8()..];
    }
    out.push_str(rest);
    Ok(out)
}

fn stash(payload: String, payloads: &mut Vec<String>) -> String {
    let index = payloads.len();
    payloads.push(payload.replace(PAYLOAD_MARK, MARK_TOKEN));
    format!("{PAYLOAD_MARK}{index}{PAYLOAD_MARK}")
}

fn decode_html_entities(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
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
    out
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

fn is_js_whitespace_unit(unit: u16) -> bool {
    char::from_u32(unit as u32).is_some_and(is_js_whitespace)
}

fn trim_js_str(value: &str) -> &str {
    value.trim_matches(|ch: char| is_js_whitespace(ch))
}

fn trim_start_units(units: &[u16]) -> Vec<u16> {
    let start = units
        .iter()
        .position(|unit| !is_js_whitespace_unit(*unit))
        .unwrap_or(units.len());
    units[start..].to_vec()
}

fn trim_units(units: &[u16]) -> Vec<u16> {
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

fn collapse_js_whitespace(units: &[u16]) -> Vec<u16> {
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

fn compact_reply_excerpt(units: &[u16]) -> Vec<u16> {
    for line in split_lines(units) {
        let line = trim_units(&line);
        if line.is_empty() {
            continue;
        }
        let mut excerpt = line[..line.len().min(280)].to_vec();
        if excerpt
            .last()
            .is_some_and(|unit| (0xd800..=0xdbff).contains(unit))
        {
            excerpt.pop();
        }
        return excerpt;
    }
    Vec::new()
}

fn split_lines(units: &[u16]) -> Vec<Vec<u16>> {
    let mut lines = Vec::new();
    let mut line = Vec::new();
    let mut index = 0;
    while index < units.len() {
        if units[index] == b'\r' as u16 {
            lines.push(std::mem::take(&mut line));
            index += 1;
            if units.get(index) == Some(&(b'\n' as u16)) {
                index += 1;
            }
        } else if units[index] == b'\n' as u16 {
            lines.push(std::mem::take(&mut line));
            index += 1;
        } else {
            line.push(units[index]);
            index += 1;
        }
    }
    lines.push(line);
    lines
}

fn property<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    match value {
        Value::Null => Err(format!(
            "TypeError: Cannot read properties of null (reading '{key}')"
        )),
        Value::Object(object) if is_undefined(value) => Err(format!(
            "TypeError: Cannot read properties of undefined (reading '{key}')"
        )),
        Value::Object(object) => Ok(object.get(key)),
        _ => Ok(None),
    }
}

fn property_value(value: &Value, key: &str) -> Result<Value, String> {
    property(value, key).map(clone_or_undefined)
}

fn array_property<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match value {
        Value::Array(array) => Ok(array),
        Value::Null => Err(format!(
            "TypeError: Cannot read properties of null (reading '{key}')"
        )),
        Value::Object(object) if is_undefined(value) => Err(format!(
            "TypeError: Cannot read properties of undefined (reading '{key}')"
        )),
        _ => Err(format!("TypeError: {key} is not a function")),
    }
}

fn clone_or_undefined(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or_else(undefined)
}

fn undefined() -> Value {
    json!({"$undefined":true})
}

fn is_undefined(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == 1 && object.get("$undefined") == Some(&Value::Bool(true))
    })
}

fn truthy(value: Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => value,
        Value::Number(value) => value
            .as_f64()
            .is_some_and(|number| number != 0.0 && !number.is_nan()),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) => true,
        Value::Object(object) => {
            object.len() != 1 || object.get("$undefined") != Some(&Value::Bool(true))
        }
    }
}

fn js_string_units(value: &Value) -> Option<Vec<u16>> {
    crate::js::string_units(value)
}

fn js_to_units(value: Value) -> Vec<u16> {
    if let Some(units) = js_string_units(&value) {
        return units;
    }
    match value {
        Value::Null => Vec::new(),
        Value::Bool(value) => crate::utf16::units(if value { "true" } else { "false" }),
        Value::Number(value) => crate::utf16::units(&crate::js::number_to_string(
            value.as_f64().unwrap_or(f64::NAN),
        )),
        Value::String(value) => crate::utf16::units(&value),
        Value::Array(values) => {
            let mut out = Vec::new();
            for (index, value) in values.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',' as u16);
                }
                if !matches!(value, Value::Null) && !is_undefined(&value) {
                    out.extend(js_to_units(value));
                }
            }
            out
        }
        Value::Object(_) => crate::utf16::units("[object Object]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels() -> Value {
        json!({"photo":"Photo","attachment":"Attachment","message":"Message"})
    }

    #[test]
    fn plain_markdown_strips_formatting_and_collapses_lines() {
        assert_eq!(
            plain_text_from_markdown(json!("## Café 😀\n\n**Ready**"), crate::js::undefined())
                .unwrap(),
            json!("Café 😀 Ready")
        );
    }

    #[test]
    fn plain_markdown_pairs_underscore_emphasis_once() {
        assert_eq!(
            plain_text_from_markdown(json!("_one_ __two__ ___three___"), crate::js::undefined())
                .unwrap(),
            json!("one two three")
        );
    }

    #[test]
    fn plain_markdown_flattens_tables_and_keeps_code_literal() {
        assert_eq!(
            plain_text_from_markdown(
                json!("| A | B |\n| --- | --- |\n| `x|y` | [docs](https://example.test) |"),
                crate::js::undefined(),
            )
            .unwrap(),
            json!("A, B x|y, docs")
        );
    }

    #[test]
    fn plain_markdown_preserves_a_lone_surrogate_from_a_negative_bound() {
        assert_eq!(
            plain_text_from_markdown(json!("aba😀b😀c"), json!({"maxSource":-2.5})).unwrap(),
            json!({"$utf16":[97,98,97,55357,56832,98,55357]})
        );
    }

    #[test]
    fn plain_markdown_rejects_null_options_like_javascript() {
        assert_eq!(
            plain_text_from_markdown(json!("text"), Value::Null).unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'maxSource')"
        );
    }

    #[test]
    fn preview_hides_delivery_prompts() {
        assert_eq!(
            preview_message_text(
                json!({"role":"bot","blocks":[{"kind":"delivery"},{"kind":"text","text":"Hidden"}]}),
                labels(),
            )
            .unwrap(),
            json!("Message")
        );
    }

    #[test]
    fn preview_reads_bot_markdown_but_keeps_user_text_literal() {
        assert_eq!(
            preview_message_text(
                json!({"role":"bot","blocks":[{"kind":"text","text":"**Hello**"},{"kind":"text","text":"there"}]}),
                labels(),
            )
            .unwrap(),
            json!("Hello there")
        );
        assert_eq!(
            preview_message_text(
                json!({"role":"user","blocks":[{"kind":"text","text":"**literal**"}]}),
                labels(),
            )
            .unwrap(),
            json!("**literal**")
        );
    }

    #[test]
    fn preview_prefers_question_then_attachment_then_generic_label() {
        assert_eq!(
            preview_message_text(
                json!({"role":"bot","blocks":[{"kind":"image","artifactId":"p","mimeType":"image/png","name":"p.png"},{"kind":"ask","text":"Which release?"}]}),
                labels(),
            )
            .unwrap(),
            json!("Which release?")
        );
        assert_eq!(
            preview_message_text(
                json!({"role":"bot","blocks":[{"kind":"file","artifactId":"f","mimeType":"application/pdf","name":"notes.pdf"}]}),
                labels(),
            )
            .unwrap(),
            json!("notes.pdf")
        );
        assert_eq!(
            preview_message_text(json!({"role":"bot","blocks":[]}), labels()).unwrap(),
            json!("Message")
        );
    }

    #[test]
    fn preview_matches_javascript_property_errors() {
        assert_eq!(
            preview_message_text(Value::Null, labels()).unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'blocks')"
        );
        assert_eq!(
            preview_message_text(json!({"role":"bot","blocks":[null]}), labels()).unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'kind')"
        );
    }

    #[test]
    fn preview_batch_returns_empty_for_no_messages() {
        assert_eq!(
            normalize_bot_messages(json!([]), labels()).unwrap(),
            json!([])
        );
    }

    #[test]
    fn preview_batch_keeps_order_duplicates_and_utf16() {
        let bot = json!({"role":"bot","blocks":[{"kind":"text","text":"**Hello**"}]});
        let user =
            json!({"role":"user","blocks":[{"kind":"text","text":{"$utf16":[97,55296,98]}}]});
        assert_eq!(
            normalize_bot_messages(json!([bot, user, bot]), labels()).unwrap(),
            json!([
                {"text":"Hello"},
                {"text":{"$utf16":[97,55296,98]}},
                {"text":"Hello"}
            ])
        );
    }

    #[test]
    fn preview_batch_returns_text_and_attachment_metadata_independently() {
        let messages = json!([
            {"role":"user","blocks":[
                {"kind":"file","artifactId":"doc","mimeType":"application/pdf","name":"notes.pdf","size":12},
                {"kind":"image","artifactId":"photo","mimeType":"image/png","name":"photo.png"},
                {"kind":"image","artifactId":"second","mimeType":"image/png","name":"second.png"}
            ]},
            {"role":"user","blocks":[
                {"kind":"file","artifactId":"doc","mimeType":"application/pdf","name":"notes.pdf","size":12}
            ]}
        ]);
        assert_eq!(
            normalize_bot_messages(messages, labels()).unwrap(),
            json!([
                {
                    "text":"Photo",
                    "attachment":{"kind":"image","artifactId":"photo","mimeType":"image/png","name":"photo.png"}
                },
                {
                    "text":"notes.pdf",
                    "attachment":{"kind":"file","artifactId":"doc","mimeType":"application/pdf","name":"notes.pdf"}
                }
            ])
        );
    }

    #[test]
    fn preview_batch_hides_delivery_text_but_keeps_attachment_metadata() {
        assert_eq!(
            normalize_bot_messages(
                json!([{"role":"bot","blocks":[
                    {"kind":"delivery"},
                    {"kind":"text","text":"Hidden"},
                    {"kind":"image","artifactId":"photo","mimeType":"image/png","name":"photo.png"}
                ]}]),
                labels(),
            )
            .unwrap(),
            json!([{
                "text":"Message",
                "attachment":{"kind":"image","artifactId":"photo","mimeType":"image/png","name":"photo.png"}
            }])
        );
    }

    #[test]
    fn preview_batch_returns_the_first_error_in_input_order() {
        assert_eq!(
            normalize_bot_messages(
                json!([
                    {"role":"bot","blocks":[]},
                    {"role":"bot","blocks":[null]}
                ]),
                labels(),
            )
            .unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'kind')"
        );
    }
}
