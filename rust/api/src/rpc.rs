//! Shared behavior of the authenticated oRPC routes.
//!
//! The source-presets and availability routes answer with Node's exact envelopes, the global CORS
//! policy, `cache-control: no-store`, the optional build header, and every renewed cookie the
//! sidecar returned. A signed-in request over Node's RPC body ceiling is 413 only after the
//! sidecar verified the session, exactly as Node's middleware and body parser run in that order.
//! A sidecar outage is Node's Hono plain-text 503; a database outage inside the handler is the
//! oRPC JSON 503 with `Retry-After`, as Node's RPC route adds it after marking the outage.

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use serde::Serialize;
use serde_json::Value;

use crate::auth::{RETRY_AFTER_SECONDS, SERVER_BUILD_HEADER, SessionOutcome, SidecarReply};
use crate::config::WebOrigin;

pub const JSON: &str = "application/json";
pub const TEXT: &str = "text/plain; charset=UTF-8";
pub const UNAUTHORIZED_BODY: &str =
    r#"{"json":{"defined":false,"code":"UNAUTHORIZED","status":401,"message":"Unauthorized"}}"#;
pub const ORIGIN_REFUSED_BODY: &str = r#"{"error":"Request origin is not allowed."}"#;
pub const CLIENT_UPDATE_BODY: &str = r#"{"json":{"defined":false,"code":"CLIENT_UPDATE_REQUIRED","status":426,"message":"Update required"}}"#;
pub const SERVICE_UNAVAILABLE_BODY: &str = r#"{"json":{"defined":false,"code":"SERVICE_UNAVAILABLE","status":503,"message":"Service Unavailable"}}"#;
pub const SERVICE_UNAVAILABLE_TEXT_BODY: &[u8] = b"Service Unavailable";
pub const INTERNAL_SERVER_ERROR_BODY: &str = r#"{"json":{"defined":false,"code":"INTERNAL_SERVER_ERROR","status":500,"message":"Internal server error"}}"#;
pub const NOT_FOUND_BODY: &str =
    r#"{"json":{"defined":false,"code":"NOT_FOUND","status":404,"message":"Not Found"}}"#;
pub const SKILL_CONFLICT_BODY: &str = r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"A skill with that name already exists in one of these spaces."}}"#;
pub const SERVER_CONFLICT_BODY: &str = r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"An MCP server with that name already exists in one of these spaces."}}"#;
pub const MALFORMED_BODY: &str = r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Malformed request. Ensure the request body is properly formatted and the 'Content-Type' header is set correctly."}}"#;

pub fn json_response(status: StatusCode, body: &[u8]) -> Response {
    let mut response = Response::new(Body::from(body.to_vec()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON));
    response
}

/// Hono's `c.text` answer for a failure outside oRPC.
pub fn text_response(status: StatusCode, body: &[u8]) -> Response {
    let mut response = Response::new(Body::from(body.to_vec()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(TEXT));
    response
}

/// Node's RPC route marks a database outage and then adds `Retry-After` to the oRPC 503.
pub fn database_unavailable_response() -> Response {
    let mut response = json_response(
        StatusCode::SERVICE_UNAVAILABLE,
        SERVICE_UNAVAILABLE_BODY.as_bytes(),
    );
    response.headers_mut().insert(
        header::RETRY_AFTER,
        HeaderValue::from_static(RETRY_AFTER_SECONDS),
    );
    response
}

/// The 400 oRPC writes for a body it cannot parse.
pub fn malformed_response() -> Response {
    json_response(StatusCode::BAD_REQUEST, MALFORMED_BODY.as_bytes())
}

/// The sanitized 500 oRPC writes for an unexpected handler failure.
pub fn internal_error_response() -> Response {
    json_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        INTERNAL_SERVER_ERROR_BODY.as_bytes(),
    )
}

/// Node's answer for every sidecar outcome except a verified actor.
pub fn refusal(outcome: &SessionOutcome, reply: &SidecarReply) -> Response {
    match outcome {
        SessionOutcome::Anonymous => {
            json_response(StatusCode::UNAUTHORIZED, UNAUTHORIZED_BODY.as_bytes())
        }
        SessionOutcome::OriginRefused => {
            json_response(StatusCode::FORBIDDEN, ORIGIN_REFUSED_BODY.as_bytes())
        }
        SessionOutcome::ClientUpdate => {
            json_response(StatusCode::UPGRADE_REQUIRED, CLIENT_UPDATE_BODY.as_bytes())
        }
        // Node's session lookup throws outside oRPC, so Hono's error handler answers plain text
        // with Retry-After, not the RPC error envelope.
        SessionOutcome::Unavailable => {
            let mut response = text_response(
                StatusCode::SERVICE_UNAVAILABLE,
                SERVICE_UNAVAILABLE_TEXT_BODY,
            );
            let retry_after = reply
                .retry_after
                .clone()
                .unwrap_or_else(|| HeaderValue::from_static(RETRY_AFTER_SECONDS));
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, retry_after);
            response
        }
        SessionOutcome::ServerError => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            INTERNAL_SERVER_ERROR_BODY.as_bytes(),
        ),
        // Callers only ask after a non-actor outcome; a route that asks anyway still gets a
        // sanitized server error rather than a panic.
        SessionOutcome::Actor { .. } => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            INTERNAL_SERVER_ERROR_BODY.as_bytes(),
        ),
    }
}

/// The exact 413 body Node writes, naming the deployment's upload limit.
pub fn too_large_body(upload_mib: u64) -> Vec<u8> {
    format!(r#"{{"error":"Request body is too large. Upload limit: {upload_mib} MiB per file."}}"#)
        .into_bytes()
}

/// Preserves Node's CORS, no-store, build, and renewal-cookie headers on every outcome.
pub fn decorate(
    response: &mut Response,
    web_origin: &WebOrigin,
    incoming: &HeaderMap,
    reply: &SidecarReply,
) {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(origin) = cors_origin(web_origin, incoming) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static(SERVER_BUILD_HEADER),
    );
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    if let Some(build) = reply.build.as_ref() {
        headers.insert(SERVER_BUILD_HEADER, build.clone());
    }
    for cookie in &reply.set_cookies {
        headers.append(header::SET_COOKIE, cookie.clone());
    }
}

/// Node's CORS origin rule for this deployment's web client and native app shell.
fn cors_origin(web_origin: &WebOrigin, incoming: &HeaderMap) -> Option<HeaderValue> {
    match incoming.get(header::ORIGIN) {
        None => HeaderValue::from_str(web_origin.configured()).ok(),
        Some(origin) => {
            let origin = origin.to_str().ok()?;
            web_origin
                .accepts(origin)
                .then(|| HeaderValue::from_str(origin).ok())
                .flatten()
        }
    }
}

/// Reads a request body up to Node's signed-in ceiling and keeps it for the handler.
pub async fn read_limited_body(request: Request, limit: u64) -> Result<Vec<u8>, BodyTooLarge> {
    if let Some(value) = request.headers().get(header::CONTENT_LENGTH) {
        let Ok(text) = value.to_str() else {
            return Err(BodyTooLarge);
        };
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(BodyTooLarge);
        }
        match text.parse::<u64>() {
            Ok(size) if size <= limit => {}
            _ => return Err(BodyTooLarge),
        }
    }

    let mut body = request.into_body();
    let mut bytes = Vec::new();
    loop {
        match body.frame().await {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    if bytes.len().saturating_add(data.len()) as u64 > limit {
                        return Err(BodyTooLarge);
                    }
                    bytes.extend_from_slice(data);
                }
            }
            Some(Err(_)) => return Err(BodyTooLarge),
            None => return Ok(bytes),
        }
    }
}

/// The body exceeded the ceiling or could not be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BodyTooLarge;

/// Counts the request body without keeping it. Node checks the same ceiling only after the
/// session is valid, so a signed-out oversized request is still a 401.
pub async fn request_too_large(request: Request, limit: u64) -> bool {
    if let Some(value) = request.headers().get(header::CONTENT_LENGTH) {
        let Ok(text) = value.to_str() else {
            return true;
        };
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return true;
        }
        match text.parse::<u64>() {
            Ok(size) if size <= limit => {}
            _ => return true,
        }
    }

    let mut body = request.into_body();
    let mut size = 0u64;
    loop {
        match body.frame().await {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    size = size.saturating_add(data.len() as u64);
                    if size > limit {
                        return true;
                    }
                }
            }
            Some(Err(_)) => return true,
            None => return false,
        }
    }
}

/// Node's oRPC body decoding: a missing `Content-Type` is JSON, a value starting with
/// `application/json` is JSON (including `application/json-patch+json`), an empty body is no
/// input, a non-object document is no input, and a JSON `null` or unparseable body is malformed.
pub enum Decoded {
    Missing,
    Malformed,
    Input(Value),
}

impl Decoded {
    pub fn value(&self) -> Option<&Value> {
        match self {
            Self::Input(value) => Some(value),
            _ => None,
        }
    }
}

pub fn decode_body(content_type: Option<&HeaderValue>, body: &[u8]) -> Decoded {
    decode_body_with_repairs(content_type, body).decoded
}

/// A decoded oRPC body plus the JSON strings whose lone surrogate escape was repaired, with their
/// paths. Node's driver encodes such a string to U+FFFD at the database, but its in-memory
/// comparison still sees the raw surrogate; `update` uses the `json.name` entry to keep that
/// distinction.
pub struct DecodedBody {
    pub decoded: Decoded,
    pub repaired: Vec<RepairedString>,
}

pub fn decode_body_with_repairs(content_type: Option<&HeaderValue>, body: &[u8]) -> DecodedBody {
    // oRPC treats a missing or empty Content-Type as JSON (`!contentType`) and checks the prefix
    // case-sensitively. Other media types become a string, FormData, or a File; the RPC routes
    // accept only the JSON envelope, and multipart is a documented difference.
    let json = content_type.is_none_or(|value| {
        value
            .to_str()
            .is_ok_and(|value| value.is_empty() || value.starts_with("application/json"))
    });
    if !json || body.is_empty() {
        return DecodedBody {
            decoded: Decoded::Missing,
            repaired: Vec::new(),
        };
    }
    // Node's `JSON.parse` accepts a lone surrogate escape, and its database driver then encodes
    // that string as U+FFFD. Repair those escapes first so both sides store and look up the same
    // value instead of Rust rejecting a body Node serves. The original body also tells us which
    // strings carried the raw surrogate, because Node's no-op comparison uses the raw value.
    let repaired_values = repaired_json_strings(body);
    let repaired = repair_lone_surrogates(body);
    let parse_body = repaired.as_deref().unwrap_or(body);
    let decoded = match serde_json::from_slice::<Value>(parse_body) {
        Ok(Value::Object(object)) => match object.get("json") {
            Some(value) => Decoded::Input(value.clone()),
            None => Decoded::Missing,
        },
        Ok(Value::Null) | Err(_) => Decoded::Malformed,
        // A bare array, string, number, or boolean is not an oRPC envelope, so oRPC reads no input.
        Ok(_) => Decoded::Missing,
    };
    DecodedBody {
        decoded,
        repaired: repaired_values,
    }
}

/// Replaces an unpaired UTF-16 surrogate escape inside a JSON string with `\uFFFD`, leaving a
/// valid surrogate pair and every non-string byte untouched. Node's `JSON.parse` keeps the lone
/// surrogate, but its UTF-8 database encoding turns it into U+FFFD, so the observable value is the
/// replacement character; matching that here keeps validation, lookup, and storage identical.
fn repair_lone_surrogates(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(body.len());
    let mut index = 0;
    let mut in_string = false;
    let mut changed = false;
    while index < body.len() {
        let byte = body[index];
        if !in_string {
            out.push(byte);
            if byte == b'"' {
                in_string = true;
            }
            index += 1;
            continue;
        }
        match byte {
            b'"' => {
                in_string = false;
                out.push(byte);
                index += 1;
            }
            b'\\' => {
                if index + 1 >= body.len() {
                    out.push(byte);
                    index += 1;
                    continue;
                }
                if body[index + 1] != b'u' || index + 6 > body.len() {
                    out.extend_from_slice(&body[index..index + 2]);
                    index += 2;
                    continue;
                }
                let Some(unit) = hex4(&body[index + 2..index + 6]) else {
                    out.extend_from_slice(&body[index..index + 6]);
                    index += 6;
                    continue;
                };
                if (0xd800..=0xdbff).contains(&unit) {
                    if index + 12 <= body.len()
                        && body[index + 6] == b'\\'
                        && body[index + 7] == b'u'
                        && hex4(&body[index + 8..index + 12])
                            .is_some_and(|low| (0xdc00..=0xdfff).contains(&low))
                    {
                        out.extend_from_slice(&body[index..index + 12]);
                        index += 12;
                        continue;
                    }
                    out.extend_from_slice(b"\\ufffd");
                    changed = true;
                    index += 6;
                } else if (0xdc00..=0xdfff).contains(&unit) {
                    out.extend_from_slice(b"\\ufffd");
                    changed = true;
                    index += 6;
                } else {
                    out.extend_from_slice(&body[index..index + 6]);
                    index += 6;
                }
            }
            _ => {
                out.push(byte);
                index += 1;
            }
        }
    }
    changed.then_some(out)
}

fn hex4(bytes: &[u8]) -> Option<u16> {
    let value = u16::from_str_radix(std::str::from_utf8(bytes).ok()?, 16).ok()?;
    Some(value)
}

/// One segment of a JSON path to a repaired string.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum JsonPathSegment {
    Key(String),
    Index(usize),
}

/// A JSON string whose unpaired surrogate escape was repaired, with where it appeared.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepairedString {
    pub path: Vec<JsonPathSegment>,
    pub value: String,
}

/// A JSON string token's final occurrence at one path, and whether its lone surrogate was repaired.
/// Duplicate keys keep their last occurrence, as `serde_json` and `JSON.parse` do.
struct PathValue {
    path: Vec<JsonPathSegment>,
    value: String,
    repaired: bool,
}

/// The deepest container nesting this walker parses, matching `serde_json`'s recursion limit. The
/// main parser rejects a deeper body, so an accepted body never loses a repaired string; a value
/// past this depth is skipped without recursion, so a 16 MiB body of 10,000 levels still answers
/// the main parser's 400 instead of exhausting the stack.
const MAX_REPAIR_DEPTH: usize = 128;

/// Walks the body and records the final string occurrence at each JSON path that contained an
/// unpaired surrogate escape. The update route needs the `json.name` path specifically: Node strips
/// unknown keys before its same-name comparison, and a repaired value elsewhere must not change
/// that. A later duplicate key replaces an earlier one, matching both parsers.
fn repaired_json_strings(body: &[u8]) -> Vec<RepairedString> {
    let mut parser = JsonStrings {
        body,
        index: 0,
        path: Vec::new(),
        values: Vec::new(),
        positions: HashMap::new(),
        depth: 0,
    };
    parser.value();
    parser
        .values
        .into_iter()
        .filter(|entry| entry.repaired)
        .map(|entry| RepairedString {
            path: entry.path,
            value: entry.value,
        })
        .collect()
}

struct JsonStrings<'a> {
    body: &'a [u8],
    index: usize,
    path: Vec<JsonPathSegment>,
    values: Vec<PathValue>,
    positions: HashMap<Vec<JsonPathSegment>, usize>,
    depth: usize,
}

impl JsonStrings<'_> {
    fn peek(&self) -> Option<u8> {
        self.body.get(self.index).copied()
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.index += 1;
        }
    }

    fn value(&mut self) {
        self.skip_whitespace();
        match self.peek() {
            Some(b'{') => {
                if self.enter() {
                    self.object();
                    self.depth -= 1;
                } else {
                    self.skip_value();
                }
            }
            Some(b'[') => {
                if self.enter() {
                    self.array();
                    self.depth -= 1;
                } else {
                    self.skip_value();
                }
            }
            Some(b'"') => {
                if let Some((value, repaired)) = self.string() {
                    self.record(value, repaired);
                }
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b't') => self.literal(b"true"),
            Some(b'f') => self.literal(b"false"),
            Some(b'n') => self.literal(b"null"),
            _ => {}
        }
    }

    /// Whether the next container is within the walker's depth limit.
    fn enter(&mut self) -> bool {
        if self.depth >= MAX_REPAIR_DEPTH {
            return false;
        }
        self.depth += 1;
        true
    }

    /// Consumes one value without recursion. The parent must continue after a value past the depth
    /// limit, or a deep unknown sibling would hide the `json.name` that follows it.
    fn skip_value(&mut self) {
        self.skip_whitespace();
        match self.peek() {
            Some(b'{' | b'[') => {}
            Some(b'"') => {
                self.skip_string();
                return;
            }
            _ => {
                while !matches!(
                    self.peek(),
                    None | Some(b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t')
                ) {
                    self.index += 1;
                }
                return;
            }
        }
        let mut depth = 0usize;
        while let Some(byte) = self.peek() {
            match byte {
                b'{' | b'[' => {
                    depth += 1;
                    self.index += 1;
                }
                b'}' | b']' => {
                    self.index += 1;
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                b'"' => self.skip_string(),
                _ => self.index += 1,
            }
        }
    }

    /// Advances past one JSON string without decoding it.
    fn skip_string(&mut self) {
        if self.peek() != Some(b'"') {
            return;
        }
        self.index += 1;
        while let Some(byte) = self.peek() {
            self.index += 1;
            match byte {
                b'\\' => self.index += 1,
                b'"' => return,
                _ => {}
            }
        }
    }

    /// Keeps one entry per path; the last occurrence wins, including whether it was repaired.
    fn record(&mut self, value: String, repaired: bool) {
        if let Some(position) = self.positions.get(&self.path) {
            let entry = &mut self.values[*position];
            entry.value = value;
            entry.repaired = repaired;
            return;
        }
        let position = self.values.len();
        self.values.push(PathValue {
            path: self.path.clone(),
            value,
            repaired,
        });
        self.positions.insert(self.path.clone(), position);
    }

    fn object(&mut self) {
        self.index += 1;
        loop {
            self.skip_whitespace();
            match self.peek() {
                Some(b'}') => {
                    self.index += 1;
                    return;
                }
                Some(b'"') => {
                    let Some((key, _)) = self.string() else {
                        return;
                    };
                    self.skip_whitespace();
                    if self.peek() != Some(b':') {
                        return;
                    }
                    self.index += 1;
                    self.path.push(JsonPathSegment::Key(key));
                    self.value();
                    self.path.pop();
                    self.skip_whitespace();
                    match self.peek() {
                        Some(b',') => self.index += 1,
                        Some(b'}') => {
                            self.index += 1;
                            return;
                        }
                        _ => return,
                    }
                }
                _ => return,
            }
        }
    }

    fn array(&mut self) {
        self.index += 1;
        let mut item = 0usize;
        loop {
            self.skip_whitespace();
            if self.peek() == Some(b']') {
                self.index += 1;
                return;
            }
            self.path.push(JsonPathSegment::Index(item));
            self.value();
            self.path.pop();
            item += 1;
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => self.index += 1,
                Some(b']') => {
                    self.index += 1;
                    return;
                }
                _ => return,
            }
        }
    }

    fn number(&mut self) {
        while matches!(
            self.peek(),
            Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        ) {
            self.index += 1;
        }
    }

    fn literal(&mut self, literal: &[u8]) {
        if self.body[self.index..].starts_with(literal) {
            self.index += literal.len();
        }
    }

    /// Decodes one JSON string, returning its value and whether a lone surrogate was repaired.
    fn string(&mut self) -> Option<(String, bool)> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.index += 1;
        let mut decoded = Vec::new();
        let mut repaired = false;
        loop {
            match self.peek()? {
                b'"' => {
                    self.index += 1;
                    return String::from_utf8(decoded)
                        .ok()
                        .map(|value| (value, repaired));
                }
                b'\\' => {
                    self.index += 1;
                    let escape = self.peek()?;
                    self.index += 1;
                    match escape {
                        b'u' => {
                            let unit = self.hex4()?;
                            if (0xd800..=0xdbff).contains(&unit) {
                                if self.peek() == Some(b'\\')
                                    && self.body.get(self.index + 1) == Some(&b'u')
                                {
                                    let saved = self.index;
                                    self.index += 2;
                                    match self.hex4() {
                                        Some(low) if (0xdc00..=0xdfff).contains(&low) => {
                                            let code = 0x10000
                                                + ((u32::from(unit) - 0xd800) << 10)
                                                + (u32::from(low) - 0xdc00);
                                            push_code_point(&mut decoded, code);
                                            continue;
                                        }
                                        _ => self.index = saved,
                                    }
                                }
                                push_code_point(&mut decoded, 0xfffd);
                                repaired = true;
                            } else if (0xdc00..=0xdfff).contains(&unit) {
                                push_code_point(&mut decoded, 0xfffd);
                                repaired = true;
                            } else {
                                push_code_point(&mut decoded, u32::from(unit));
                            }
                        }
                        b'"' => decoded.push(b'"'),
                        b'\\' => decoded.push(b'\\'),
                        b'/' => decoded.push(b'/'),
                        b'b' => decoded.push(0x08),
                        b'f' => decoded.push(0x0c),
                        b'n' => decoded.push(b'\n'),
                        b'r' => decoded.push(b'\r'),
                        b't' => decoded.push(b'\t'),
                        _ => return None,
                    }
                }
                byte => {
                    decoded.push(byte);
                    self.index += 1;
                }
            }
        }
    }

    fn hex4(&mut self) -> Option<u16> {
        let end = self.index + 4;
        let unit = hex4(self.body.get(self.index..end)?)?;
        self.index = end;
        Some(unit)
    }
}

fn push_code_point(out: &mut Vec<u8>, code: u32) {
    if let Some(character) = char::from_u32(code) {
        let mut buffer = [0u8; 4];
        out.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::{Decoded, decode_body, repair_lone_surrogates};
    use axum::http::HeaderValue;
    use serde_json::json;

    const JSON: &str = "application/json";

    fn decoded(body: &[u8]) -> serde_json::Value {
        let content_type = HeaderValue::from_static(JSON);
        match decode_body(Some(&content_type), body) {
            Decoded::Input(value) => value,
            other => panic!(
                "expected an input, got {}",
                matches!(other, Decoded::Missing)
            ),
        }
    }

    #[test]
    fn lone_surrogates_become_the_replacement_character() {
        assert_eq!(
            decoded(br#"{"json":{"name":"\ud800"}}"#),
            json!({"name": "\u{fffd}"})
        );
        assert_eq!(
            decoded(br#"{"json":{"name":"a\udc00b"}}"#),
            json!({"name": "a\u{fffd}b"})
        );
        assert_eq!(
            decoded(br#"{"json":{"name":"\ud83d\ude00"}}"#),
            json!({"name": "😀"})
        );
    }

    #[test]
    fn repaired_strings_record_their_json_paths() {
        use super::{JsonPathSegment, RepairedString};

        let repaired =
            super::repaired_json_strings(br#"{"json":{"name":"\ud800","other":"\udc00"}}"#);
        assert_eq!(
            repaired,
            [
                RepairedString {
                    path: vec![
                        JsonPathSegment::Key("json".to_string()),
                        JsonPathSegment::Key("name".to_string())
                    ],
                    value: "\u{fffd}".to_string()
                },
                RepairedString {
                    path: vec![
                        JsonPathSegment::Key("json".to_string()),
                        JsonPathSegment::Key("other".to_string())
                    ],
                    value: "\u{fffd}".to_string()
                }
            ]
        );
        assert_eq!(
            super::repaired_json_strings(br#"{"json":{"name":"a\udc00b"}}"#),
            [RepairedString {
                path: vec![
                    JsonPathSegment::Key("json".to_string()),
                    JsonPathSegment::Key("name".to_string())
                ],
                value: "a\u{fffd}b".to_string()
            }]
        );
        assert_eq!(
            super::repaired_json_strings(br#"{"json":{"name":"\ud83d\ude00"}}"#),
            Vec::<RepairedString>::new()
        );
    }

    #[test]
    fn duplicate_paths_follow_the_last_occurrence() {
        use super::{JsonPathSegment, RepairedString};

        let name_path = || {
            vec![
                JsonPathSegment::Key("json".to_string()),
                JsonPathSegment::Key("name".to_string()),
            ]
        };
        // First repaired, last normal: the last occurrence wins and is not repaired.
        assert_eq!(
            super::repaired_json_strings(br#"{"json":{"name":"\ud800","name":"\uFFFD"}}"#),
            Vec::<RepairedString>::new()
        );
        // First normal, last repaired: the repaired final occurrence is recorded.
        assert_eq!(
            super::repaired_json_strings(br#"{"json":{"name":"\uFFFD","name":"\ud800"}}"#),
            [RepairedString {
                path: name_path(),
                value: "\u{fffd}".to_string()
            }]
        );
        // A duplicate outer `json` key follows its last object, as both parsers do.
        assert_eq!(
            super::repaired_json_strings(br#"{"json":{"name":"\ud800"},"json":{"name":"\uFFFD"}}"#),
            Vec::<RepairedString>::new()
        );
        assert_eq!(
            super::repaired_json_strings(br#"{"json":{"name":"\uFFFD"},"json":{"name":"\ud800"}}"#),
            [RepairedString {
                path: name_path(),
                value: "\u{fffd}".to_string()
            }]
        );
    }

    #[test]
    fn a_deeply_nested_body_is_malformed_without_deep_recursion() {
        let depth = 10_000;
        let mut body = String::from(r#"{"json":"#);
        body.push_str(&"[".repeat(depth));
        body.push_str(&"]".repeat(depth));
        body.push('}');
        let content_type = HeaderValue::from_static(JSON);
        assert!(matches!(
            decode_body(Some(&content_type), body.as_bytes()),
            Decoded::Malformed
        ));
    }

    #[test]
    fn a_deep_sibling_does_not_hide_a_repaired_name() {
        use super::{JsonPathSegment, RepairedString};

        let expected = [RepairedString {
            path: vec![
                JsonPathSegment::Key("json".to_string()),
                JsonPathSegment::Key("name".to_string()),
            ],
            value: "\u{fffd}".to_string(),
        }];
        // 65 is under the parser's limit; 200 and 10,000 exercise the non-recursive skip.
        for depth in [65, 200, 10_000] {
            let body = format!(
                r#"{{"json":{{"deep":{},"name":"\ud800"}}}}"#,
                "[".repeat(depth) + &"]".repeat(depth)
            );
            assert_eq!(super::repaired_json_strings(body.as_bytes()), expected);
        }
    }

    #[test]
    fn skipped_values_scan_strings_and_scalars_then_find_the_name() {
        use super::{JsonPathSegment, RepairedString};

        // Past the walker's limit, so skip_value scans all of it. Every escape and structural
        // character here lives inside a string; a scanner that stops at an escaped quote or counts
        // a brace would misplace the rest. The inner `name` and lone surrogate must not be recorded.
        let tricky = r#"{"text":"brace { [ ] } escaped \" backslash \\ unicode \u007b lone \ud800","name":"\ud800","fake":"stop \" ,\"name\":\"\ud800\" still text","number":-1.5e+10,"yes":true,"no":false,"none":null,"nested":[1,{"k":"]}"},[2]]}"#;
        let body = format!(
            r#"{{"json":{{"deep":{}{tricky}{},"name":"\ud800"}}}}"#,
            "[".repeat(200),
            "]".repeat(200)
        );
        assert_eq!(
            super::repaired_json_strings(body.as_bytes()),
            [RepairedString {
                path: vec![
                    JsonPathSegment::Key("json".to_string()),
                    JsonPathSegment::Key("name".to_string())
                ],
                value: "\u{fffd}".to_string()
            }]
        );
    }

    #[test]
    fn the_128th_container_is_walked_and_the_129th_is_skipped() {
        use super::{JsonPathSegment, RepairedString};

        let name_path = || {
            vec![
                JsonPathSegment::Key("json".to_string()),
                JsonPathSegment::Key("name".to_string()),
            ]
        };
        let run = |arrays: usize| {
            let deep = format!("{}\"\\ud800\"{}", "[".repeat(arrays), "]".repeat(arrays));
            let body = format!(r#"{{"json":{{"deep":{deep},"name":"\ud800"}}}}"#);
            super::repaired_json_strings(body.as_bytes())
        };

        // The outer object is container 1 and `json` is container 2, so 126 nested arrays put the
        // marker's array at container 128, which the walker parses, and 127 arrays put it at 129,
        // which the walker skips. The name after either chain still resolves.
        let walked = run(126);
        assert_eq!(walked.len(), 2);
        let marker = walked
            .iter()
            .find(|entry| {
                entry.path.len() == 128
                    && entry.path[0] == JsonPathSegment::Key("json".to_string())
                    && entry.path[1] == JsonPathSegment::Key("deep".to_string())
                    && entry.path[2..]
                        .iter()
                        .all(|segment| *segment == JsonPathSegment::Index(0))
            })
            .expect("the 128th container's repaired marker is walked");
        assert_eq!(marker.value, "\u{fffd}");
        assert!(walked.iter().any(|entry| entry.path == name_path()));

        assert_eq!(
            run(127),
            [RepairedString {
                path: name_path(),
                value: "\u{fffd}".to_string()
            }]
        );
    }

    #[test]
    fn a_malformed_skipped_string_is_malformed_without_panicking() {
        use super::{JsonPathSegment, RepairedString};

        let content_type = HeaderValue::from_static(JSON);
        // A closed but invalid escape inside the skipped value: the walker still finds the name,
        // and the main parser rejects the body.
        let deep = format!("{}\"bad \\q escape\"{}", "[".repeat(200), "]".repeat(200));
        let body = format!(r#"{{"json":{{"deep":{deep},"name":"\ud800"}}}}"#);
        assert_eq!(
            super::repaired_json_strings(body.as_bytes()),
            [RepairedString {
                path: vec![
                    JsonPathSegment::Key("json".to_string()),
                    JsonPathSegment::Key("name".to_string())
                ],
                value: "\u{fffd}".to_string()
            }]
        );
        assert!(matches!(
            decode_body(Some(&content_type), body.as_bytes()),
            Decoded::Malformed
        ));

        // A string ending in a lone backslash consumes to EOF without indexing past the body.
        let mut body = String::from(r#"{"json":{"deep":"#);
        body.push_str(&"[".repeat(200));
        body.push_str(r#""unterminated \" \\"#);
        assert!(super::repaired_json_strings(body.as_bytes()).is_empty());
        assert!(matches!(
            decode_body(Some(&content_type), body.as_bytes()),
            Decoded::Malformed
        ));
    }

    #[test]
    fn escaped_backslashes_and_outside_text_are_untouched() {
        assert_eq!(
            decoded(br#"{"json":{"name":"\\ud800"}}"#),
            json!({"name": "\\ud800"})
        );
        assert_eq!(
            decoded(br#"{"json":{"name":"ok"},"note":"\ud800"}"#),
            json!({"name": "ok"})
        );
        assert!(repair_lone_surrogates(br#"{"json":{"name":"plain"}}"#).is_none());
        assert!(repair_lone_surrogates(br#"{"json":{"name":"\ud83d\ude00"}}"#).is_none());
    }
}

pub fn json_type(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

/// One validation issue in Node's key order. Zod writes `invalid_type` as
/// `expected`/`code`/`path`/`message`, the size checks as `origin`/`code`/`minimum`/`maximum`/
/// `inclusive`/`path`/`message`, and a refinement as `code`/`message`/`path`, so the order
/// depends on the kind of issue.
#[derive(Clone)]
pub struct Issue {
    origin: Option<&'static str>,
    expected: Option<&'static str>,
    code: &'static str,
    minimum: Option<u64>,
    maximum: Option<u64>,
    inclusive: Option<bool>,
    values: Option<&'static [&'static str]>,
    path: Vec<PathSegment>,
    message: String,
}

impl Serialize for Issue {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(None)?;
        if self.code == "custom" {
            map.serialize_entry("code", self.code)?;
            map.serialize_entry("message", &self.message)?;
            map.serialize_entry("path", &self.path)?;
            return map.end();
        }
        if let Some(origin) = self.origin {
            map.serialize_entry("origin", origin)?;
        }
        if let Some(expected) = self.expected {
            map.serialize_entry("expected", expected)?;
        }
        map.serialize_entry("code", self.code)?;
        if let Some(minimum) = self.minimum {
            map.serialize_entry("minimum", &minimum)?;
        }
        if let Some(maximum) = self.maximum {
            map.serialize_entry("maximum", &maximum)?;
        }
        if let Some(inclusive) = self.inclusive {
            map.serialize_entry("inclusive", &inclusive)?;
        }
        if let Some(values) = self.values {
            map.serialize_entry("values", values)?;
        }
        map.serialize_entry("path", &self.path)?;
        map.serialize_entry("message", &self.message)?;
        map.end()
    }
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub enum PathSegment {
    Key(&'static str),
    Index(usize),
}

#[derive(Serialize)]
struct ValidationBody {
    json: ValidationEnvelope,
}

#[derive(Serialize)]
struct ValidationEnvelope {
    defined: bool,
    code: &'static str,
    status: u16,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<ValidationData>,
}

#[derive(Serialize)]
struct ValidationData {
    issues: Vec<Issue>,
}

pub fn validation_body(issues: &[Issue]) -> Vec<u8> {
    let body = ValidationBody {
        json: ValidationEnvelope {
            defined: false,
            code: "BAD_REQUEST",
            status: 400,
            message: "Input validation failed",
            data: Some(ValidationData {
                issues: issues.to_vec(),
            }),
        },
    };
    // Every field is a string, number, or boolean, so serialization has no reachable failure.
    serde_json::to_vec(&body).unwrap_or_default()
}

pub fn expected_object(received: &str) -> Issue {
    Issue {
        origin: None,
        expected: Some("object"),
        code: "invalid_type",
        minimum: None,
        maximum: None,
        inclusive: None,
        values: None,
        path: Vec::new(),
        message: format!("Invalid input: expected object, received {received}"),
    }
}

pub fn invalid_type(expected: &'static str, received: &str, path: Vec<PathSegment>) -> Issue {
    Issue {
        origin: None,
        expected: Some(expected),
        code: "invalid_type",
        minimum: None,
        maximum: None,
        inclusive: None,
        values: None,
        path,
        message: format!("Invalid input: expected {expected}, received {received}"),
    }
}

pub fn invalid_value(
    values: &'static [&'static str],
    path: Vec<PathSegment>,
    message: String,
) -> Issue {
    Issue {
        origin: None,
        expected: None,
        code: "invalid_value",
        minimum: None,
        maximum: None,
        inclusive: None,
        values: Some(values),
        path,
        message,
    }
}

/// A refinement failure, as `ctx.addIssue({ code: "custom" })` writes it.
pub fn custom(path: Vec<PathSegment>, message: String) -> Issue {
    Issue {
        origin: None,
        expected: None,
        code: "custom",
        minimum: None,
        maximum: None,
        inclusive: None,
        values: None,
        path,
        message,
    }
}

pub fn too_small(origin: &'static str, minimum: u64, path: Vec<PathSegment>, unit: &str) -> Issue {
    Issue {
        origin: Some(origin),
        expected: None,
        code: "too_small",
        minimum: Some(minimum),
        maximum: None,
        inclusive: Some(true),
        values: None,
        path,
        message: format!("Too small: expected {origin} to have >={minimum} {unit}"),
    }
}

pub fn too_big(origin: &'static str, maximum: u64, path: Vec<PathSegment>, unit: &str) -> Issue {
    Issue {
        origin: Some(origin),
        expected: None,
        code: "too_big",
        minimum: None,
        maximum: Some(maximum),
        inclusive: Some(true),
        values: None,
        path,
        message: format!("Too big: expected {origin} to have <={maximum} {unit}"),
    }
}
