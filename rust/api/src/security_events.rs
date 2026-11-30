//! Node's private security-event sink for Rust-owned writes.
//!
//! Node's authed RPC middleware records a `security_events` row and an `audit_events` row after a
//! successful approval-rule change. Rust writes commit in their own transaction, so the routes
//! call this bridge after the commit with the event's identifiers, the caller's IP and user agent,
//! and the same content-free metadata. Node keeps every lookup and every sanitization rule: this
//! client never resolves an email, a Space name, or an organization, and never decides which
//! events are audited.
//!
//! The call is bounded, uses no proxy and no redirects, reads at most a small response, and never
//! logs or returns its body. A failure is ignored: the write already happened, and a missing audit
//! row must not turn a committed change into a client error.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, header};
use reqwest::redirect::Policy;
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::config::{Config, ConfigError, SecurityEventsToken};

/// The dedicated bearer credential Node's private security-event route accepts.
pub const SECURITY_EVENTS_TOKEN_HEADER: &str = "x-rakazo-security-events-token";
/// An audit write is best effort; it never holds the write's response longer than this.
pub const SECURITY_EVENTS_TIMEOUT: Duration = Duration::from_secs(2);
/// Node answers `{"ok":true}`; a larger response is not needed and is discarded unread.
pub const MAX_SECURITY_EVENTS_RESPONSE_BYTES: usize = 64 * 1024;
/// Node's `bounded(userAgent, 512)`, measured in UTF-16 code units as JavaScript measures it.
const MAX_USER_AGENT_UNITS: usize = 512;

/// One event for Node's `recordSecurityEvent`. Identifiers, kinds, and outcomes only.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SecurityEvent {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "userId", skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(rename = "spaceId", skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    #[serde(rename = "userAgent", skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

impl SecurityEvent {
    /// The event Node's `approvalRules.set`/`.remove` middleware records for one actor.
    pub fn approval_policy_changed(
        user_id: &str,
        space_id: &str,
        ip: Option<String>,
        user_agent: Option<String>,
        metadata: Value,
    ) -> Self {
        Self {
            kind: "approval.policy.changed".to_string(),
            user_id: Some(user_id.to_string()),
            space_id: Some(space_id.to_string()),
            ip,
            user_agent,
            metadata: Some(metadata),
        }
    }
}

/// The first `X-Forwarded-For` value, trimmed, which the edge names as its client.
pub fn request_ip(headers: &HeaderMap) -> Option<String> {
    let value = headers.get("x-forwarded-for")?.to_str().ok()?;
    let first = value.split(',').next()?.trim();
    (!first.is_empty()).then(|| first.to_string())
}

/// The incoming `User-Agent`, bounded exactly as Node bounds the stored value.
pub fn request_user_agent(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::USER_AGENT)?.to_str().ok()?;
    let bounded = truncate_utf16(value, MAX_USER_AGENT_UNITS);
    (!bounded.is_empty()).then_some(bounded)
}

/// Cuts at most `max` UTF-16 code units without splitting a character's UTF-8 encoding.
fn truncate_utf16(value: &str, max: usize) -> String {
    let mut units = 0;
    let mut end = 0;
    for (index, character) in value.char_indices() {
        let width = character.len_utf16();
        if units + width > max {
            break;
        }
        units += width;
        end = index + character.len_utf8();
    }
    value[..end].to_string()
}

/// The HTTP client for Node's private security-event route.
#[derive(Clone)]
pub struct SecurityEventsClient {
    url: Url,
    token: SecurityEventsToken,
    client: reqwest::Client,
}

impl SecurityEventsClient {
    pub fn new(url: Url, token: SecurityEventsToken) -> Result<Self, ConfigError> {
        Self::with_timeout(url, token, SECURITY_EVENTS_TIMEOUT)
    }

    /// A shorter deadline is only for tests; production uses [`SECURITY_EVENTS_TIMEOUT`].
    pub fn with_timeout(
        url: Url,
        token: SecurityEventsToken,
        timeout: Duration,
    ) -> Result<Self, ConfigError> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(timeout)
            .build()
            .map_err(|_| ConfigError::SecurityEventsHttpClient)?;
        Ok(Self { url, token, client })
    }

    /// Sends one event. Never returns an error: the write is already committed.
    pub async fn send(&self, event: &SecurityEvent) {
        let response = self
            .client
            .post(self.url.clone())
            .header(SECURITY_EVENTS_TOKEN_HEADER, self.token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .json(event)
            .send()
            .await;
        let Ok(response) = response else {
            return;
        };
        if !response.status().is_success() {
            return;
        }
        drain_bounded(response).await;
    }
}

/// Reads and discards at most [`MAX_SECURITY_EVENTS_RESPONSE_BYTES`] without storing the body.
async fn drain_bounded(mut response: reqwest::Response) {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_SECURITY_EVENTS_RESPONSE_BYTES as u64)
    {
        return;
    }
    let mut total = 0usize;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                total = total.saturating_add(chunk.len());
                if total > MAX_SECURITY_EVENTS_RESPONSE_BYTES {
                    return;
                }
            }
            Ok(None) | Err(_) => return,
        }
    }
}

type RecordFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
type Record = dyn Fn(SecurityEvent) -> RecordFuture + Send + Sync;

/// A deferred security-event write. The seam keeps route tests independent of HTTP.
#[derive(Clone)]
pub struct SecurityEventLog {
    record: Arc<Record>,
}

impl SecurityEventLog {
    pub fn new<F, Fut>(record: F) -> Self
    where
        F: Fn(SecurityEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Self {
            record: Arc::new(move |event| Box::pin(record(event))),
        }
    }

    /// Builds the bridge when the deployment configured its dedicated token.
    pub fn from_config(config: &Config) -> Result<Option<Self>, ConfigError> {
        let Some(token) = config.security_events_token.clone() else {
            return Ok(None);
        };
        let client = SecurityEventsClient::new(config.internal_security_events_url(), token)?;
        Ok(Some(Self::new(move |event| {
            let client = client.clone();
            async move { client.send(&event).await }
        })))
    }

    /// Records one event. Never returns an error: the write is already committed.
    pub async fn record(&self, event: SecurityEvent) {
        (self.record)(event).await;
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue};

    use super::{SecurityEvent, request_ip, request_user_agent, truncate_utf16};

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn the_first_forwarded_hop_is_the_edge_client() {
        assert_eq!(
            request_ip(&headers(&[("x-forwarded-for", " 203.0.113.7 , 10.0.0.9")])).as_deref(),
            Some("203.0.113.7")
        );
        assert_eq!(
            request_ip(&headers(&[("x-forwarded-for", "203.0.113.7")])).as_deref(),
            Some("203.0.113.7")
        );
        assert_eq!(request_ip(&headers(&[])), None);
        assert_eq!(
            request_ip(&headers(&[("x-forwarded-for", " , 10.0.0.9")])),
            None
        );
    }

    #[test]
    fn the_user_agent_is_bounded_like_node() {
        assert_eq!(
            request_user_agent(&headers(&[("user-agent", "topology-audit/1.0")])).as_deref(),
            Some("topology-audit/1.0")
        );
        assert_eq!(request_user_agent(&headers(&[])), None);
        assert_eq!(request_user_agent(&headers(&[("user-agent", "")])), None);

        let long = "a".repeat(600);
        let bounded = request_user_agent(&headers(&[("user-agent", &long)])).unwrap();
        assert_eq!(bounded.len(), 512);

        // Astral characters count as two UTF-16 units each, as in JavaScript.
        assert_eq!(truncate_utf16("😀😀😀", 5), "😀😀");
        assert_eq!(truncate_utf16("😀😀😀", 6), "😀😀😀");
    }

    #[test]
    fn the_event_serializes_node_field_names() {
        let event = SecurityEvent::approval_policy_changed(
            "user-1",
            "space-1",
            Some("203.0.113.7".to_string()),
            Some("topology-audit/1.0".to_string()),
            serde_json::json!({"procedure": "approvalRules.set", "effect": "deny", "matchKind": "tool"}),
        );
        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"type":"approval.policy.changed","userId":"user-1","spaceId":"space-1","ip":"203.0.113.7","userAgent":"topology-audit/1.0","metadata":{"effect":"deny","matchKind":"tool","procedure":"approvalRules.set"}}"#
        );
    }
}
