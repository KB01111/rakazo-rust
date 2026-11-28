//! The guarded Node auth verifier.
//!
//! Rust never parses a cookie, decodes a bearer, reads an auth table, or decides identity. It
//! forwards only the client headers Node's sidecar accepts, with the dedicated sidecar token, to
//! `POST {RAKAZO_API_INTERNAL_URL}/internal/auth/session`, and maps the answer:
//!
//! | Sidecar | Rust |
//! | --- | --- |
//! | `200` actor | serve |
//! | `200` null | `401` |
//! | `403` | `403` |
//! | `426` | `426` |
//! | `404`, `401`, other `5xx` | `503` + `Retry-After` |
//! | `500` | `500` |
//! | malformed, oversized, timeout, refused | `503` + `Retry-After` |

use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use reqwest::redirect::Policy;
use serde_json::Value;
use url::Url;

use crate::config::{AuthSidecarToken, ConfigError};

pub use crate::config::AUTH_SIDECAR_PATH;

pub const AUTH_SIDECAR_TOKEN_HEADER: &str = "x-rakazo-sidecar-token";
pub const CLIENT_BUILD_HEADER: &str = "x-rakazo-client-build";
pub const SERVER_BUILD_HEADER: &str = "x-rakazo-build";
pub const SPACE_ID_HEADER: &str = "x-rakazo-space-id";

pub const SIDECAR_TIMEOUT: Duration = Duration::from_secs(3);
/// The sidecar's whole answer is a small actor JSON document.
pub const MAX_SIDECAR_BODY_BYTES: usize = 64 * 1024;
pub const RETRY_AFTER_SECONDS: &str = "5";

/// The only client headers the sidecar accepts, in the order Node documents them.
const FORWARDED_HEADERS: [&str; 5] = [
    "cookie",
    "authorization",
    "origin",
    SPACE_ID_HEADER,
    CLIENT_BUILD_HEADER,
];

/// The public consequence of one sidecar answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionOutcome {
    Actor {
        session_id: String,
        user_id: String,
        space_id: String,
    },
    Anonymous,
    OriginRefused,
    ClientUpdate,
    Unavailable,
    ServerError,
}

/// One sidecar answer, with the headers Node preserves on the public reply.
pub struct SidecarReply {
    pub outcome: SessionOutcome,
    pub build: Option<HeaderValue>,
    pub set_cookies: Vec<HeaderValue>,
    pub retry_after: Option<HeaderValue>,
}

impl SidecarReply {
    fn unavailable() -> Self {
        Self {
            outcome: SessionOutcome::Unavailable,
            build: None,
            set_cookies: Vec::new(),
            retry_after: None,
        }
    }
}

/// The client for Node's private session verifier.
pub struct AuthClient {
    url: Url,
    token: AuthSidecarToken,
    client: reqwest::Client,
}

impl AuthClient {
    pub fn new(url: Url, token: AuthSidecarToken) -> Result<Self, ConfigError> {
        Self::with_timeout(url, token, SIDECAR_TIMEOUT)
    }

    /// A shorter deadline is only for tests; production uses [`SIDECAR_TIMEOUT`].
    pub fn with_timeout(
        url: Url,
        token: AuthSidecarToken,
        timeout: Duration,
    ) -> Result<Self, ConfigError> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(timeout)
            .build()
            .map_err(|_| ConfigError::AuthHttpClient)?;
        Ok(Self { url, token, client })
    }

    /// Verifies the client's session. The incoming headers are copied by allowlist; nothing about
    /// their contents is interpreted here.
    pub async fn session(&self, incoming: &HeaderMap) -> SidecarReply {
        let mut request = self
            .client
            .post(self.url.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, "0")
            .header(AUTH_SIDECAR_TOKEN_HEADER, self.token.as_str())
            .body(reqwest::Body::from(Vec::new()));
        for name in FORWARDED_HEADERS {
            if let Some(value) = incoming.get(name) {
                request = request.header(name, value);
            }
        }

        let response = match request.send().await {
            Ok(response) => response,
            Err(_) => return SidecarReply::unavailable(),
        };

        let build = response.headers().get(SERVER_BUILD_HEADER).cloned();
        let retry_after = response.headers().get(header::RETRY_AFTER).cloned();
        let set_cookies = response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .cloned()
            .collect();
        let status = response.status();
        let outcome = match status {
            StatusCode::OK => match read_bounded(response).await {
                Some(body) => parse_session(&body).unwrap_or(SessionOutcome::Unavailable),
                None => SessionOutcome::Unavailable,
            },
            StatusCode::FORBIDDEN => SessionOutcome::OriginRefused,
            StatusCode::UPGRADE_REQUIRED => SessionOutcome::ClientUpdate,
            // A 500 is the sidecar's own unexpected failure, not an outage.
            StatusCode::INTERNAL_SERVER_ERROR => SessionOutcome::ServerError,
            // 404 means the sidecar is not mounted here, and 401 must never make a client sign
            // out, so both stay retryable. Every other answer, including redirects, is unexpected.
            _ => SessionOutcome::Unavailable,
        };

        SidecarReply {
            outcome,
            build,
            set_cookies,
            retry_after,
        }
    }
}

/// Reads at most [`MAX_SIDECAR_BODY_BYTES`], refusing an oversized declared or streamed body.
async fn read_bounded(mut response: reqwest::Response) -> Option<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_SIDECAR_BODY_BYTES as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len().saturating_add(chunk.len()) > MAX_SIDECAR_BODY_BYTES {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => return Some(body),
            Err(_) => return None,
        }
    }
}

fn parse_session(body: &[u8]) -> Option<SessionOutcome> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let object = value.as_object()?;
    let actor = object.get("actor")?;
    if actor.is_null() {
        return Some(SessionOutcome::Anonymous);
    }
    let actor = actor.as_object()?;
    for field in ["userId", "spaceId", "email"] {
        actor
            .get(field)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())?;
    }
    actor.get("isDeploymentOwner").and_then(Value::as_bool)?;
    let user_id = actor.get("userId").and_then(Value::as_str)?.to_string();
    let space_id = actor.get("spaceId").and_then(Value::as_str)?.to_string();
    let session_id = object
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())?;
    Some(SessionOutcome::Actor {
        session_id: session_id.to_string(),
        user_id,
        space_id,
    })
}

#[cfg(test)]
mod tests {
    use super::{SessionOutcome, parse_session};

    #[test]
    fn parses_an_actor_and_null_without_reading_the_cookie_format() {
        let actor = parse_session(
            br#"{"actor":{"userId":"user-1","spaceId":"space-1","email":"owner@example.test","isDeploymentOwner":false},"sessionId":"session-1"}"#,
        );
        assert_eq!(
            actor,
            Some(SessionOutcome::Actor {
                session_id: "session-1".to_string(),
                user_id: "user-1".to_string(),
                space_id: "space-1".to_string(),
            })
        );
        assert_eq!(
            parse_session(br#"{"actor":null}"#),
            Some(SessionOutcome::Anonymous)
        );
    }

    #[test]
    fn rejects_every_malformed_session_body() {
        for body in [
            b"".as_slice(),
            b"not json",
            b"{}",
            br#"{"actor":null"#,
            br#"{"actor":[]}"#,
            br#"{"actor":{}}"#,
            br#"{"actor":{"userId":"user-1","spaceId":"space-1","email":"owner@example.test","isDeploymentOwner":false}}"#,
            br#"{"actor":{"userId":"","spaceId":"space-1","email":"owner@example.test","isDeploymentOwner":false},"sessionId":"session-1"}"#,
            br#"{"actor":{"userId":"user-1","spaceId":"space-1","email":"owner@example.test"},"sessionId":"session-1"}"#,
            br#"{"actor":{"userId":"user-1","spaceId":"space-1","email":"owner@example.test","isDeploymentOwner":false},"sessionId":""}"#,
        ] {
            assert_eq!(parse_session(body), None, "{body:?}");
        }
    }
}
