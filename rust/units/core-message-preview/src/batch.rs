//! Ordered preview batches.

#![forbid(unsafe_code)]

use serde_json::{Map, Value};

use crate::js::is_undefined;
use crate::port::preview::{
    array_property, preview_message_text_ref, property_value, reply_attachment,
};

pub(crate) fn normalize_bot_messages(messages: Value, labels: Value) -> Result<Value, String> {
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
