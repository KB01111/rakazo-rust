//! JS bindings for `packages/core/src/messages/preview-message-bridge.ts`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use wasm_bindgen::prelude::*;

pub mod js;
pub mod port;
pub mod wire;

#[allow(unused_imports)]
use serde_json::Value;
pub mod utf16;

/// `plainTextFromMarkdown`.
fn plain_text_from_markdown_inner(markdown: String, options: String) -> Result<String, String> {
    let markdown = crate::js::from_json(&markdown)?;
    let options = crate::js::from_json(&options)?;
    let out = port::plain_text_from_markdown(markdown, options)?;
    crate::js::to_json(&out)
}

#[wasm_bindgen(js_name = "plainTextFromMarkdown")]
pub fn plain_text_from_markdown(markdown: String, options: String) -> Result<String, JsError> {
    plain_text_from_markdown_inner(markdown, options).map_err(|e| JsError::new(&e))
}

/// `previewMessageText`.
fn preview_message_text_inner(message: String, labels: String) -> Result<String, String> {
    let message = crate::js::from_json(&message)?;
    let labels = crate::js::from_json(&labels)?;
    let out = port::preview_message_text(message, labels)?;
    crate::js::to_json(&out)
}

#[wasm_bindgen(js_name = "previewMessageText")]
pub fn preview_message_text(message: String, labels: String) -> Result<String, JsError> {
    preview_message_text_inner(message, labels).map_err(|e| JsError::new(&e))
}

/// `normalizeBotMessages`.
fn normalize_bot_messages_inner(messages: String, labels: String) -> Result<String, String> {
    let messages = crate::js::from_json(&messages)?;
    let labels = crate::js::from_json(&labels)?;
    let out = port::normalize_bot_messages(messages, labels)?;
    crate::js::to_json(&out)
}

#[wasm_bindgen(js_name = "normalizeBotMessages")]
pub fn normalize_bot_messages(messages: String, labels: String) -> Result<String, JsError> {
    normalize_bot_messages_inner(messages, labels).map_err(|e| JsError::new(&e))
}

// ---- the binary wire ------------------------------------------------------------------------

thread_local! {
    static WIRE_IN: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static WIRE_OUT: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// This module's memory, where `index.cjs` reads and writes the wire buffers.
#[wasm_bindgen(js_name = "rustAnythingWireMemory")]
pub fn rust_anything_wire_memory() -> JsValue {
    wasm_bindgen::memory()
}

/// The address of an argument buffer of `len` bytes.
#[wasm_bindgen(js_name = "rustAnythingWireIn")]
pub fn rust_anything_wire_in(len: u32) -> u32 {
    WIRE_IN.with(|b| {
        let mut b = b.borrow_mut();
        b.resize(len as usize, 0);
        b.as_mut_ptr() as usize as u32
    })
}

/// The address of the last result.
#[wasm_bindgen(js_name = "rustAnythingWireOut")]
pub fn rust_anything_wire_out() -> u32 {
    WIRE_OUT.with(|b| b.borrow().as_ptr() as usize as u32)
}

/// Reads `len` argument bytes, runs `f`, and keeps its result for `rustAnythingWireOut`.
fn wire_io(
    len: u32,
    f: impl FnOnce(&mut wire::Reader, &mut wire::Writer) -> Result<(), String>,
) -> Result<u32, JsError> {
    let input = WIRE_IN.with(|b| std::mem::take(&mut *b.borrow_mut()));
    let mut w = wire::Writer::default();
    let result = f(
        &mut wire::Reader::new(&input[..(len as usize).min(input.len())]),
        &mut w,
    );
    WIRE_IN.with(|b| *b.borrow_mut() = input);
    match result {
        // A result of another shape than the TS type: JS runs the call through JSON.
        Err(e) if e.starts_with(wire::MISMATCH) => return Ok(u32::MAX),
        other => other.map_err(|e| JsError::new(&e))?,
    }
    let n = w.0.len();
    WIRE_OUT.with(|b| *b.borrow_mut() = w.0);
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

static S_PLAIN_TEXT_FROM_MARKDOWN_0: wire::Schema = wire::Schema::Dyn;
static S_PLAIN_TEXT_FROM_MARKDOWN_1: wire::Schema = wire::Schema::Dyn;
static S_PLAIN_TEXT_FROM_MARKDOWN_OUT: wire::Schema = wire::Schema::Str16;

/// `plainTextFromMarkdown` over the binary wire.
#[wasm_bindgen(js_name = "plainTextFromMarkdownWire")]
pub fn plain_text_from_markdown_wire(len: u32) -> Result<u32, JsError> {
    wire_io(len, |r, w| {
        let markdown: Value = wire::read_value(r, &S_PLAIN_TEXT_FROM_MARKDOWN_0)?;
        let options: Value = wire::read_value(r, &S_PLAIN_TEXT_FROM_MARKDOWN_1)?;
        let out = &port::plain_text_from_markdown(markdown, options)?;
        wire::write_value(w, out, &S_PLAIN_TEXT_FROM_MARKDOWN_OUT)?;
        Ok(())
    })
}

static S_PREVIEW_MESSAGE_TEXT_0: wire::Schema = wire::Schema::Dyn;
static S_PREVIEW_MESSAGE_TEXT_1: wire::Schema = wire::Schema::Dyn;
static S_PREVIEW_MESSAGE_TEXT_OUT: wire::Schema = wire::Schema::Str16;

/// `previewMessageText` over the binary wire.
#[wasm_bindgen(js_name = "previewMessageTextWire")]
pub fn preview_message_text_wire(len: u32) -> Result<u32, JsError> {
    wire_io(len, |r, w| {
        let message: Value = wire::read_value(r, &S_PREVIEW_MESSAGE_TEXT_0)?;
        let labels: Value = wire::read_value(r, &S_PREVIEW_MESSAGE_TEXT_1)?;
        let out = &port::preview_message_text(message, labels)?;
        wire::write_value(w, out, &S_PREVIEW_MESSAGE_TEXT_OUT)?;
        Ok(())
    })
}

static S_NORMALIZE_BOT_MESSAGES_0: wire::Schema = wire::Schema::Dyn;
static S_NORMALIZE_BOT_MESSAGES_1: wire::Schema = wire::Schema::Dyn;
static S_NORMALIZE_BOT_MESSAGES_OUT: wire::Schema = wire::Schema::List(&wire::Schema::Obj(&[
    ("text", wire::Schema::Str16),
    ("attachment", wire::Schema::Dyn),
]));

/// `normalizeBotMessages` over the binary wire.
#[wasm_bindgen(js_name = "normalizeBotMessagesWire")]
pub fn normalize_bot_messages_wire(len: u32) -> Result<u32, JsError> {
    wire_io(len, |r, w| {
        let messages: Value = wire::read_value(r, &S_NORMALIZE_BOT_MESSAGES_0)?;
        let labels: Value = wire::read_value(r, &S_NORMALIZE_BOT_MESSAGES_1)?;
        let out = &port::normalize_bot_messages(messages, labels)?;
        wire::write_value(w, out, &S_NORMALIZE_BOT_MESSAGES_OUT)?;
        Ok(())
    })
}
