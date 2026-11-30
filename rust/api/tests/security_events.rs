//! HTTP proof for the Rust security-event bridge.
//!
//! A local stub stands in for Node's private `/internal/security-events` endpoint. The cases pin
//! the exact path, the dedicated token, the JSON body, the one-way caller headers, the timeout,
//! and that an unreachable or rejecting Node never fails the caller.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::HeaderMap;
use axum::response::Response;
use rakazo_api_health::config::{
    Config, DATABASE_URL_ENV, INTERNAL_URL_ENV, SECURITY_EVENTS_TOKEN_ENV,
};
use rakazo_api_health::security_events::{
    SECURITY_EVENTS_TOKEN_HEADER, SecurityEvent, SecurityEventLog, SecurityEventsClient,
};
use serde_json::json;
use tokio::sync::Mutex;

const TOKEN: &str = "synthetic-security-events-token-0123456789";
const DATABASE: &str = "postgres://synthetic:synthetic@127.0.0.1:55432/synthetic";

type Recorded = (String, HeaderMap, Vec<u8>);

#[derive(Clone)]
struct StubState {
    status: u16,
    delay: Duration,
    seen: Arc<Mutex<Vec<Recorded>>>,
}

async fn stub(State(state): State<StubState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 1_000_000)
        .await
        .unwrap_or_default();
    state
        .seen
        .lock()
        .await
        .push((parts.uri.path().to_string(), parts.headers, bytes.to_vec()));
    if !state.delay.is_zero() {
        tokio::time::sleep(state.delay).await;
    }
    let mut response = Response::new(Body::from(r#"{"ok":true}"#));
    *response.status_mut() = axum::http::StatusCode::from_u16(state.status).unwrap();
    response
}

async fn start_stub(status: u16, delay: Duration) -> (String, Arc<Mutex<Vec<Recorded>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new().fallback(stub).with_state(StubState {
        status,
        delay,
        seen: Arc::clone(&seen),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{address}"), seen)
}

fn config(internal: &str, token: Option<&str>) -> Config {
    let mut values = HashMap::from([
        (DATABASE_URL_ENV.to_string(), DATABASE.to_string()),
        (INTERNAL_URL_ENV.to_string(), internal.to_string()),
    ]);
    if let Some(token) = token {
        values.insert(SECURITY_EVENTS_TOKEN_ENV.to_string(), token.to_string());
    }
    Config::from_values(&values).unwrap()
}

fn event() -> SecurityEvent {
    SecurityEvent::approval_policy_changed(
        "user-1",
        "space-1",
        Some("203.0.113.7".to_string()),
        Some("topology-audit/1.0".to_string()),
        json!({
            "procedure": "approvalRules.set",
            "effect": "deny",
            "matchKind": "tool",
        }),
    )
}

#[tokio::test]
async fn sends_the_exact_request_node_expects() {
    let (base, seen) = start_stub(200, Duration::ZERO).await;
    let config = config(&base, Some(TOKEN));
    assert_eq!(
        config.internal_security_events_url().as_str(),
        format!("{base}/internal/security-events")
    );
    let log = SecurityEventLog::from_config(&config).unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(5), log.record(event()))
        .await
        .unwrap();

    let seen = seen.lock().await;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "/internal/security-events");
    assert_eq!(
        seen[0]
            .1
            .get(SECURITY_EVENTS_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok()),
        Some(TOKEN)
    );
    assert_eq!(
        seen[0]
            .1
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    // Only the dedicated credential and the event travel; no caller header is forwarded.
    assert!(seen[0].1.get(axum::http::header::COOKIE).is_none());
    assert!(seen[0].1.get(axum::http::header::AUTHORIZATION).is_none());
    assert!(seen[0].1.get("x-forwarded-for").is_none());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&seen[0].2).unwrap(),
        json!({
            "type": "approval.policy.changed",
            "userId": "user-1",
            "spaceId": "space-1",
            "ip": "203.0.113.7",
            "userAgent": "topology-audit/1.0",
            "metadata": {
                "procedure": "approvalRules.set",
                "effect": "deny",
                "matchKind": "tool",
            },
        })
    );
}

#[tokio::test]
async fn an_unconfigured_token_builds_no_log() {
    assert!(
        SecurityEventLog::from_config(&config("http://127.0.0.1:1", None))
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn an_unreachable_node_never_fails_the_caller() {
    let config = config("http://127.0.0.1:1", Some(TOKEN));
    let log = SecurityEventLog::from_config(&config).unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(5), log.record(event()))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_rejected_event_never_fails_the_caller() {
    let (base, seen) = start_stub(503, Duration::ZERO).await;
    let config = config(&base, Some(TOKEN));
    let log = SecurityEventLog::from_config(&config).unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(5), log.record(event()))
        .await
        .unwrap();
    assert_eq!(seen.lock().await.len(), 1);
}

#[tokio::test]
async fn a_slow_node_times_out_without_failing_the_caller() {
    let (base, _seen) = start_stub(200, Duration::from_secs(5)).await;
    let config = config(&base, Some(TOKEN));
    let client = SecurityEventsClient::with_timeout(
        config.internal_security_events_url(),
        config.security_events_token.clone().unwrap(),
        Duration::from_millis(50),
    )
    .unwrap();
    let started = Instant::now();
    tokio::time::timeout(Duration::from_secs(2), client.send(&event()))
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_config_rejects_a_short_token() {
    let values = HashMap::from([
        (DATABASE_URL_ENV.to_string(), DATABASE.to_string()),
        (INTERNAL_URL_ENV.to_string(), "http://api:3100".to_string()),
        (SECURITY_EVENTS_TOKEN_ENV.to_string(), "short".to_string()),
    ]);
    assert!(Config::from_values(&values).is_err());
}

#[test]
fn the_config_redacts_the_token() {
    let config = config("http://api:3100", Some(TOKEN));
    let debug = format!("{config:?}");
    assert!(!debug.contains(TOKEN));
    assert!(debug.contains("SecurityEventsToken(<redacted>)"));
}
