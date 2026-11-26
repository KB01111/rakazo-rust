//! JS bindings for `packages/contracts/src/text/`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use wasm_bindgen::prelude::*;

pub mod js;
pub mod port;
pub mod wire;

#[allow(unused_imports)]
use serde_json::Value;
pub mod utf16;

/// `httpUrl`.
fn http_url_inner(href: String) -> Result<String, String> {
    let out = port::http_url(href)?;
    crate::js::to_json(&out)
}

#[wasm_bindgen(js_name = "httpUrl")]
pub fn http_url(href: String) -> Result<String, JsError> {
    http_url_inner(href).map_err(|e| JsError::new(&e))
}

/// `linkLabel`.
fn link_label_inner(text: String, href: String) -> Result<String, String> {
    let out = port::link_label(text, href)?;
    Ok(out)
}

#[wasm_bindgen(js_name = "linkLabel")]
pub fn link_label(text: String, href: String) -> Result<String, JsError> {
    link_label_inner(text, href).map_err(|e| JsError::new(&e))
}

/// `droppedTableHtmlText`.
fn dropped_table_html_text_inner(html: String) -> Result<String, String> {
    let out = port::dropped_table_html_text(html)?;
    crate::js::to_json(&out)
}

#[wasm_bindgen(js_name = "droppedTableHtmlText")]
pub fn dropped_table_html_text(html: String) -> Result<String, JsError> {
    dropped_table_html_text_inner(html).map_err(|e| JsError::new(&e))
}

/// `decodeHtmlEntities`.
fn decode_html_entities_inner(value: String) -> Result<String, String> {
    let out = port::decode_html_entities(value)?;
    Ok(out)
}

#[wasm_bindgen(js_name = "decodeHtmlEntities")]
pub fn decode_html_entities(value: String) -> Result<String, JsError> {
    decode_html_entities_inner(value).map_err(|e| JsError::new(&e))
}

/// `trimEndChars`.
fn trim_end_chars_inner(text: String, chars: String) -> Result<String, String> {
    let out = port::trim_end_chars(text, chars)?;
    crate::js::to_json(&out)
}

#[wasm_bindgen(js_name = "trimEndChars")]
pub fn trim_end_chars(text: String, chars: String) -> Result<String, JsError> {
    trim_end_chars_inner(text, chars).map_err(|e| JsError::new(&e))
}

/// `trimStartChars`.
fn trim_start_chars_inner(text: String, chars: String) -> Result<String, String> {
    let out = port::trim_start_chars(text, chars)?;
    crate::js::to_json(&out)
}

#[wasm_bindgen(js_name = "trimStartChars")]
pub fn trim_start_chars(text: String, chars: String) -> Result<String, JsError> {
    trim_start_chars_inner(text, chars).map_err(|e| JsError::new(&e))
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

static S_HTTP_URL_OUT: wire::Schema = wire::Schema::Dyn;

/// `httpUrl` over the binary wire.
#[wasm_bindgen(js_name = "httpUrlWire")]
pub fn http_url_wire(len: u32) -> Result<u32, JsError> {
    wire_io(len, |r, w| {
        let href: String = r.string16()?;
        let out = &port::http_url(href)?;
        wire::write_value(w, out, &S_HTTP_URL_OUT)?;
        Ok(())
    })
}

static S_DROPPED_TABLE_HTML_TEXT_OUT: wire::Schema = wire::Schema::OptJs(&wire::Schema::Str16);

/// `droppedTableHtmlText` over the binary wire.
#[wasm_bindgen(js_name = "droppedTableHtmlTextWire")]
pub fn dropped_table_html_text_wire(len: u32) -> Result<u32, JsError> {
    wire_io(len, |r, w| {
        let html: String = r.string16()?;
        let out = &port::dropped_table_html_text(html)?;
        wire::write_value(w, out, &S_DROPPED_TABLE_HTML_TEXT_OUT)?;
        Ok(())
    })
}

static S_TRIM_END_CHARS_OUT: wire::Schema = wire::Schema::Str16;

/// `trimEndChars` over the binary wire.
#[wasm_bindgen(js_name = "trimEndCharsWire")]
pub fn trim_end_chars_wire(len: u32) -> Result<u32, JsError> {
    wire_io(len, |r, w| {
        let text: String = r.string16()?;
        let chars: String = r.string16()?;
        let out = &port::trim_end_chars(text, chars)?;
        wire::write_value(w, out, &S_TRIM_END_CHARS_OUT)?;
        Ok(())
    })
}

static S_TRIM_START_CHARS_OUT: wire::Schema = wire::Schema::Str16;

/// `trimStartChars` over the binary wire.
#[wasm_bindgen(js_name = "trimStartCharsWire")]
pub fn trim_start_chars_wire(len: u32) -> Result<u32, JsError> {
    wire_io(len, |r, w| {
        let text: String = r.string16()?;
        let chars: String = r.string16()?;
        let out = &port::trim_start_chars(text, chars)?;
        wire::write_value(w, out, &S_TRIM_START_CHARS_OUT)?;
        Ok(())
    })
}
