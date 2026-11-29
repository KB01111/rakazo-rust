//! HTTP proof for the Rust roster bridge.
//!
//! A local stub stands in for Node's private `/internal/notifications/roster` endpoint. The cases
//! pin the exact path, the dedicated token, the JSON envelope, and that an unreachable Node never
//! makes the caller fail.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::HeaderMap;
use axum::response::Response;
use rakazo_api_health::config::{
    Config, DATABASE_URL_ENV, INTERNAL_URL_ENV, NOTIFICATIONS_TOKEN_ENV,
};
use rakazo_api_health::roster::{ROSTER_NOTIFICATIONS_TOKEN_HEADER, RosterSignal};
use tokio::sync::Mutex;

const TOKEN: &str = "synthetic-notifications-token-0123456789";
const DATABASE: &str = "postgres://synthetic:synthetic@127.0.0.1:55432/synthetic";

type Recorded = (String, HeaderMap, Vec<u8>);

#[derive(Clone)]
struct StubState {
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
    Response::new(Body::from("{}"))
}

fn config(internal: &str, token: Option<&str>) -> Config {
    let mut values = HashMap::from([
        (DATABASE_URL_ENV.to_string(), DATABASE.to_string()),
        (INTERNAL_URL_ENV.to_string(), internal.to_string()),
    ]);
    if let Some(token) = token {
        values.insert(NOTIFICATIONS_TOKEN_ENV.to_string(), token.to_string());
    }
    Config::from_values(&values).unwrap()
}

#[tokio::test]
async fn publishes_the_exact_request_node_expects() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new().fallback(stub).with_state(StubState {
        seen: Arc::clone(&seen),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let config = config(&format!("http://{address}"), Some(TOKEN));
    assert_eq!(
        config.internal_roster_url().as_str(),
        format!("http://{address}/internal/notifications/roster")
    );
    let signal = RosterSignal::from_config(&config).unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(5), signal.publish("space-1"))
        .await
        .unwrap();

    let seen = seen.lock().await;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "/internal/notifications/roster");
    assert_eq!(
        seen[0]
            .1
            .get(ROSTER_NOTIFICATIONS_TOKEN_HEADER)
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
    assert_eq!(seen[0].2, br#"{"spaceIds":["space-1"]}"#);
}

#[tokio::test]
async fn an_unconfigured_token_builds_no_bridge() {
    assert!(
        RosterSignal::from_config(&config("http://127.0.0.1:1", None))
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn an_unreachable_node_never_fails_the_caller() {
    let config = config("http://127.0.0.1:1", Some(TOKEN));
    let signal = RosterSignal::from_config(&config).unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(5), signal.publish("space-1"))
        .await
        .unwrap();
}

#[test]
fn the_config_rejects_a_short_token() {
    let values = HashMap::from([
        (DATABASE_URL_ENV.to_string(), DATABASE.to_string()),
        (INTERNAL_URL_ENV.to_string(), "http://api:3100".to_string()),
        (NOTIFICATIONS_TOKEN_ENV.to_string(), "short".to_string()),
    ]);
    assert!(Config::from_values(&values).is_err());
}

#[test]
fn the_config_redacts_the_token() {
    let config = config("http://api:3100", Some(TOKEN));
    let debug = format!("{config:?}");
    assert!(!debug.contains(TOKEN));
    assert!(debug.contains("NotificationsToken(<redacted>)"));
}
