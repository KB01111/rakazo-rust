//! The Rust port of `apps/api/src/content/search-message-rows.ts`.
//!
//! The projection only matches already-decrypted text and builds candidates. Database reads,
//! authorization, decryption and `SearchHit` construction stay in TypeScript. JavaScript strings
//! are UTF-16 code units; `{"$utf16": [...]}` markers carry the ones JSON cannot.

#![forbid(unsafe_code)]

#[path = "search.rs"]
mod search;

use serde_json::{Map, Value};

/// A row text received from JavaScript, either a JSON string, a UTF-16 marker or one code point
/// of a row that was itself a string.
enum TextInput<'a> {
    Json(&'a Value),
    Units(Vec<u16>),
}

impl TextInput<'_> {
    fn units(&self) -> Option<Vec<u16>> {
        match self {
            TextInput::Json(value) => crate::js::string_units(value),
            TextInput::Units(units) => Some(units.clone()),
        }
    }
}

fn rows_error(value: &Value) -> String {
    if value.is_null() {
        "TypeError: Cannot read properties of null (reading 'map')".into()
    } else if crate::js::is_undefined(value) {
        "TypeError: Cannot read properties of undefined (reading 'map')".into()
    } else {
        "TypeError: rows.map is not a function".into()
    }
}

fn query_units(value: &Value) -> Result<Vec<u16>, String> {
    if let Some(units) = crate::js::string_units(value) {
        return Ok(units);
    }
    Err(if value.is_null() {
        "TypeError: Cannot read properties of null (reading 'trim')".into()
    } else if crate::js::is_undefined(value) {
        "TypeError: Cannot read properties of undefined (reading 'trim')".into()
    } else {
        "TypeError: query.trim is not a function".into()
    })
}

fn match_all_error(input: &TextInput<'_>) -> String {
    match input {
        TextInput::Json(Value::Null) => {
            "TypeError: Cannot read properties of null (reading 'matchAll')".into()
        }
        TextInput::Json(value) if crate::js::is_undefined(value) => {
            "TypeError: Cannot read properties of undefined (reading 'matchAll')".into()
        }
        _ => {
            "TypeError: text.matchAll is not a function or its return value is not iterable".into()
        }
    }
}

/// Whether the value is `null` or `undefined`: `field?.toLowerCase()` short-circuits on these, so
/// matching does not throw and `extractLinksFromText` throws the property access.
fn is_nullish(input: &TextInput<'_>) -> bool {
    match input {
        TextInput::Json(Value::Null) => true,
        TextInput::Json(value) => crate::js::is_undefined(value),
        TextInput::Units(_) => false,
    }
}

/// `for (const text of texts)`: arrays yield their items, strings their code points.
fn row_texts(row: &Value) -> Result<Vec<TextInput<'_>>, String> {
    match row {
        Value::Array(items) => Ok(items.iter().map(TextInput::Json).collect()),
        Value::String(row) => Ok(row
            .chars()
            .map(|character| {
                let mut buffer = [0u16; 2];
                let len = character.len_utf16();
                character.encode_utf16(&mut buffer);
                TextInput::Units(buffer[..len].to_vec())
            })
            .collect()),
        _ => Err("TypeError: texts is not iterable".into()),
    }
}

fn candidate_value(candidate: search::Candidate) -> Value {
    let mut object = Map::new();
    match candidate {
        search::Candidate::Message { snippet } => {
            object.insert("kind".into(), Value::String("message".into()));
            object.insert("snippet".into(), crate::js::utf16_string(&snippet));
        }
        search::Candidate::Link { url, snippet } => {
            object.insert("kind".into(), Value::String("link".into()));
            object.insert("url".into(), crate::js::utf16_string(&url));
            object.insert("snippet".into(), crate::js::utf16_string(&snippet));
        }
    }
    Value::Object(object)
}

/// Port of `searchMessageTextRows` (`apps/api/src/content/search-message-rows.ts`).
///
/// Types are checked in the order the TypeScript runs: `rows.map`, then per text
/// `query.trim().toLowerCase()`, the field lowercase and `extractLinksFromText`.
pub fn search_message_text_rows(query: Value, rows: Value) -> Result<Value, String> {
    let rows = match rows {
        Value::Array(rows) => rows,
        other => return Err(rows_error(&other)),
    };
    let mut prepared_query: Option<Vec<u16>> = None;
    let mut rows_units: Vec<Vec<Vec<u16>>> = Vec::with_capacity(rows.len());
    for row in &rows {
        let texts = row_texts(row)?;
        let mut texts_units = Vec::with_capacity(texts.len());
        for input in texts {
            if prepared_query.is_none() {
                prepared_query = Some(search::prepare_query(&query_units(&query)?));
            }
            let query = prepared_query.as_deref().unwrap_or(&[]);
            match input.units() {
                Some(units) => texts_units.push(units),
                None if is_nullish(&input) || query.is_empty() => {
                    return Err(match_all_error(&input));
                }
                None => {
                    return Err("TypeError: field?.toLowerCase is not a function".into());
                }
            }
        }
        rows_units.push(texts_units);
    }
    let query = prepared_query.unwrap_or_default();
    let projections = search::project_all(&query, &rows_units);
    let rows = projections
        .into_iter()
        .map(|projection| {
            let mut object = Map::new();
            object.insert(
                "candidates".into(),
                Value::Array(
                    projection
                        .candidates
                        .into_iter()
                        .map(candidate_value)
                        .collect(),
                ),
            );
            object.insert(
                "needsSerializedFallback".into(),
                Value::Bool(projection.needs_serialized_fallback),
            );
            Value::Object(object)
        })
        .collect();
    Ok(Value::Array(rows))
}

/// The caller-level typed fast path added for one compact call per database page.
pub mod typed_wire {
    use super::search;
    use search::Candidate;
    use wasm_bindgen::prelude::*;

    struct Reader<'a> {
        bytes: &'a [u8],
        at: usize,
    }

    impl<'a> Reader<'a> {
        fn take(&mut self, len: usize) -> Result<&'a [u8], String> {
            let end = self
                .at
                .checked_add(len)
                .ok_or_else(|| "TypeError: typed input ended early".to_string())?;
            if end > self.bytes.len() {
                return Err("TypeError: typed input ended early".into());
            }
            let taken = &self.bytes[self.at..end];
            self.at = end;
            Ok(taken)
        }

        fn count(&mut self) -> Result<usize, String> {
            let bytes = self.take(4)?;
            Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize)
        }

        /// A count whose items each need at least `minimum` bytes, so a huge count cannot
        /// allocate before the data that would back it.
        fn bounded_count(&mut self, minimum: usize) -> Result<usize, String> {
            let remaining = self.bytes.len() - self.at;
            let count = self.count()?;
            if minimum > 0 && count > remaining / minimum {
                return Err("TypeError: typed input ended early".into());
            }
            Ok(count)
        }

        fn units(&mut self) -> Result<Vec<u16>, String> {
            let count = self.count()?;
            let bytes = self.take(
                count
                    .checked_mul(2)
                    .ok_or_else(|| "TypeError: typed input ended early".to_string())?,
            )?;
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            if String::from_utf16(&units).is_err() {
                return Err("TypeError: typed input has an unpaired surrogate".into());
            }
            Ok(units)
        }
    }

    fn put_count(out: &mut Vec<u8>, count: usize) -> Result<(), String> {
        let count = u32::try_from(count)
            .map_err(|_| "TypeError: the typed result is too large".to_string())?;
        out.extend_from_slice(&count.to_le_bytes());
        Ok(())
    }

    fn put_units(out: &mut Vec<u8>, units: &[u16]) -> Result<(), String> {
        put_count(out, units.len())?;
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        Ok(())
    }

    fn run(input: &[u8]) -> Result<Vec<u8>, String> {
        let mut reader = Reader {
            bytes: input,
            at: 0,
        };
        let query = search::prepare_query(&reader.units()?);
        let row_count = reader.bounded_count(4)?;
        let mut rows = Vec::with_capacity(row_count);
        for _ in 0..row_count {
            let text_count = reader.bounded_count(4)?;
            let mut texts = Vec::with_capacity(text_count);
            for _ in 0..text_count {
                texts.push(reader.units()?);
            }
            rows.push(texts);
        }
        if reader.at != input.len() {
            return Err("TypeError: typed input has trailing bytes".into());
        }

        let projections = search::project_all(&query, &rows);
        let mut out = Vec::new();
        put_count(&mut out, projections.len())?;
        for projection in projections {
            put_count(&mut out, projection.candidates.len())?;
            for candidate in projection.candidates {
                match candidate {
                    Candidate::Message { snippet } => {
                        out.push(0);
                        put_units(&mut out, &snippet)?;
                    }
                    Candidate::Link { url, snippet } => {
                        out.push(1);
                        put_units(&mut out, &url)?;
                        put_units(&mut out, &snippet)?;
                    }
                }
            }
            out.push(u8::from(projection.needs_serialized_fallback));
        }
        Ok(out)
    }

    /// `searchMessageTextRowsTyped`: the compact binary call over UTF-16 units.
    #[wasm_bindgen(js_name = "searchMessageTextRowsTyped")]
    pub fn search_message_text_rows_typed(input: &[u8]) -> Result<Vec<u8>, JsError> {
        run(input).map_err(|error| JsError::new(&error))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn encode_query(text: &str) -> Vec<u8> {
            let units: Vec<u16> = text.encode_utf16().collect();
            let mut out = Vec::new();
            put_count(&mut out, units.len()).expect("count");
            for unit in units {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }

        #[test]
        fn round_trips_a_page_of_text() {
            let mut input = encode_query("report");
            put_count(&mut input, 1).expect("rows");
            put_count(&mut input, 1).expect("texts");
            input.extend_from_slice(&encode_query("the quarterly report"));
            let output = run(&input).expect("typed result");
            assert_eq!(output[0..4], 1u32.to_le_bytes());

            // A row header without its text count is truncated input.
            let mut short = encode_query("report");
            put_count(&mut short, 1).expect("rows");
            assert!(run(&short).is_err());
        }

        #[test]
        fn prepares_the_query_like_typescript() {
            let mut input = encode_query(" \u{feff}REPORT\t");
            put_count(&mut input, 1).expect("rows");
            put_count(&mut input, 1).expect("texts");
            input.extend_from_slice(&encode_query("report"));
            let output = run(&input).expect("typed result");
            assert_eq!(output[0..4], 1u32.to_le_bytes());
            assert_eq!(output[4..8], 1u32.to_le_bytes());
        }

        #[test]
        fn rejects_unpaired_surrogates_and_trailing_bytes() {
            let mut input = Vec::new();
            put_count(&mut input, 1).expect("count");
            input.extend_from_slice(&0xD800u16.to_le_bytes());
            assert!(run(&input).is_err());

            let mut input = encode_query("a");
            put_count(&mut input, 0).expect("rows");
            input.push(0);
            assert!(run(&input).is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn projects_a_message_row() {
        assert_eq!(
            search_message_text_rows(
                json!("report"),
                json!([["the quarterly report", "https://example.test/report"]]),
            )
            .expect("projection"),
            json!([{
                "candidates": [
                    {"kind": "message", "snippet": "the quarterly report"},
                    {"kind": "message", "snippet": "https://example.test/report"},
                    {"kind": "link", "url": "https://example.test/report", "snippet": "https://example.test/report"}
                ],
                "needsSerializedFallback": false
            }])
        );
    }

    #[test]
    fn keeps_the_fallback_flag_without_a_message_hit() {
        assert_eq!(
            search_message_text_rows(json!("report"), json!([[], [""]])).expect("projection"),
            json!([
                {"candidates": [], "needsSerializedFallback": true},
                {"candidates": [], "needsSerializedFallback": true}
            ])
        );
    }

    #[test]
    fn matches_the_typescript_argument_errors() {
        assert_eq!(
            search_message_text_rows(json!(null), json!(null)).unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'map')"
        );
        // No text is processed, so the query is never read.
        assert_eq!(
            search_message_text_rows(json!(null), json!([])).expect("empty rows"),
            json!([])
        );
        assert_eq!(
            search_message_text_rows(json!("report"), json!([null])).unwrap_err(),
            "TypeError: texts is not iterable"
        );
        assert_eq!(
            search_message_text_rows(json!(null), json!([["text"]])).unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'trim')"
        );
        assert_eq!(
            search_message_text_rows(json!(""), json!([[5]])).unwrap_err(),
            "TypeError: text.matchAll is not a function or its return value is not iterable"
        );
        assert_eq!(
            search_message_text_rows(json!(""), json!([[{}]])).unwrap_err(),
            "TypeError: text.matchAll is not a function or its return value is not iterable"
        );
        assert_eq!(
            search_message_text_rows(json!("report"), json!([[null]])).unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'matchAll')"
        );
        assert_eq!(
            search_message_text_rows(json!("report"), json!([[{"$undefined": true}]])).unwrap_err(),
            "TypeError: Cannot read properties of undefined (reading 'matchAll')"
        );
        assert_eq!(
            search_message_text_rows(json!("x"), json!([[5]])).unwrap_err(),
            "TypeError: field?.toLowerCase is not a function"
        );
        assert_eq!(
            search_message_text_rows(json!(""), json!([[null]])).unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'matchAll')"
        );
        assert_eq!(
            search_message_text_rows(json!(""), json!([[{"$undefined": true}]])).unwrap_err(),
            "TypeError: Cannot read properties of undefined (reading 'matchAll')"
        );
    }

    #[test]
    fn accepts_utf16_markers_and_returns_them_for_lone_surrogates() {
        assert_eq!(
            search_message_text_rows(
                json!({"$utf16": [0x68, 0x69]}),
                json!([[{"$utf16": [0x68, 0x69, 0xD800]}]])
            )
            .expect("projection"),
            json!([{
                "candidates": [{"kind": "message", "snippet": {"$utf16": [0x68, 0x69, 0xD800]}}],
                "needsSerializedFallback": false
            }])
        );
    }
}
