//! Test-only line protocol for the cross-language proof.
//!
//! One JSON request per stdin line, one JSON response per stdout line. This binary
//! exists only for `packages/db/scripts/content-crypto-cross.test.mjs`; it is not a
//! product boundary and must never be imported or spawned by `rust/app`.

use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use content_crypto::{
    ContentCryptoError, ContentLocation, DataKey, WrappedKey, decrypt_text, encrypt_text,
    unwrap_key, wrap_key,
};

const KEY_BYTES: usize = 32;
const KEY_FORMAT: &str = "Key must be 64 hex characters";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    EncryptText {
        key: CliKey,
        location: CliLocation,
        plaintext: String,
    },
    DecryptText {
        key: CliKey,
        location: CliLocation,
        value: String,
    },
    WrapKey {
        master_key_id: String,
        master_key: String,
        data_key: String,
        space_id: String,
        version: u32,
    },
    UnwrapKey {
        master_key: String,
        wrapped: CliWrapped,
        space_id: String,
        version: u32,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CliKey {
    id: String,
    space_id: String,
    version: u32,
    key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CliLocation {
    table: String,
    column: String,
    row_id: String,
    owner: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CliWrapped {
    master_key_id: String,
    wrapped_key: String,
}

#[derive(Serialize)]
struct Response {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<CliError>,
}

#[derive(Serialize)]
struct CliError {
    name: String,
    message: String,
}

impl Response {
    fn ok(result: Value) -> Self {
        Self {
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    fn error(name: &str, message: String) -> Self {
        Self {
            ok: false,
            result: None,
            error: Some(CliError {
                name: name.to_string(),
                message,
            }),
        }
    }

    fn from_result(result: Result<Value, ContentCryptoError>) -> Self {
        match result {
            Ok(value) => Self::ok(value),
            Err(error) => Self::error(error.name(), error.to_string()),
        }
    }
}

fn decode_key(value: &str) -> Result<[u8; KEY_BYTES], String> {
    let bytes = hex::decode(value).map_err(|_| KEY_FORMAT.to_string())?;
    if bytes.len() != KEY_BYTES {
        return Err(KEY_FORMAT.to_string());
    }
    let mut key = [0u8; KEY_BYTES];
    key.copy_from_slice(&bytes);
    Ok(key)
}

fn data_key(cli: CliKey) -> Result<DataKey, String> {
    Ok(DataKey {
        id: cli.id,
        space_id: cli.space_id,
        version: cli.version,
        key: decode_key(&cli.key)?,
    })
}

fn location(cli: CliLocation) -> ContentLocation {
    ContentLocation {
        table: cli.table,
        column: cli.column,
        row_id: cli.row_id,
        owner: cli.owner,
    }
}

fn handle(request: Request) -> Response {
    match request {
        Request::EncryptText {
            key,
            location: place,
            plaintext,
        } => {
            let key = match data_key(key) {
                Ok(key) => key,
                Err(message) => return Response::error("Error", message),
            };
            Response::from_result(
                encrypt_text(&key, &location(place), &plaintext).map(Value::String),
            )
        }
        Request::DecryptText {
            key,
            location: place,
            value,
        } => {
            let key = match data_key(key) {
                Ok(key) => key,
                Err(message) => return Response::error("Error", message),
            };
            Response::from_result(decrypt_text(&key, &location(place), &value).map(Value::String))
        }
        Request::WrapKey {
            master_key_id,
            master_key,
            data_key: raw_data_key,
            space_id,
            version,
        } => {
            let master = match decode_key(&master_key) {
                Ok(key) => key,
                Err(message) => return Response::error("Error", message),
            };
            let data = match decode_key(&raw_data_key) {
                Ok(key) => key,
                Err(message) => return Response::error("Error", message),
            };
            Response::from_result(
                wrap_key(&master_key_id, &master, &data, &space_id, version).map(|wrapped| {
                    json!({
                        "masterKeyId": wrapped.master_key_id,
                        "wrappedKey": wrapped.wrapped_key,
                    })
                }),
            )
        }
        Request::UnwrapKey {
            master_key,
            wrapped,
            space_id,
            version,
        } => {
            let master = match decode_key(&master_key) {
                Ok(key) => key,
                Err(message) => return Response::error("Error", message),
            };
            let wrapped = WrappedKey {
                master_key_id: wrapped.master_key_id,
                wrapped_key: wrapped.wrapped_key,
            };
            Response::from_result(
                unwrap_key(&master, &wrapped, &space_id, version)
                    .map(|key| json!(hex::encode(key))),
            )
        }
    }
}

/// Reads requests until stdin closes and writes one response line for each.
pub fn run() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut stdout = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => return,
        };
        if line.trim().is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<Request>(&line) {
            Ok(request) => handle(request),
            // Do not echo the request: it may hold synthetic key material.
            Err(_) => Response::error("Error", "Request is not valid JSON".to_string()),
        };
        let encoded = match serde_json::to_string(&response) {
            Ok(encoded) => encoded,
            Err(_) => return,
        };
        if writeln!(stdout, "{encoded}").is_err() {
            return;
        }
        if stdout.flush().is_err() {
            return;
        }
    }
}
