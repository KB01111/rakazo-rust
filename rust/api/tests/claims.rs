//! HTTP proof for the public integration-claims route.
//!
//! The loader is injected, so these cases need no PostgreSQL. They pin the exact JSON bytes,
//! header, HEAD behavior, method and path boundaries, and the sanitized database failure.

use std::sync::Arc;

use axum::Router;
use rakazo_api_health::claims::{ClaimRow, Claims, ClaimsState};
use rakazo_api_health::degraded::Degraded;
use rakazo_api_health::health::HealthState;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use url::Url;

const CACHE_CONTROL: &str = "public, max-age=300";

struct TestServer {
    base: String,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl TestServer {
    async fn start(app: Router) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown, signal) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = signal.await;
                })
                .await;
        });
        Self {
            base: format!("http://{address}"),
            shutdown: Some(shutdown),
            task,
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        self.task.abort();
    }
}

fn row(claim: Option<&str>, website: Option<&str>) -> ClaimRow {
    ClaimRow {
        claim: claim.map(str::to_string),
        website: website.map(str::to_string),
    }
}

fn claims_state(rows: Vec<ClaimRow>) -> ClaimsState {
    ClaimsState::new(Claims::new(move || {
        let rows = rows.clone();
        async move { Ok(rows) }
    }))
}

async fn start(claims: ClaimsState) -> TestServer {
    let degraded = Arc::new(Degraded::new(&Url::parse("http://127.0.0.1:1").unwrap()).unwrap());
    TestServer::start(rakazo_api_health::router(
        HealthState::new(None, degraded),
        claims,
    ))
    .await
}

struct Reply {
    status: u16,
    content_type: Option<String>,
    cache_control: Option<String>,
    retry_after: Option<String>,
    body: Vec<u8>,
}

async fn send(client: &reqwest::Client, method: reqwest::Method, url: &str) -> Reply {
    let response = client.request(method, url).send().await.unwrap();
    let status = response.status().as_u16();
    let header = |name: reqwest::header::HeaderName| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    };
    let content_type = header(reqwest::header::CONTENT_TYPE);
    let cache_control = header(reqwest::header::CACHE_CONTROL);
    let retry_after = header(reqwest::header::RETRY_AFTER);
    let body = response.bytes().await.unwrap().to_vec();
    Reply {
        status,
        content_type,
        cache_control,
        retry_after,
        body,
    }
}

async fn get(claims: ClaimsState, path: &str) -> Reply {
    let server = start(claims).await;
    send(
        &reqwest::Client::new(),
        reqwest::Method::GET,
        &format!("{}{path}", server.base),
    )
    .await
}

#[tokio::test]
async fn empty_rows_are_an_empty_claims_array() {
    let reply = get(claims_state(Vec::new()), "/api/v1/integration-claims").await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.content_type.as_deref(), Some("application/json"));
    assert_eq!(reply.cache_control.as_deref(), Some(CACHE_CONTROL));
    assert_eq!(reply.body, br#"{"claims":[]}"#);
}

#[tokio::test]
async fn exact_json_keeps_slug_then_website_and_the_database_order() {
    let reply = get(
        claims_state(vec![
            row(Some("acme"), Some("https://newest.test")),
            row(Some("acme"), Some("https://older.test")),
            row(Some("beta"), Some("https://beta.test")),
            row(Some("no-website"), None),
            row(Some("empty-website"), Some("")),
            row(None, Some("https://no-claim.test")),
            row(Some(""), Some("https://empty-claim.test")),
        ]),
        "/api/v1/integration-claims",
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.content_type.as_deref(), Some("application/json"));
    assert_eq!(reply.cache_control.as_deref(), Some(CACHE_CONTROL));
    assert_eq!(
        reply.body,
        br#"{"claims":[{"slug":"acme","website":"https://newest.test"},{"slug":"beta","website":"https://beta.test"}]}"#
    );
}

#[tokio::test]
async fn head_keeps_the_status_and_headers_without_a_body() {
    let server = start(claims_state(vec![row(
        Some("acme"),
        Some("https://acme.test"),
    )]))
    .await;
    let reply = send(
        &reqwest::Client::new(),
        reqwest::Method::HEAD,
        &format!("{}/api/v1/integration-claims", server.base),
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.content_type.as_deref(), Some("application/json"));
    assert_eq!(reply.cache_control.as_deref(), Some(CACHE_CONTROL));
    assert!(reply.body.is_empty());
}

#[tokio::test]
async fn a_recognized_database_outage_is_a_sanitized_503_with_retry_after() {
    let secret = "synthetic-connection-detail";
    let claims = ClaimsState::new(Claims::new(move || async move {
        Err(sqlx::Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            secret,
        )))
    }));
    let reply = get(claims, "/api/v1/integration-claims").await;
    assert_eq!(reply.status, 503);
    assert_eq!(
        reply.content_type.as_deref(),
        Some("text/plain; charset=UTF-8")
    );
    assert_eq!(reply.retry_after.as_deref(), Some("5"));
    assert_eq!(reply.body, b"Service Unavailable");
    assert!(!String::from_utf8_lossy(&reply.body).contains(secret));
}

#[tokio::test]
async fn other_query_failures_are_a_sanitized_500() {
    let secret = "synthetic-connection-detail";
    let claims = ClaimsState::new(Claims::new(move || async move {
        Err(sqlx::Error::Protocol(secret.to_string()))
    }));
    let reply = get(claims, "/api/v1/integration-claims").await;
    assert_eq!(reply.status, 500);
    assert_eq!(
        reply.content_type.as_deref(),
        Some("text/plain; charset=UTF-8")
    );
    assert_eq!(reply.retry_after, None);
    assert_eq!(reply.body, b"Internal Server Error");
    let body = String::from_utf8_lossy(&reply.body);
    assert!(!body.contains(secret), "{body}");
    assert!(
        !body.to_lowercase().contains("plugin_submissions"),
        "{body}"
    );
    assert!(!body.to_lowercase().contains("postgres"), "{body}");
}

#[tokio::test]
async fn only_get_and_head_on_the_exact_target_are_served() {
    let server = start(claims_state(Vec::new())).await;
    let client = reqwest::Client::new();
    let base = &server.base;

    for (method, path) in [
        (reqwest::Method::POST, "/api/v1/integration-claims"),
        (reqwest::Method::PUT, "/api/v1/integration-claims"),
        (reqwest::Method::PATCH, "/api/v1/integration-claims"),
        (reqwest::Method::DELETE, "/api/v1/integration-claims"),
        (reqwest::Method::OPTIONS, "/api/v1/integration-claims"),
        (reqwest::Method::GET, "/api/v1/integration-claims/"),
        (reqwest::Method::GET, "/api/v1/INTEGRATION-CLAIMS"),
        (reqwest::Method::GET, "/API/v1/integration-claims"),
        (reqwest::Method::GET, "/api/v1/integration%2Dclaims"),
        (reqwest::Method::GET, "/api/v1/integration-claims/extra"),
        (reqwest::Method::GET, "/api/v1/integration-claims/confirm"),
        (reqwest::Method::GET, "/nope"),
    ] {
        let reply = send(&client, method.clone(), &format!("{base}{path}")).await;
        assert_eq!(reply.status, 404, "{method} {path}");
    }

    // A query string is still this route; only the edge refuses to select Rust for one.
    let query = send(
        &client,
        reqwest::Method::GET,
        &format!("{base}/api/v1/integration-claims?x=1"),
    )
    .await;
    assert_eq!(query.status, 200);
    assert_eq!(query.body, br#"{"claims":[]}"#);

    // Merging the claims router must not change the health routes.
    let health = send(&client, reqwest::Method::GET, &format!("{base}/health")).await;
    assert_eq!(health.status, 200);
    assert_eq!(health.body, br#"{"ok":true}"#);
}
