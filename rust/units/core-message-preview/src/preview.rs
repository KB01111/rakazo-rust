//! Preview classification, excerpting, and attachment selection.

#![forbid(unsafe_code)]

use serde_json::{Value, json};

use crate::port::markdown::plain_text_from_markdown;
use crate::port::text::trim_units;

const MAX_QUOTABLE_SOURCE_LENGTH: usize = 100_000;

/// Port of `previewMessageText` (`packages/core/src/messages/preview-message-text.ts:45`).
pub(crate) fn preview_message_text(message: Value, labels: Value) -> Result<Value, String> {
    preview_message_text_ref(&message, &labels)
}

pub(crate) fn preview_message_text_ref(message: &Value, labels: &Value) -> Result<Value, String> {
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

pub(crate) fn reply_attachment(blocks: &[Value]) -> Result<Value, String> {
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

pub(crate) fn compact_reply_excerpt(units: &[u16]) -> Vec<u16> {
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

pub(crate) fn split_lines(units: &[u16]) -> Vec<Vec<u16>> {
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

pub(crate) fn property<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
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

pub(crate) fn property_value(value: &Value, key: &str) -> Result<Value, String> {
    property(value, key).map(clone_or_undefined)
}

pub(crate) fn array_property<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], String> {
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

pub(crate) fn clone_or_undefined(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or_else(undefined)
}

pub(crate) fn undefined() -> Value {
    json!({"$undefined":true})
}

pub(crate) fn is_undefined(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == 1 && object.get("$undefined") == Some(&Value::Bool(true))
    })
}

pub(crate) fn truthy(value: Value) -> bool {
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

pub(crate) fn js_string_units(value: &Value) -> Option<Vec<u16>> {
    crate::js::string_units(value)
}

pub(crate) fn js_to_units(value: Value) -> Vec<u16> {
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
