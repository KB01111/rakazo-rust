//! HTTP proof for the authenticated `availability.chooseForSpace` route.
//!
//! The batch placement is injected, so these cases need no PostgreSQL. A local stub sidecar stands
//! in for Node's private session verifier. They pin Node's exact success bytes and field order,
//! the captured validation, NOT_FOUND, and CONFLICT envelopes, the shared refusal envelopes, the
//! body ceiling, CORS/build/renewal/no-store headers, the exact path and method boundary, the
//! sanitized database failure, and that one request is one batch placement.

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
    SERVER_BUILD_HEADER,
};
use rakazo_api_health::availability::AvailabilityKind;
use rakazo_api_health::availability_choose::{
    AVAILABILITY_CHOOSE_PATH, AvailabilityChooseState, ChoicePlacement, ChooseRequest, ChosenItem,
    router as choose_router,
};
use rakazo_api_health::availability_place::SetError;
use rakazo_api_health::config::AuthSidecarToken;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use url::Url;

const TOKEN: &str = "synthetic-auth-sidecar-token-0123456789";
const WEB_ORIGIN: &str = "https://app.example.test";
const ACTOR_BODY: &str = r#"{"actor":{"userId":"user-1","spaceId":"actor-space","email":"owner@example.test","isDeploymentOwner":false},"sessionId":"session-1"}"#;
const SUCCESS_BODY: &str = r#"{"json":{"ok":true}}"#;
const VALID_INPUT: &str = r#"{"json":{"spaceId":"space-b","items":[{"kind":"skill","id":"skill-1"},{"kind":"install","id":"install-1"}]}}"#;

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
}

impl StubReply {
    fn new(status: u16, body: &str) -> Self {
        Self {
            status,
            body: body.as_bytes().to_vec(),
            headers: Vec::new(),
        }
    }

    fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }
}

#[derive(Clone, Debug)]
struct Recorded {
    headers: HeaderMap,
}

#[derive(Clone)]
struct StubState {
    reply: StubReply,
    seen: Arc<Mutex<Vec<Recorded>>>,
}

async fn stub_handler(State(state): State<StubState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let _ = axum::body::to_bytes(body, 1_000_000).await;
    state.seen.lock().await.push(Recorded {
        headers: parts.headers,
    });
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

fn recording_choice() -> (ChoicePlacement, Arc<Mutex<Vec<ChooseRequest>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let capture = Arc::clone(&seen);
    let choice = ChoicePlacement::new(move |request| {
        let capture = Arc::clone(&capture);
        async move {
            capture.lock().await.push(request);
            Ok(())
        }
    });
    (choice, seen)
}

fn failing_choice<F>(make: F) -> ChoicePlacement
where
    F: Fn() -> SetError + Send + Sync + 'static,
{
    let make = Arc::new(make);
    ChoicePlacement::new(move |_request| {
        let make = Arc::clone(&make);
        async move { Err(make()) }
    })
}

async fn start_choose(
    reply: StubReply,
    choice: ChoicePlacement,
) -> (TestServer, TestServer, Arc<Mutex<Vec<Recorded>>>) {
    let (stub, seen) = start_stub(reply).await;
    let state = AvailabilityChooseState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
        choice,
    )
    .unwrap();
    (TestServer::start(choose_router(state)).await, stub, seen)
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

async fn post_json(base: &str, body: &str) -> Reply {
    post(
        base,
        AVAILABILITY_CHOOSE_PATH,
        &[("content-type", "application/json")],
        body.as_bytes().to_vec(),
    )
    .await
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

fn header_value_of(response: &Reply, name: &str) -> Option<String> {
    response
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

fn large_input() -> String {
    let items: Vec<_> = (0..501)
        .map(|index| json!({"kind": "skill", "id": format!("id-{index}")}))
        .collect();
    json!({"json": {"spaceId": "space-b", "items": items}}).to_string()
}

#[tokio::test]
async fn route_serves_node_success_bytes_and_preserves_headers() {
    let (choice, seen) = recording_choice();
    let (route, _stub, _) = start_choose(actor_reply(), choice).await;
    let response = post(
        &route.base,
        AVAILABILITY_CHOOSE_PATH,
        &[
            ("origin", WEB_ORIGIN),
            ("cookie", "session_token=opaque"),
            ("content-type", "application/json"),
        ],
        VALID_INPUT.as_bytes().to_vec(),
    )
    .await;
    assert_eq!(response.status, 200);
    assert_eq!(std::str::from_utf8(&response.body).unwrap(), SUCCESS_BODY);
    assert_eq!(
        header_value_of(&response, "content-type").as_deref(),
        Some("application/json")
    );
    assert_eq!(
        header_value_of(&response, "cache-control").as_deref(),
        Some("no-store")
    );
    assert_eq!(
        header_value_of(&response, "access-control-allow-origin").as_deref(),
        Some(WEB_ORIGIN)
    );
    assert_eq!(
        header_value_of(&response, "access-control-allow-credentials").as_deref(),
        Some("true")
    );
    assert_eq!(
        header_value_of(&response, "access-control-expose-headers").as_deref(),
        Some(SERVER_BUILD_HEADER)
    );
    assert_eq!(
        header_value_of(&response, SERVER_BUILD_HEADER).as_deref(),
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

    let seen = seen.lock().await;
    assert_eq!(seen.len(), 1, "one request must be one batch placement");
    assert_eq!(seen[0].user_id, "user-1");
    assert_eq!(seen[0].space_id, "space-b");
    assert_eq!(seen[0].actor_space_id, "actor-space");
    assert_eq!(
        seen[0].items,
        [
            ChosenItem {
                kind: AvailabilityKind::Skill,
                id: "skill-1".to_string()
            },
            ChosenItem {
                kind: AvailabilityKind::Install,
                id: "install-1".to_string()
            }
        ]
    );
}

#[tokio::test]
async fn route_matches_node_validation_envelopes() {
    let (choice, _) = recording_choice();
    let (route, _stub, _) = start_choose(actor_reply(), choice).await;
    let cases = [
        (
            "missing spaceId",
            json!({"json": {"items": []}}).to_string(),
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["spaceId"],"message":"Invalid input: expected string, received undefined"}]}}}"#,
        ),
        (
            "empty spaceId",
            json!({"json": {"spaceId": "", "items": []}}).to_string(),
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["spaceId"],"message":"Too small: expected string to have >=1 characters"}]}}}"#,
        ),
        (
            "missing items",
            json!({"json": {"spaceId": "space-b"}}).to_string(),
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"array","code":"invalid_type","path":["items"],"message":"Invalid input: expected array, received undefined"}]}}}"#,
        ),
        (
            "entry number",
            json!({"json": {"spaceId": "space-b", "items": [5]}}).to_string(),
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":["items",0],"message":"Invalid input: expected object, received number"}]}}}"#,
        ),
        (
            "bad kind and empty id",
            json!({"json": {"spaceId": "space-b", "items": [{"kind": "nope", "id": ""}]}})
                .to_string(),
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["skill","mcpServer","install"],"path":["items",0,"kind"],"message":"Invalid option: expected one of \"skill\"|\"mcpServer\"|\"install\""},{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["items",0,"id"],"message":"Too small: expected string to have >=1 characters"}]}}}"#,
        ),
        (
            "too many items",
            large_input(),
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"array","code":"too_big","maximum":500,"inclusive":true,"path":["items"],"message":"Too big: expected array to have <=500 items"}]}}}"#,
        ),
        (
            "no envelope",
            json!({"spaceId": "space-b", "items": []}).to_string(),
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received undefined"}]}}}"#,
        ),
        (
            "malformed",
            "not json".to_string(),
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Malformed request. Ensure the request body is properly formatted and the 'Content-Type' header is set correctly."}}"#,
        ),
    ];
    for (label, body, expected) in cases {
        let response = post_json(&route.base, &body).await;
        assert_eq!(response.status, 400, "{label}");
        assert_eq!(
            std::str::from_utf8(&response.body).unwrap(),
            expected,
            "{label}"
        );
    }

    // oRPC reads a non-JSON content type as no input rather than as malformed JSON.
    let text = post(
        &route.base,
        AVAILABILITY_CHOOSE_PATH,
        &[("content-type", "text/plain")],
        VALID_INPUT.as_bytes().to_vec(),
    )
    .await;
    assert_eq!(text.status, 400);
    assert!(
        std::str::from_utf8(&text.body)
            .unwrap()
            .contains(r#""message":"Invalid input: expected object, received undefined""#)
    );
}

#[tokio::test]
async fn route_matches_orpc_content_type_decoding() {
    let (choice, seen) = recording_choice();
    let (route, _stub, _) = start_choose(actor_reply(), choice).await;
    let body = VALID_INPUT.as_bytes().to_vec();

    // A missing Content-Type is JSON in oRPC.
    let missing = post(&route.base, AVAILABILITY_CHOOSE_PATH, &[], body.clone()).await;
    assert_eq!(missing.status, 200);
    assert_eq!(std::str::from_utf8(&missing.body).unwrap(), SUCCESS_BODY);

    // The prefix check is case-sensitive, so this body is not JSON and is no input.
    let mixed = post(
        &route.base,
        AVAILABILITY_CHOOSE_PATH,
        &[("content-type", "Application/JSON")],
        body.clone(),
    )
    .await;
    assert_eq!(mixed.status, 400);
    assert!(
        std::str::from_utf8(&mixed.body)
            .unwrap()
            .contains(r#""expected":"object""#)
    );

    // Any value that starts with `application/json` is parsed as JSON, including this one.
    let patch = post(
        &route.base,
        AVAILABILITY_CHOOSE_PATH,
        &[("content-type", "application/json-patch+json")],
        body,
    )
    .await;
    assert_eq!(patch.status, 200);
    assert_eq!(std::str::from_utf8(&patch.body).unwrap(), SUCCESS_BODY);
    assert_eq!(seen.lock().await.len(), 2);
}

#[tokio::test]
async fn route_maps_not_found_and_name_conflicts_to_node_envelopes() {
    type ErrorCase = (fn() -> SetError, u16, &'static str);
    let cases: [ErrorCase; 3] = [
        (
            || SetError::NotFound,
            404,
            r#"{"json":{"defined":false,"code":"NOT_FOUND","status":404,"message":"Not Found"}}"#,
        ),
        (
            || SetError::SkillNameTaken,
            409,
            r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"A skill with that name already exists in one of these spaces."}}"#,
        ),
        (
            || SetError::ServerNameTaken,
            409,
            r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"An MCP server with that name already exists in one of these spaces."}}"#,
        ),
    ];
    for (make, status, expected) in cases {
        let (route, _stub, _) = start_choose(actor_reply(), failing_choice(make)).await;
        let response = post_json(&route.base, VALID_INPUT).await;
        assert_eq!(response.status, status);
        assert_eq!(std::str::from_utf8(&response.body).unwrap(), expected);
    }
}

#[tokio::test]
async fn route_maps_a_database_outage_to_node_service_unavailable() {
    let secret = "synthetic-connection-detail";
    let choice = failing_choice(move || {
        SetError::Database(sqlx::Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            secret,
        )))
    });
    let (route, _stub, _) = start_choose(actor_reply(), choice).await;
    let response = post_json(&route.base, VALID_INPUT).await;
    assert_eq!(response.status, 503);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        r#"{"json":{"defined":false,"code":"SERVICE_UNAVAILABLE","status":503,"message":"Service Unavailable"}}"#
    );
    assert_eq!(
        header_value_of(&response, "retry-after").as_deref(),
        Some("5")
    );
    assert!(!String::from_utf8_lossy(&response.body).contains(secret));
}

#[tokio::test]
async fn route_maps_other_database_failures_to_a_sanitized_500() {
    let secret = "synthetic-driver-detail";
    let choice =
        failing_choice(move || SetError::Database(sqlx::Error::Protocol(secret.to_string())));
    let (route, _stub, _) = start_choose(actor_reply(), choice).await;
    let response = post_json(&route.base, VALID_INPUT).await;
    assert_eq!(response.status, 500);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        r#"{"json":{"defined":false,"code":"INTERNAL_SERVER_ERROR","status":500,"message":"Internal server error"}}"#
    );
    let body = String::from_utf8_lossy(&response.body);
    assert!(!body.contains(secret));
    assert!(!body.to_lowercase().contains("postgres"));
}

#[tokio::test]
async fn route_refusal_envelopes_match_node() {
    for (sidecar_status, sidecar_body, status, expected) in [
        (
            200,
            r#"{"actor":null}"#,
            401,
            r#"{"json":{"defined":false,"code":"UNAUTHORIZED","status":401,"message":"Unauthorized"}}"#,
        ),
        (
            403,
            "ignored",
            403,
            r#"{"error":"Request origin is not allowed."}"#,
        ),
        (
            426,
            "ignored",
            426,
            r#"{"json":{"defined":false,"code":"CLIENT_UPDATE_REQUIRED","status":426,"message":"Update required"}}"#,
        ),
        (
            500,
            "ignored",
            500,
            r#"{"json":{"defined":false,"code":"INTERNAL_SERVER_ERROR","status":500,"message":"Internal server error"}}"#,
        ),
        (
            503,
            "ignored",
            503,
            // Node's session lookup fails outside oRPC, so Hono answers plain text.
            "Service Unavailable",
        ),
    ] {
        let (choice, _) = recording_choice();
        let (route, _stub, _) =
            start_choose(StubReply::new(sidecar_status, sidecar_body), choice).await;
        let response = post_json(&route.base, VALID_INPUT).await;
        assert_eq!(response.status, status, "sidecar status {sidecar_status}");
        assert_eq!(std::str::from_utf8(&response.body).unwrap(), expected);
        if status == 503 {
            assert_eq!(
                header_value_of(&response, "content-type").as_deref(),
                Some("text/plain; charset=UTF-8")
            );
            assert_eq!(
                header_value_of(&response, "retry-after").as_deref(),
                Some("5")
            );
        } else {
            assert_eq!(
                header_value_of(&response, "content-type").as_deref(),
                Some("application/json")
            );
            assert_eq!(header_value_of(&response, "retry-after"), None);
        }
    }
}

#[tokio::test]
async fn route_limits_a_signed_in_body_but_not_a_signed_out_one() {
    let (choice, _) = recording_choice();
    let (route, _stub, _) = start_choose(actor_reply(), choice).await;
    let response = raw_post(
        &route.base,
        AVAILABILITY_CHOOSE_PATH,
        &[("content-length", "17000000")],
    )
    .await;
    assert_eq!(response.status, 413);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        r#"{"error":"Request body is too large. Upload limit: 10 MiB per file."}"#
    );

    let (choice, _) = recording_choice();
    let (stub, _) = start_stub(StubReply::new(200, r#"{"actor":null}"#)).await;
    let state = AvailabilityChooseState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
        choice,
    )
    .unwrap();
    let signed_out = TestServer::start(choose_router(state)).await;
    let response = raw_post(
        &signed_out.base,
        AVAILABILITY_CHOOSE_PATH,
        &[("content-length", "17000000")],
    )
    .await;
    assert_eq!(response.status, 401);
}

#[tokio::test]
async fn route_serves_only_the_exact_target_and_post() {
    let (choice, _) = recording_choice();
    let (route, _stub, _) = start_choose(actor_reply(), choice).await;
    let client = reqwest::Client::new();
    for (method, path) in [
        (reqwest::Method::GET, AVAILABILITY_CHOOSE_PATH),
        (reqwest::Method::PUT, AVAILABILITY_CHOOSE_PATH),
        (reqwest::Method::PATCH, AVAILABILITY_CHOOSE_PATH),
        (reqwest::Method::DELETE, AVAILABILITY_CHOOSE_PATH),
        (reqwest::Method::HEAD, AVAILABILITY_CHOOSE_PATH),
        (reqwest::Method::OPTIONS, AVAILABILITY_CHOOSE_PATH),
        (reqwest::Method::POST, "/rpc/availability/chooseForSpace/"),
        (reqwest::Method::POST, "/rpc/availability/chooseForSpac"),
        (reqwest::Method::POST, "/rpc/availability/chooseForSpaceX"),
        (reqwest::Method::POST, "/RPC/availability/chooseForSpace"),
        (reqwest::Method::POST, "/rpc/me"),
    ] {
        let response = client
            .request(method.clone(), format!("{}{path}", route.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 404, "{method} {path}");
    }

    for path in [
        "/rpc/availability%2FchooseForSpace",
        "/rpc/availability/chooseForSpace%2F",
        "/rpc/availabilit%79/chooseForSpace",
    ] {
        let response = raw_post(&route.base, path, &[]).await;
        assert_eq!(response.status, 404, "{path}");
    }
}

#[tokio::test]
async fn route_rejects_an_oversized_streamed_body() {
    let (choice, _) = recording_choice();
    let (stub, _) = start_stub(actor_reply()).await;
    let state = AvailabilityChooseState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        64,
        10,
        choice,
    )
    .unwrap();
    let route = TestServer::start(choose_router(state)).await;
    let response = post(
        &route.base,
        AVAILABILITY_CHOOSE_PATH,
        &[("content-type", "application/json")],
        "x".repeat(200).into_bytes(),
    )
    .await;
    assert_eq!(response.status, 413);
}

#[tokio::test]
async fn router_without_a_sidecar_token_does_not_mount_the_route() {
    use rakazo_api_health::claims::{Claims, ClaimsState};
    use rakazo_api_health::degraded::Degraded;
    use rakazo_api_health::health::HealthState;

    let health = HealthState::new(
        None,
        Arc::new(Degraded::new(&Url::parse("http://127.0.0.1:1").unwrap()).unwrap()),
    );
    let claims = ClaimsState::new(Claims::new(|| async { Ok(Vec::new()) }));
    let app = rakazo_api_health::router_with_routes(health, claims, None, None, None, None, None);
    let server = TestServer::start(app).await;
    let response = post_json(&server.base, VALID_INPUT).await;
    assert_eq!(response.status, 404);
}

#[tokio::test]
async fn route_never_echoes_the_sidecar_token() {
    let (choice, _) = recording_choice();
    let (route, _stub, _) = start_choose(actor_reply(), choice).await;
    let response = post_json(&route.base, VALID_INPUT).await;
    let all = format!(
        "{:?}{}",
        response.headers,
        String::from_utf8_lossy(&response.body)
    );
    assert!(!all.contains(TOKEN), "{all}");

    let (stub, seen) = start_stub(actor_reply()).await;
    let state = AvailabilityChooseState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
        recording_choice().0,
    )
    .unwrap();
    let route = TestServer::start(choose_router(state)).await;
    let _ = post_json(&route.base, VALID_INPUT).await;
    let seen = seen.lock().await;
    assert_eq!(
        seen[0]
            .headers
            .get(AUTH_SIDECAR_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok()),
        Some(TOKEN)
    );
    assert_eq!(
        seen[0]
            .headers
            .get(CLIENT_BUILD_HEADER)
            .and_then(|value| value.to_str().ok()),
        None
    );
}
