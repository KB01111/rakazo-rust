use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use rakazo_api_health::auth::{
    AUTH_SIDECAR_PATH, AUTH_SIDECAR_TOKEN_HEADER, AuthClient, CLIENT_BUILD_HEADER,
    SERVER_BUILD_HEADER, SessionOutcome,
};
use rakazo_api_health::claims::{Claims, ClaimsState};
use rakazo_api_health::config::AuthSidecarToken;
use rakazo_api_health::degraded::Degraded;
use rakazo_api_health::health::HealthState;
use rakazo_api_health::presets::{PresetsState, SOURCE_PRESETS_PATH, router as presets_router};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use url::Url;

const TOKEN: &str = "synthetic-auth-sidecar-token-0123456789";
const WEB_ORIGIN: &str = "https://app.example.test";
const FIXTURE: &str = include_str!("fixtures/source-presets-body.json");
const ACTOR_BODY: &str = r#"{"actor":{"userId":"user-1","spaceId":"space-1","email":"owner@example.test","isDeploymentOwner":false},"sessionId":"session-1"}"#;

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

#[derive(Clone)]
struct StubReply {
    status: u16,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
    delay: Duration,
}

impl StubReply {
    fn new(status: u16, body: &str) -> Self {
        Self {
            status,
            body: body.as_bytes().to_vec(),
            headers: Vec::new(),
            delay: Duration::ZERO,
        }
    }

    fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

#[derive(Clone, Debug)]
struct Recorded {
    method: String,
    path: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

#[derive(Clone)]
struct StubState {
    reply: StubReply,
    seen: Arc<Mutex<Vec<Recorded>>>,
}

async fn stub_handler(State(state): State<StubState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 1_000_000)
        .await
        .unwrap_or_default()
        .to_vec();
    state.seen.lock().await.push(Recorded {
        method: parts.method.to_string(),
        path: parts.uri.path().to_string(),
        headers: parts.headers,
        body: bytes,
    });
    if !state.reply.delay.is_zero() {
        tokio::time::sleep(state.reply.delay).await;
    }
    let mut response = Response::new(Body::from(state.reply.body.clone()));
    *response.status_mut() = StatusCode::from_u16(state.reply.status).unwrap();
    for (name, value) in &state.reply.headers {
        response.headers_mut().append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    response
}

async fn start_stub(reply: StubReply) -> (TestServer, Arc<Mutex<Vec<Recorded>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new().fallback(stub_handler).with_state(StubState {
        reply,
        seen: Arc::clone(&seen),
    });
    let server = TestServer::start(app).await;
    (server, seen)
}

fn auth_client(base: &str, timeout: Duration) -> AuthClient {
    let token = AuthSidecarToken::new(TOKEN).unwrap();
    AuthClient::with_timeout(
        Url::parse(&format!("{base}{AUTH_SIDECAR_PATH}")).unwrap(),
        token,
        timeout,
    )
    .unwrap()
}

fn actor_reply() -> StubReply {
    StubReply::new(200, ACTOR_BODY)
        .header(SERVER_BUILD_HEADER, "20261022093015")
        .header("set-cookie", "session_token=one; Path=/; HttpOnly")
        .header("set-cookie", "session_data=two; Path=/; HttpOnly")
}

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    headers
}

#[tokio::test]
async fn session_returns_the_actor_and_preserves_sidecar_headers() {
    let (stub, _) = start_stub(actor_reply()).await;
    let reply = auth_client(&stub.base, Duration::from_secs(2))
        .session(&HeaderMap::new())
        .await;
    assert_eq!(
        reply.outcome,
        SessionOutcome::Actor {
            session_id: "session-1".to_string(),
            user_id: "user-1".to_string(),
            space_id: "space-1".to_string(),
        }
    );
    assert_eq!(
        reply
            .build
            .and_then(|value| value.to_str().ok().map(str::to_string)),
        Some("20261022093015".to_string())
    );
    let cookies: Vec<_> = reply
        .set_cookies
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    assert_eq!(
        cookies,
        [
            "session_token=one; Path=/; HttpOnly",
            "session_data=two; Path=/; HttpOnly"
        ]
    );
}

#[tokio::test]
async fn session_returns_anonymous_for_actor_null() {
    let (stub, _) = start_stub(StubReply::new(200, r#"{"actor":null}"#)).await;
    let reply = auth_client(&stub.base, Duration::from_secs(2))
        .session(&HeaderMap::new())
        .await;
    assert_eq!(reply.outcome, SessionOutcome::Anonymous);
}

#[tokio::test]
async fn session_maps_every_sidecar_status() {
    for (status, expected) in [
        (403, SessionOutcome::OriginRefused),
        (426, SessionOutcome::ClientUpdate),
        (404, SessionOutcome::Unavailable),
        (401, SessionOutcome::Unavailable),
        (500, SessionOutcome::ServerError),
        (503, SessionOutcome::Unavailable),
        (502, SessionOutcome::Unavailable),
        (302, SessionOutcome::Unavailable),
        (204, SessionOutcome::Unavailable),
    ] {
        let mut reply = StubReply::new(status, "");
        if status == 503 {
            reply = reply.header("retry-after", "5");
        }
        let (stub, _) = start_stub(reply).await;
        let answer = auth_client(&stub.base, Duration::from_secs(2))
            .session(&HeaderMap::new())
            .await;
        assert_eq!(answer.outcome, expected, "status {status}");
        if status == 503 {
            assert_eq!(
                answer
                    .retry_after
                    .and_then(|value| value.to_str().ok().map(str::to_string)),
                Some("5".to_string())
            );
        }
    }
}

#[tokio::test]
async fn session_rejects_malformed_and_oversized_bodies() {
    for body in [
        String::new(),
        "not json".to_string(),
        "{}".to_string(),
        r#"{"actor":[]}"#.to_string(),
        r#"{"actor":{"userId":"user-1","spaceId":"space-1","email":"owner@example.test","isDeploymentOwner":false}}"#
            .to_string(),
    ] {
        let (stub, _) = start_stub(StubReply::new(200, &body)).await;
        let reply = auth_client(&stub.base, Duration::from_secs(2))
            .session(&HeaderMap::new())
            .await;
        assert_eq!(
            reply.outcome,
            SessionOutcome::Unavailable,
            "body {body:?}"
        );
    }

    let oversized = "x".repeat(70 * 1024);
    let (stub, _) = start_stub(StubReply::new(200, &oversized)).await;
    let reply = auth_client(&stub.base, Duration::from_secs(2))
        .session(&HeaderMap::new())
        .await;
    assert_eq!(reply.outcome, SessionOutcome::Unavailable);
}

#[tokio::test]
async fn session_maps_timeout_and_refused_connection_to_unavailable() {
    let (stub, _) =
        start_stub(StubReply::new(200, ACTOR_BODY).delay(Duration::from_secs(10))).await;
    let slow = auth_client(&stub.base, Duration::from_millis(100))
        .session(&HeaderMap::new())
        .await;
    assert_eq!(slow.outcome, SessionOutcome::Unavailable);

    let refused = auth_client("http://127.0.0.1:1", Duration::from_secs(1))
        .session(&HeaderMap::new())
        .await;
    assert_eq!(refused.outcome, SessionOutcome::Unavailable);
}

#[tokio::test]
async fn session_forwards_only_the_client_header_allowlist() {
    let (stub, seen) = start_stub(StubReply::new(200, ACTOR_BODY)).await;
    let incoming = headers(&[
        ("cookie", "session_token=opaque; preference=compact"),
        ("authorization", "Bearer opaque-token"),
        ("origin", WEB_ORIGIN),
        ("x-rakazo-space-id", "space-1"),
        (CLIENT_BUILD_HEADER, "web/20261022093015"),
        ("forwarded", "for=203.0.113.7;proto=https"),
        ("x-forwarded-for", "203.0.113.7"),
        ("x-forwarded-host", "app.example.test"),
        ("x-real-ip", "203.0.113.7"),
        ("sec-fetch-site", "cross-site"),
        ("host", "spoofed.example.test"),
        ("user-agent", "synthetic-agent"),
    ]);
    let reply = auth_client(&stub.base, Duration::from_secs(2))
        .session(&incoming)
        .await;
    assert_eq!(
        reply.outcome,
        SessionOutcome::Actor {
            session_id: "session-1".to_string(),
            user_id: "user-1".to_string(),
            space_id: "space-1".to_string(),
        }
    );

    let seen = seen.lock().await;
    let request = &seen[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, AUTH_SIDECAR_PATH);
    assert!(request.body.is_empty());
    for name in [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-real-ip",
        "sec-fetch-site",
        "user-agent",
    ] {
        assert!(
            !request.headers.contains_key(name),
            "{name} must not be forwarded"
        );
    }
    assert_ne!(
        request
            .headers
            .get("host")
            .and_then(|value| value.to_str().ok()),
        Some("spoofed.example.test")
    );
    assert_eq!(
        request
            .headers
            .get("cookie")
            .and_then(|value| value.to_str().ok()),
        Some("session_token=opaque; preference=compact")
    );
    assert_eq!(
        request
            .headers
            .get("authorization")
            .and_then(|value| value.to_str().ok()),
        Some("Bearer opaque-token")
    );
    assert_eq!(
        request
            .headers
            .get("origin")
            .and_then(|value| value.to_str().ok()),
        Some(WEB_ORIGIN)
    );
    assert_eq!(
        request
            .headers
            .get("x-rakazo-space-id")
            .and_then(|value| value.to_str().ok()),
        Some("space-1")
    );
    assert_eq!(
        request
            .headers
            .get(CLIENT_BUILD_HEADER)
            .and_then(|value| value.to_str().ok()),
        Some("web/20261022093015")
    );
    assert_eq!(
        request
            .headers
            .get(AUTH_SIDECAR_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok()),
        Some(TOKEN)
    );
    assert_eq!(
        request
            .headers
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    assert_eq!(
        request
            .headers
            .get("content-length")
            .and_then(|value| value.to_str().ok()),
        Some("0")
    );
}

async fn start_presets(reply: StubReply) -> (TestServer, TestServer, Arc<Mutex<Vec<Recorded>>>) {
    let (stub, seen) = start_stub(reply).await;
    let state = PresetsState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
    )
    .unwrap();
    let app = presets_router(state);
    let server = TestServer::start(app).await;
    (server, stub, seen)
}

struct Reply {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

async fn post(base: &str, path: &str, headers: &[(&str, &str)], body: Vec<u8>) -> Reply {
    let response = reqwest::Client::new()
        .post(format!("{base}{path}"))
        .headers(
            headers
                .iter()
                .fold(HeaderMap::new(), |mut map, (name, value)| {
                    map.append(
                        HeaderName::from_bytes(name.as_bytes()).unwrap(),
                        HeaderValue::from_str(value).unwrap(),
                    );
                    map
                }),
        )
        .body(body)
        .send()
        .await
        .unwrap();
    Reply {
        status: response.status().as_u16(),
        headers: response.headers().clone(),
        body: response.bytes().await.unwrap().to_vec(),
    }
}

async fn raw_post(base: &str, path: &str, headers: &[(&str, &str)]) -> Reply {
    let address = base.strip_prefix("http://").unwrap();
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut request = format!("POST {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.unwrap();
    parse_raw(&bytes)
}

fn parse_raw(bytes: &[u8]) -> Reply {
    let split = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("an HTTP response has a header terminator");
    let head = String::from_utf8_lossy(&bytes[..split]);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
        .expect("a status line");
    let mut headers = HeaderMap::new();
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        headers.append(
            HeaderName::from_bytes(name.trim().as_bytes()).unwrap(),
            HeaderValue::from_str(value.trim()).unwrap(),
        );
    }
    Reply {
        status,
        headers,
        body: bytes[split + 4..].to_vec(),
    }
}

fn header_value(response: &Reply, name: &str) -> Option<String> {
    response
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

#[tokio::test]
async fn router_without_a_sidecar_token_does_not_mount_the_route() {
    let health = HealthState::new(
        None,
        Arc::new(Degraded::new(&Url::parse("http://127.0.0.1:1").unwrap()).unwrap()),
    );
    let claims = ClaimsState::new(Claims::new(|| async { Ok(Vec::new()) }));
    let app = rakazo_api_health::router_with_routes(health, claims, None, None, None, None, None);
    let server = TestServer::start(app).await;

    let response = post(&server.base, SOURCE_PRESETS_PATH, &[], Vec::new()).await;
    assert_eq!(response.status, 404);
    let health = reqwest::Client::new()
        .get(format!("{}/health", server.base))
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), 200);
}

#[tokio::test]
async fn route_serves_node_success_bytes_and_preserves_headers() {
    let (route, _stub, _) = start_presets(actor_reply()).await;
    let response = post(
        &route.base,
        SOURCE_PRESETS_PATH,
        &[("origin", WEB_ORIGIN), ("cookie", "session_token=opaque")],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(response.status, 200);
    assert_eq!(response.body, FIXTURE.as_bytes());
    assert_eq!(
        header_value(&response, "content-type").as_deref(),
        Some("application/json")
    );
    assert_eq!(
        header_value(&response, "cache-control").as_deref(),
        Some("no-store")
    );
    assert_eq!(
        header_value(&response, "access-control-allow-origin").as_deref(),
        Some(WEB_ORIGIN)
    );
    assert_eq!(
        header_value(&response, "access-control-allow-credentials").as_deref(),
        Some("true")
    );
    assert_eq!(
        header_value(&response, "access-control-expose-headers").as_deref(),
        Some(SERVER_BUILD_HEADER)
    );
    assert_eq!(
        header_value(&response, SERVER_BUILD_HEADER).as_deref(),
        Some("20261022093015")
    );
    let cookies: Vec<_> = response
        .headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    assert_eq!(
        cookies,
        [
            "session_token=one; Path=/; HttpOnly",
            "session_data=two; Path=/; HttpOnly"
        ]
    );
}

#[tokio::test]
async fn route_answers_actor_null_with_node_401_and_keeps_renewal() {
    let mut reply = StubReply::new(200, r#"{"actor":null}"#)
        .header(SERVER_BUILD_HEADER, "20261022093015")
        .header("set-cookie", "session_token=renewed; Path=/; HttpOnly");
    reply = reply.header("retry-after", "9");
    let (route, _stub, _) = start_presets(reply).await;
    let response = post(&route.base, SOURCE_PRESETS_PATH, &[], Vec::new()).await;
    assert_eq!(response.status, 401);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        r#"{"json":{"defined":false,"code":"UNAUTHORIZED","status":401,"message":"Unauthorized"}}"#
    );
    assert_eq!(
        header_value(&response, "cache-control").as_deref(),
        Some("no-store")
    );
    assert_eq!(
        header_value(&response, SERVER_BUILD_HEADER).as_deref(),
        Some("20261022093015")
    );
    assert_eq!(
        header_value(&response, "set-cookie").as_deref(),
        Some("session_token=renewed; Path=/; HttpOnly")
    );
}

#[tokio::test]
async fn route_refusal_envelopes_match_node() {
    for (status, expected) in [
        (403, r#"{"error":"Request origin is not allowed."}"#),
        (
            426,
            r#"{"json":{"defined":false,"code":"CLIENT_UPDATE_REQUIRED","status":426,"message":"Update required"}}"#,
        ),
        (
            500,
            r#"{"json":{"defined":false,"code":"INTERNAL_SERVER_ERROR","status":500,"message":"Internal server error"}}"#,
        ),
        (
            503,
            // Node's session lookup fails outside oRPC, so Hono answers plain text.
            "Service Unavailable",
        ),
    ] {
        let (route, _stub, _) = start_presets(StubReply::new(status, "ignored")).await;
        let response = post(&route.base, SOURCE_PRESETS_PATH, &[], Vec::new()).await;
        assert_eq!(response.status, status, "sidecar status {status}");
        assert_eq!(std::str::from_utf8(&response.body).unwrap(), expected);
        assert_eq!(
            header_value(&response, "cache-control").as_deref(),
            Some("no-store")
        );
        if status == 503 {
            assert_eq!(
                header_value(&response, "content-type").as_deref(),
                Some("text/plain; charset=UTF-8")
            );
            assert_eq!(header_value(&response, "retry-after").as_deref(), Some("5"));
        } else {
            assert_eq!(
                header_value(&response, "content-type").as_deref(),
                Some("application/json")
            );
            assert_eq!(header_value(&response, "retry-after"), None);
        }
    }
}

#[tokio::test]
async fn route_answers_a_sidecar_outage_with_retry_after() {
    let token = AuthSidecarToken::new(TOKEN).unwrap();
    let auth = AuthClient::with_timeout(
        Url::parse("http://127.0.0.1:1/internal/auth/session").unwrap(),
        token,
        Duration::from_secs(1),
    )
    .unwrap();
    let state = PresetsState::with_limits(auth, WEB_ORIGIN, 16 * 1024 * 1024, 10).unwrap();
    let route = TestServer::start(presets_router(state)).await;
    let response = post(&route.base, SOURCE_PRESETS_PATH, &[], Vec::new()).await;
    assert_eq!(response.status, 503);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        "Service Unavailable"
    );
    assert_eq!(
        header_value(&response, "content-type").as_deref(),
        Some("text/plain; charset=UTF-8")
    );
    assert_eq!(header_value(&response, "retry-after").as_deref(), Some("5"));
}

#[tokio::test]
async fn route_answers_a_malformed_sidecar_reply_with_503() {
    let (route, _stub, _) = start_presets(StubReply::new(200, "not json")).await;
    let response = post(&route.base, SOURCE_PRESETS_PATH, &[], Vec::new()).await;
    assert_eq!(response.status, 503);
    assert_eq!(header_value(&response, "retry-after").as_deref(), Some("5"));
}

#[tokio::test]
async fn route_limits_a_signed_in_body_but_not_a_signed_out_one() {
    let (route, stub, seen) = start_presets(actor_reply()).await;
    let response = raw_post(
        &route.base,
        SOURCE_PRESETS_PATH,
        &[("content-length", "17000000")],
    )
    .await;
    assert_eq!(response.status, 413);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        r#"{"error":"Request body is too large. Upload limit: 10 MiB per file."}"#
    );
    assert_eq!(seen.lock().await.len(), 1);

    let (stub_null, _) = start_stub(StubReply::new(200, r#"{"actor":null}"#)).await;
    let state = PresetsState::with_limits(
        auth_client(&stub_null.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
    )
    .unwrap();
    let signed_out = TestServer::start(presets_router(state)).await;
    let response = raw_post(
        &signed_out.base,
        SOURCE_PRESETS_PATH,
        &[("content-length", "17000000")],
    )
    .await;
    assert_eq!(response.status, 401);
    drop(stub);
}

#[tokio::test]
async fn route_limits_a_small_streamed_body_too() {
    let (stub, _) = start_stub(actor_reply()).await;
    let state = PresetsState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        64,
        10,
    )
    .unwrap();
    let route = TestServer::start(presets_router(state)).await;
    let response = post(
        &route.base,
        SOURCE_PRESETS_PATH,
        &[],
        "x".repeat(200).into_bytes(),
    )
    .await;
    assert_eq!(response.status, 413);
}

#[tokio::test]
async fn route_serves_only_the_two_exact_targets_and_post() {
    let (route, _stub, _) = start_presets(actor_reply()).await;
    let client = reqwest::Client::new();
    for (method, path) in [
        (reqwest::Method::GET, SOURCE_PRESETS_PATH),
        (reqwest::Method::PUT, SOURCE_PRESETS_PATH),
        (reqwest::Method::PATCH, SOURCE_PRESETS_PATH),
        (reqwest::Method::DELETE, SOURCE_PRESETS_PATH),
        (reqwest::Method::HEAD, SOURCE_PRESETS_PATH),
        (reqwest::Method::OPTIONS, SOURCE_PRESETS_PATH),
        (reqwest::Method::POST, "/rpc/capabilities/sourcePresetsX"),
        (reqwest::Method::POST, "/rpc/me"),
    ] {
        let response = client
            .request(method.clone(), format!("{}{path}", route.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 404, "{method} {path}");
    }

    let trailing = post(
        &route.base,
        "/rpc/capabilities/sourcePresets/",
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(trailing.status, 200);
    assert_eq!(trailing.body, FIXTURE.as_bytes());
}

async fn start_presets_with_origin(web_origin: &str) -> (TestServer, TestServer) {
    let (stub, _) = start_stub(actor_reply()).await;
    let state = PresetsState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        web_origin,
        16 * 1024 * 1024,
        10,
    )
    .unwrap();
    (TestServer::start(presets_router(state)).await, stub)
}

#[tokio::test]
async fn route_cors_normalizes_origins_and_trusts_loopback_twins() {
    for (configured, incoming, expected) in [
        (
            "https://app.example.test:443",
            "https://app.example.test",
            Some("https://app.example.test"),
        ),
        (
            "https://APP.EXAMPLE.TEST",
            "https://app.example.test",
            Some("https://app.example.test"),
        ),
        (
            "https://app.example.test/some/path",
            "https://app.example.test",
            Some("https://app.example.test"),
        ),
        (
            "https://app.example.test",
            "https://APP.EXAMPLE.TEST:443",
            Some("https://APP.EXAMPLE.TEST:443"),
        ),
        (
            "http://localhost:5173",
            "http://127.0.0.1:5173",
            Some("http://127.0.0.1:5173"),
        ),
        (
            "http://127.0.0.1:5173",
            "http://localhost:5173",
            Some("http://localhost:5173"),
        ),
        (
            "http://localhost:5173",
            "http://[::1]:5173",
            Some("http://[::1]:5173"),
        ),
        (
            "http://[::1]:5173",
            "http://127.0.0.1:5173",
            Some("http://127.0.0.1:5173"),
        ),
    ] {
        let (route, _stub) = start_presets_with_origin(configured).await;
        let response = post(
            &route.base,
            SOURCE_PRESETS_PATH,
            &[("origin", incoming)],
            Vec::new(),
        )
        .await;
        assert_eq!(
            header_value(&response, "access-control-allow-origin").as_deref(),
            expected,
            "configured {configured}, incoming {incoming}"
        );
    }

    for (configured, incoming) in [
        ("https://app.example.test", "https://www.example.test"),
        ("http://localhost:5173", "http://localhost:19006"),
        ("http://localhost:5173", "https://localhost:5173"),
    ] {
        let (route, _stub) = start_presets_with_origin(configured).await;
        let response = post(
            &route.base,
            SOURCE_PRESETS_PATH,
            &[("origin", incoming)],
            Vec::new(),
        )
        .await;
        assert_eq!(
            header_value(&response, "access-control-allow-origin"),
            None,
            "configured {configured}, incoming {incoming}"
        );
    }
}

#[tokio::test]
async fn route_cors_names_the_configured_web_origin() {
    let (route, _stub, _) = start_presets(actor_reply()).await;
    let none = post(&route.base, SOURCE_PRESETS_PATH, &[], Vec::new()).await;
    assert_eq!(
        header_value(&none, "access-control-allow-origin").as_deref(),
        Some(WEB_ORIGIN)
    );

    let trusted = post(
        &route.base,
        SOURCE_PRESETS_PATH,
        &[("origin", WEB_ORIGIN)],
        Vec::new(),
    )
    .await;
    assert_eq!(
        header_value(&trusted, "access-control-allow-origin").as_deref(),
        Some(WEB_ORIGIN)
    );

    let untrusted = post(
        &route.base,
        SOURCE_PRESETS_PATH,
        &[("origin", "https://www.example.test")],
        Vec::new(),
    )
    .await;
    assert_eq!(
        header_value(&untrusted, "access-control-allow-origin"),
        None
    );

    let native = post(
        &route.base,
        SOURCE_PRESETS_PATH,
        &[("origin", "rakazo://")],
        Vec::new(),
    )
    .await;
    assert_eq!(
        header_value(&native, "access-control-allow-origin").as_deref(),
        Some("rakazo://")
    );
}

#[tokio::test]
async fn route_never_echoes_the_sidecar_token() {
    for reply in [
        actor_reply(),
        StubReply::new(200, r#"{"actor":null}"#),
        StubReply::new(403, r#"{"refusal":"origin"}"#),
        StubReply::new(426, r#"{"refusal":"client_update"}"#),
        StubReply::new(500, r#"{"refusal":"error"}"#),
        StubReply::new(503, r#"{"refusal":"outage"}"#),
    ] {
        let (route, _stub, _) = start_presets(reply).await;
        let response = post(&route.base, SOURCE_PRESETS_PATH, &[], Vec::new()).await;
        let all = format!(
            "{:?}{}",
            response.headers,
            String::from_utf8_lossy(&response.body)
        );
        assert!(!all.contains(TOKEN), "{all}");
    }
}
