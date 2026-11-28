//! Shared behavior of the authenticated oRPC routes.
//!
//! The source-presets and availability routes answer with Node's exact envelopes, the global CORS
//! policy, `cache-control: no-store`, the optional build header, and every renewed cookie the
//! sidecar returned. A signed-in request over Node's RPC body ceiling is 413 only after the
//! sidecar verified the session, exactly as Node's middleware and body parser run in that order.
//! A sidecar outage is Node's Hono plain-text 503; a database outage inside the handler is the
//! oRPC JSON 503 with `Retry-After`, as Node's RPC route adds it after marking the outage.

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;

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
