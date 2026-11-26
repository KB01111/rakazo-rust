//! The preview Markdown pipeline.

#![forbid(unsafe_code)]

use regex::{Captures, Regex};
use serde_json::Value;
use std::sync::OnceLock;

use crate::js::{is_undefined, string_units};
use crate::port::entities::decode_html_entities;
use crate::port::text::{
    collapse_js_whitespace, decode_units, encode_units, is_js_whitespace, max_source,
    normalize_newlines, number_at_most_length, trim_js_str, trim_start_units, truncate_units,
};

const PAYLOAD_MARK: char = '\u{e000}';
const MARK_TOKEN: &str = "\u{e000}0\u{e000}";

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
            empty_emphasis: compile(r"^\s*(?:\*\*[ \t]*\*\*|\*[ \t]+\*)\s*$")?,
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
pub(crate) fn plain_text_from_markdown(markdown: Value, options: Value) -> Result<Value, String> {
    let input = string_units(&markdown).ok_or_else(|| {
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
    let mut text = encode_units(&source);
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
    let units = collapse_js_whitespace(&decode_units(&text));
    Ok(crate::js::utf16_string(&units))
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
