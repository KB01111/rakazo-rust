//! The text-search projection, on JavaScript UTF-16 code units.
//!
//! `apps/api/src/content/search-message-rows.ts` runs three JavaScript primitives:
//! `matchesSearchQuery`, `snippetAroundMatch` and `extractLinksFromText`. All of them index
//! UTF-16 code units, so this module never uses Rust byte lengths. Lowercasing is Unicode
//! whole-string lowercasing, with final sigma decided across each well-formed segment.

#![forbid(unsafe_code)]

use std::collections::HashSet;

/// JavaScript `/\s/`, which is also what `String.prototype.trim` removes.
pub fn is_js_whitespace(unit: u16) -> bool {
    matches!(
        unit,
        0x0009 | 0x000A | 0x000B | 0x000C | 0x000D | 0x0020 | 0x00A0 | 0x1680 | 0x2000
            ..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF
    )
}

/// JavaScript `String.prototype.trim`, in UTF-16 code units.
pub fn trim(units: &[u16]) -> &[u16] {
    let mut start = 0;
    let mut end = units.len();
    while start < end && is_js_whitespace(units[start]) {
        start += 1;
    }
    while end > start && is_js_whitespace(units[end - 1]) {
        end -= 1;
    }
    &units[start..end]
}

/// The code point at `at`, or `None` for an unpaired surrogate.
fn code_point(units: &[u16], at: usize) -> Option<(char, usize)> {
    let first = *units.get(at)?;
    if (0xD800..=0xDBFF).contains(&first) {
        let second = *units.get(at + 1)?;
        if !(0xDC00..=0xDFFF).contains(&second) {
            return None;
        }
        let code = 0x10000 + (((first as u32 - 0xD800) << 10) | (second as u32 - 0xDC00));
        return char::from_u32(code).map(|c| (c, 2));
    }
    if (0xDC00..=0xDFFF).contains(&first) {
        return None;
    }
    char::from_u32(first as u32).map(|c| (c, 1))
}

/// JavaScript `String.prototype.toLowerCase`.
///
/// A lone surrogate is neither cased nor case-ignorable, so it ends both final-sigma contexts;
/// lowercasing each well-formed segment separately therefore matches JavaScript exactly.
pub fn lowercase(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len() + 4);
    let mut segment = String::new();
    let flush = |segment: &mut String, out: &mut Vec<u16>| {
        if !segment.is_empty() {
            out.extend(segment.to_lowercase().encode_utf16());
            segment.clear();
        }
    };
    let mut at = 0;
    while at < units.len() {
        match code_point(units, at) {
            Some((character, len)) => {
                segment.push(character);
                at += len;
            }
            None => {
                flush(&mut segment, &mut out);
                out.push(units[at]);
                at += 1;
            }
        }
    }
    flush(&mut segment, &mut out);
    out
}

/// `query.trim().toLowerCase()`, computed once.
pub fn prepare_query(query: &[u16]) -> Vec<u16> {
    lowercase(trim(query))
}

/// `matchesSearchQuery`: whole-string lowercase contains, in UTF-16 code units.
pub fn matches(query: &[u16], text: &[u16]) -> bool {
    !query.is_empty() && crate::utf16::index_of(&lowercase(text), query, 0).is_some()
}

/// JavaScript `text.charCodeAt(offset)` with a surrogate pair cut moved one unit left.
fn text_boundary(text: &[u16], offset: usize) -> usize {
    let before = offset.checked_sub(1).and_then(|i| text.get(i)).copied();
    let after = text.get(offset).copied();
    match (before, after) {
        (Some(before), Some(after))
            if (0xD800..=0xDBFF).contains(&before) && (0xDC00..=0xDFFF).contains(&after) =>
        {
            offset - 1
        }
        _ => offset,
    }
}

fn truncate(text: &[u16], max: usize) -> Vec<u16> {
    if text.len() <= max {
        return text.to_vec();
    }
    text[..text_boundary(text, max)].to_vec()
}

fn word_start(text: &[u16], start: usize, matched: usize) -> usize {
    let after_start = text.get(start).is_some_and(|unit| is_js_whitespace(*unit));
    let before_start = start > 0
        && text
            .get(start - 1)
            .is_some_and(|unit| is_js_whitespace(*unit));
    if start == 0 || before_start || after_start {
        return start;
    }
    let end = (start + 15).min(matched).min(text.len());
    match text[start..end]
        .iter()
        .position(|unit| is_js_whitespace(*unit))
    {
        Some(position) => start + position + 1,
        None => start,
    }
}

/// Map an offset in the lowercase string back to the original, skipping lowercase expansions.
fn original_offset(text: &[u16], lowercase_len: usize, index: usize) -> usize {
    if lowercase_len == text.len() {
        return index;
    }
    let mut lower_offset = 0;
    let mut original_offset = 0;
    let mut at = 0;
    while at < text.len() {
        let (len, lowered) = match code_point(text, at) {
            Some((character, len)) => (
                len,
                character.to_lowercase().map(char::len_utf16).sum::<usize>(),
            ),
            None => (1, 1),
        };
        if lower_offset + lowered > index {
            break;
        }
        lower_offset += lowered;
        original_offset += len;
        at += len;
    }
    original_offset
}

/// `snippetAroundMatch(text, query, 120)`, with the prepared lowercase query.
pub fn snippet(text: &[u16], query: &[u16]) -> Vec<u16> {
    if query.is_empty() {
        return truncate(text, 120);
    }
    let lower = lowercase(text);
    let Some(found) = crate::utf16::index_of(&lower, query, 0) else {
        return truncate(text, 120);
    };
    let original = original_offset(text, lower.len(), found);
    let start = word_start(
        text,
        text_boundary(text, original.saturating_sub(40)),
        original,
    );
    let end = text_boundary(text, (start + 120).min(text.len()));
    let mut out = Vec::with_capacity(end - start + 2);
    if start > 0 {
        out.push(0x2026);
    }
    out.extend_from_slice(&text[start..end]);
    if end < text.len() {
        out.push(0x2026);
    }
    out
}

fn is_url_terminator(unit: u16, first: bool) -> bool {
    is_js_whitespace(unit)
        || matches!(
            unit,
            0x003C // <
                | 0x003E // >
                | 0x0022 // "
                | 0x0027 // '
                | 0x0060 // `
                | 0x3001 // 、
                | 0x3002 // 。
                | 0x2018 // ‘
                | 0x201C // “
                | 0x201D // ”
                | 0x00AB // «
                | 0x00BB // »
                | 0xFF08 // （
                | 0xFF09 // ）
                | 0xFF01 // ！
                | 0xFF0C // ，
                | 0xFF1A // ：
                | 0xFF1B // ；
                | 0xFF1F // ？
        )
        || (0x3008..=0x3011).contains(&unit) // 〈 through 】
        || (first && unit == 0x005D) // ] only ends the first character class
}

fn equals_ascii_case_insensitive(unit: u16, byte: u8) -> bool {
    let byte = u16::from(byte);
    unit == byte || (u16::from(b'A')..=u16::from(b'Z')).contains(&unit) && unit + 0x20 == byte
}

/// The index just past `http://` or `https://` at `at`, case-insensitive ASCII.
fn scheme_end(units: &[u16], at: usize) -> Option<usize> {
    for (offset, byte) in b"http".iter().enumerate() {
        if !equals_ascii_case_insensitive(*units.get(at + offset)?, *byte) {
            return None;
        }
    }
    let mut end = at + 4;
    if units
        .get(end)
        .is_some_and(|unit| equals_ascii_case_insensitive(*unit, b's'))
    {
        end += 1;
    }
    for (offset, byte) in b"://".iter().enumerate() {
        if !equals_ascii_case_insensitive(*units.get(end + offset)?, *byte) {
            return None;
        }
    }
    Some(end + 3)
}

/// A URL match start at `at`: the scheme plus one character the first class allows.
fn is_url_start(units: &[u16], at: usize) -> bool {
    scheme_end(units, at).is_some_and(|body| {
        units
            .get(body)
            .is_some_and(|unit| !is_url_terminator(*unit, true))
    })
}

/// The next non-overlapping `URL_PATTERN` match: `(start, limit)`.
fn next_url_match(units: &[u16], from: usize) -> Option<(usize, usize)> {
    let mut at = from;
    while at < units.len() {
        if is_url_start(units, at) {
            let body = scheme_end(units, at)?;
            let mut end = body + 1;
            while end < units.len() && !is_url_terminator(units[end], false) {
                end += 1;
            }
            return Some((at, end));
        }
        at += 1;
    }
    None
}

fn next_url_start(units: &[u16], from: usize) -> Option<usize> {
    (from..units.len()).find(|at| is_url_start(units, *at))
}

fn link_end(text: &[u16], start: usize, limit: usize) -> usize {
    let mut parentheses = 0i32;
    let mut brackets = 0i32;
    let mut at = start;
    while at < limit {
        match text[at] {
            0x0028 => parentheses += 1,
            0x0029 => {
                parentheses -= 1;
                if parentheses < 0 {
                    return at;
                }
            }
            0x005B => brackets += 1,
            0x005D => {
                brackets -= 1;
                if brackets < 0 {
                    return at;
                }
            }
            _ => {}
        }
        at += 1;
    }
    limit
}

fn is_scheme_only(units: &[u16]) -> bool {
    let Some(body) = scheme_end(units, 0) else {
        return false;
    };
    body == units.len()
}

fn link_url(text: &[u16], start: usize, end: usize) -> Option<Vec<u16>> {
    let mut url = text[start..end].to_vec();
    while url
        .last()
        .is_some_and(|unit| matches!(unit, 0x002E | 0x002C | 0x003B | 0x003A | 0x0021 | 0x003F))
    {
        url.pop();
    }
    if start > 0 && text.get(start - 1) == Some(&0x2018) && url.last() == Some(&0x2019) {
        url.pop();
    }
    let before_opener = start.checked_sub(3).and_then(|at| text.get(at)).copied();
    let opens = {
        let at = start.saturating_sub(2);
        text.get(at..at + 2) == Some(&[0x002A, 0x002A])
    };
    let ends = url.len() >= 2 && url[url.len() - 2..] == [0x002A, 0x002A];
    let escapes = url.len() >= 3 && url[url.len() - 3] == 0x005C;
    let inside_code = before_opener == Some(0x0060) && end < text.len() && text[end] == 0x0060;
    let bold = ends
        && opens
        && before_opener != Some(0x002A)
        && before_opener != Some(0x005C)
        && !escapes
        && !inside_code;
    if !bold {
        return Some(url);
    }
    url.truncate(url.len() - 2);
    if is_scheme_only(&url) {
        return None;
    }
    Some(url)
}

/// `extractLinksFromText`, with first-occurrence deduplication in input order.
pub fn extract_links(text: &[u16]) -> Vec<Vec<u16>> {
    let mut links = Vec::new();
    let mut seen = HashSet::new();
    let mut from = 0;
    while let Some((start, limit)) = next_url_match(text, from) {
        let mut at = start;
        while at < limit {
            let end = link_end(text, at, limit);
            if let Some(url) = link_url(text, at, end)
                && seen.insert(url.clone())
            {
                links.push(url);
            }
            match next_url_start(text, end) {
                Some(next) if next < limit => at = next,
                _ => break,
            }
        }
        from = limit;
    }
    links
}

pub enum Candidate {
    Message { snippet: Vec<u16> },
    Link { url: Vec<u16>, snippet: Vec<u16> },
}

pub struct RowProjection {
    pub candidates: Vec<Candidate>,
    pub needs_serialized_fallback: bool,
}

/// Project one row of text blocks with an already prepared lowercase query.
pub fn project_row(query: &[u16], texts: &[Vec<u16>]) -> RowProjection {
    let mut candidates = Vec::new();
    let mut message_hit = false;
    for text in texts {
        if matches(query, text) {
            candidates.push(Candidate::Message {
                snippet: snippet(text, query),
            });
            message_hit = true;
        }
        for url in extract_links(text) {
            if !query.is_empty() && crate::utf16::index_of(&lowercase(&url), query, 0).is_some() {
                candidates.push(Candidate::Link {
                    url,
                    snippet: snippet(text, query),
                });
            }
        }
    }
    RowProjection {
        candidates,
        needs_serialized_fallback: !message_hit,
    }
}

pub fn project_all(query: &[u16], rows: &[Vec<Vec<u16>>]) -> Vec<RowProjection> {
    rows.iter().map(|texts| project_row(query, texts)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn text(units: &[u16]) -> String {
        String::from_utf16_lossy(units)
    }

    fn links(input: &str) -> Vec<String> {
        extract_links(&units(input))
            .iter()
            .map(|link| text(link))
            .collect()
    }

    #[test]
    fn trims_and_matches_whole_string_lowercase() {
        assert_eq!(prepare_query(&units(" \u{FEFF}REPORT\t")), units("report"));
        assert!(matches(&units("i\u{307}stanbul"), &units("İSTANBUL")));
        assert!(matches(&units("σίσυφος"), &units("ΣΊΣΥΦΟΣ")));
        assert!(!matches(&[], &units("anything")));
    }

    #[test]
    fn keeps_snippet_offsets_on_utf16_code_units() {
        let leading = units(&format!("ab{} report", "😀".repeat(20)));
        let expected = units(&format!("…{} report", "😀".repeat(20)));
        assert_eq!(snippet(&leading, &units("report")), expected);

        let trailing = units(&format!("report {}😀rest", "a".repeat(112)));
        let expected = units(&format!("report {}…", "a".repeat(112)));
        assert_eq!(snippet(&trailing, &units("report")), expected);
    }

    #[test]
    fn maps_a_lowercase_expansion_back_to_the_original_offset() {
        assert_eq!(
            snippet(&units("İstanbul quarterly"), &units("stanbul")),
            units("İstanbul quarterly")
        );
    }

    #[test]
    fn extracts_the_recorded_link_forms() {
        for (input, expected) in [
            ("**https://example.test/a**", vec!["https://example.test/a"]),
            (
                "\\*https://example.test/b\\*",
                vec!["https://example.test/b\\*"],
            ),
            ("`https://example.test/c`", vec!["https://example.test/c"]),
            (
                "http://[2001:db8::1]/path",
                vec!["http://[2001:db8::1]/path"],
            ),
            (
                "https://example.test/a_(b)",
                vec!["https://example.test/a_(b)"],
            ),
            (
                "https://example.test/a_[b]",
                vec!["https://example.test/a_[b]"],
            ),
            ("https://example.test/a。b", vec!["https://example.test/a"]),
            (
                "O’Connor https://example.test/O’Connor",
                vec!["https://example.test/O’Connor"],
            ),
            ("‘https://example.test/x’", vec!["https://example.test/x"]),
            (
                "see https://one.test and https://two.test.",
                vec!["https://one.test", "https://two.test"],
            ),
        ] {
            assert_eq!(links(input), expected, "{input}");
        }
    }

    #[test]
    fn splits_adjacent_links_like_the_typescript_loop() {
        assert_eq!(
            links("https://a.test/)http://b.test/x"),
            vec!["https://a.test/", "http://b.test/x"]
        );
        assert_eq!(
            links("https://a.test/xhttps://b.test/y"),
            vec!["https://a.test/xhttps://b.test/y"]
        );
    }

    #[test]
    fn needs_the_fallback_only_when_no_text_block_matches() {
        let rows = vec![vec![units("https://example.test/ΟΣ'x")]];
        let projections = project_all(&units("ς"), &rows);
        assert!(projections[0].needs_serialized_fallback);
        assert!(matches!(
            projections[0].candidates.as_slice(),
            [Candidate::Link { .. }]
        ));
    }
}
