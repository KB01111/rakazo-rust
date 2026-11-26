//! The Rust port of `packages/core/src/messages/preview-message-text.ts`.
//!
//! The Markdown preview is deliberately a small heuristic pipeline, not a CommonMark parser.
//! JavaScript strings cross as UTF-16 values; lone surrogates use a reversible escape so Rust's
//! Unicode scalar strings do not change observable output.

#![forbid(unsafe_code)]

use serde_json::Value;

#[path = "batch.rs"]
mod batch;
#[path = "entities.rs"]
mod entities;
#[path = "markdown.rs"]
mod markdown;
#[path = "preview.rs"]
mod preview;
#[path = "text.rs"]
mod text;

/// Port of `plainTextFromMarkdown` (`packages/core/src/messages/preview-message-text.ts:5`).
pub fn plain_text_from_markdown(markdown: Value, options: Value) -> Result<Value, String> {
    markdown::plain_text_from_markdown(markdown, options)
}

/// Port of `previewMessageText` (`packages/core/src/messages/preview-message-text.ts:45`).
pub fn preview_message_text(message: Value, labels: Value) -> Result<Value, String> {
    preview::preview_message_text(message, labels)
}

/// Port of `normalizeBotMessages` (`packages/core/src/messages/preview-message-text.ts:81`).
pub fn normalize_bot_messages(messages: Value, labels: Value) -> Result<Value, String> {
    batch::normalize_bot_messages(messages, labels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn plain_markdown_keeps_an_empty_emphasis_line_between_text() {
        assert_eq!(
            plain_text_from_markdown(json!("before\n** **\nafter"), crate::js::undefined())
                .unwrap(),
            json!("before ** ** after")
        );
    }

    #[test]
    fn plain_markdown_coerces_max_source_like_javascript() {
        for (max_source, expected) in [
            (json!(null), ""),
            (json!(true), "a"),
            (json!(false), ""),
            (json!("2"), "ab"),
            (json!("0x3"), "abc"),
            (json!("0b10"), "ab"),
            (json!("0o3"), "abc"),
            (json!(" 2 "), "ab"),
            (json!("NaN"), ""),
            (json!("Infinity"), "abcdef"),
            (json!("nope"), ""),
        ] {
            assert_eq!(
                plain_text_from_markdown(json!("abcdef"), json!({ "maxSource": max_source }))
                    .unwrap(),
                json!(expected),
                "{max_source:?}"
            );
        }
    }

    #[test]
    fn plain_markdown_preserves_lone_surrogates_after_pua_capacity_is_exhausted() {
        let units = [0xe100u16, 0xe900, 0xf100, 0xd800, 97];
        assert_eq!(
            plain_text_from_markdown(
                json!({ "$utf16": units }),
                json!({ "maxSource": { "$num": "Infinity" } }),
            )
            .unwrap(),
            json!({ "$utf16": units })
        );
    }

    #[test]
    fn plain_markdown_classifies_underscore_flanking_after_decoding_escapes() {
        for (units, expected) in [
            (vec![0xd800, 95, 97, 95], json!({ "$utf16": [0xd800, 97] })),
            (vec![0xdc00, 95, 97, 95], json!({ "$utf16": [0xdc00, 97] })),
            (vec![0xdbff, 0xdfff, 95, 97, 95], json!("\u{10ffff}a")),
            (
                vec![120, 0xd800, 95, 97, 95],
                json!({ "$utf16": [120, 0xd800, 97] }),
            ),
        ] {
            assert_eq!(
                plain_text_from_markdown(json!({ "$utf16": units }), crate::js::undefined())
                    .unwrap(),
                expected
            );
        }
    }

    #[test]
    fn plain_markdown_preserves_a_numeric_entity_escape_character() {
        assert_eq!(
            plain_text_from_markdown(json!("&#x10ffff;"), crate::js::undefined()).unwrap(),
            json!("\u{10ffff}")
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
