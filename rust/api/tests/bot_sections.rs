//! HTTP proof for the authenticated `botSections` routes.
//!
//! The store is injected, so these cases need no PostgreSQL. A local stub sidecar stands in for
//! Node's private session verifier. They pin Node's exact success bytes and field order, the empty
//! list, the captured validation envelopes, the NOT_FOUND and CONFLICT envelopes, the shared
//! refusal envelopes, the body ceiling, CORS/build/renewal/no-store headers, the exact path and
//! method boundary, and the token non-echo.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use rakazo_api_health::auth::{
    AUTH_SIDECAR_PATH, AUTH_SIDECAR_TOKEN_HEADER, AuthClient, CLIENT_BUILD_HEADER,
    SERVER_BUILD_HEADER,
};
use rakazo_api_health::bot_sections::{
    BOT_SECTIONS_CREATE_PATH, BOT_SECTIONS_LIST_PATH, BOT_SECTIONS_REMOVE_PATH,
    BOT_SECTIONS_UPDATE_PATH, BotSection, BotSectionsState, CreateSectionRequest,
    RemoveSectionRequest, RemovedSection, SectionError, SectionStore, UpdateSectionRequest,
    router as sections_router,
};
use rakazo_api_health::config::AuthSidecarToken;
use rakazo_api_health::roster::RosterSignal;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use url::Url;

const TOKEN: &str = "synthetic-auth-sidecar-token-0123456789";
const WEB_ORIGIN: &str = "https://app.example.test";
const ACTOR_BODY: &str = r#"{"actor":{"userId":"user-1","spaceId":"space-1","email":"owner@example.test","isDeploymentOwner":false},"sessionId":"session-1"}"#;
const SECTION: &str = r#"{"json":{"id":"section-1","name":"Work","position":2,"createdAt":"2026-01-01T00:00:00.123Z","updatedAt":"2026-01-02T03:04:05.678Z"}}"#;
const LIST_BODY: &str = r#"{"json":[{"id":"section-1","name":"Work","position":2,"createdAt":"2026-01-01T00:00:00.123Z","updatedAt":"2026-01-02T03:04:05.678Z"},{"id":"section-2","name":"Later","position":3,"createdAt":"2026-01-01T00:00:00.500Z","updatedAt":"2026-01-01T00:00:00.500Z"}]}"#;
const CREATE_INPUT: &str = r#"{"json":{"botId":"bot-1","name":"  New Section  "}}"#;
const UPDATE_INPUT: &str = r#"{"json":{"sectionId":"section-1","name":"Renamed"}}"#;
const REMOVE_INPUT: &str = r#"{"json":{"sectionId":"section-1"}}"#;
const NOT_FOUND_BODY: &str =
    r#"{"json":{"defined":false,"code":"NOT_FOUND","status":404,"message":"Resource not found"}}"#;
const CONFLICT_BODY: &str = r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"Section name already used"}}"#;
const DELETING_BODY: &str = r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"Space deletion is already in progress"}}"#;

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

#[derive(Clone, Default)]
struct Calls {
    list: Vec<(String, String)>,
    create: Vec<CreateSectionRequest>,
    update: Vec<UpdateSectionRequest>,
    remove: Vec<RemoveSectionRequest>,
}

type Captured = Arc<Mutex<Calls>>;

fn section() -> BotSection {
    BotSection {
        id: "section-1".to_string(),
        name: "Work".to_string(),
        position: 2,
        created_at: "2026-01-01T00:00:00.123Z".to_string(),
        updated_at: "2026-01-02T03:04:05.678Z".to_string(),
    }
}

/// A store that answers successes and records every call.
fn ok_store() -> (SectionStore, Captured) {
    let calls = Arc::new(Mutex::new(Calls::default()));
    let list_calls = Arc::clone(&calls);
    let create_calls = Arc::clone(&calls);
    let update_calls = Arc::clone(&calls);
    let remove_calls = Arc::clone(&calls);
    let store = SectionStore::new(
        move |space_id, user_id| {
            let list_calls = Arc::clone(&list_calls);
            async move {
                list_calls.lock().await.list.push((space_id, user_id));
                Ok(vec![
                    section(),
                    BotSection {
                        id: "section-2".to_string(),
                        name: "Later".to_string(),
                        position: 3,
                        created_at: "2026-01-01T00:00:00.500Z".to_string(),
                        updated_at: "2026-01-01T00:00:00.500Z".to_string(),
                    },
                ])
            }
        },
        move |request| {
            let create_calls = Arc::clone(&create_calls);
            async move {
                create_calls.lock().await.create.push(request);
                Ok(section())
            }
        },
        move |request| {
            let update_calls = Arc::clone(&update_calls);
            async move {
                update_calls.lock().await.update.push(request);
                Ok(section())
            }
        },
        move |request| {
            let remove_calls = Arc::clone(&remove_calls);
            async move {
                remove_calls.lock().await.remove.push(request);
                Ok(RemovedSection {
                    id: "section-1".to_string(),
                    released_bots: 1,
                    released_groups: 2,
                })
            }
        },
    );
    (store, calls)
}

/// A store with a fixed answer for every operation.
fn error_store(make: impl Fn() -> SectionError + Send + Sync + Clone + 'static) -> SectionStore {
    let list_error = make.clone();
    let create_error = make.clone();
    let update_error = make.clone();
    let remove_error = make;
    SectionStore::new(
        move |_space, _user| {
            let error = list_error();
            async move { Err(error) }
        },
        move |_request| {
            let error = create_error();
            async move { Err(error) }
        },
        move |_request| {
            let error = update_error();
            async move { Err(error) }
        },
        move |_request| {
            let error = remove_error();
            async move { Err(error) }
        },
    )
}

async fn start_sections(
    reply: StubReply,
    store: SectionStore,
) -> (TestServer, TestServer, Arc<Mutex<Vec<Recorded>>>) {
    start_sections_with_roster(reply, store, None).await
}

async fn start_sections_with_roster(
    reply: StubReply,
    store: SectionStore,
    roster: Option<RosterSignal>,
) -> (TestServer, TestServer, Arc<Mutex<Vec<Recorded>>>) {
    let (stub, seen) = start_stub(reply).await;
    let state = BotSectionsState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
        store,
        roster,
    )
    .unwrap();
    (TestServer::start(sections_router(state)).await, stub, seen)
}

/// A roster signal that records the Space each successful write names.
fn recording_roster() -> (RosterSignal, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let capture = Arc::clone(&seen);
    let signal = RosterSignal::new(move |space_id| {
        let capture = Arc::clone(&capture);
        async move {
            capture.lock().await.push(space_id);
        }
    });
    (signal, seen)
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

async fn post_json(base: &str, path: &str, body: &str) -> Reply {
    post(
        base,
        path,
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

#[tokio::test]
async fn list_serves_node_bytes_field_order_and_headers() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let response = post(
        &route.base,
        BOT_SECTIONS_LIST_PATH,
        &[("origin", WEB_ORIGIN), ("cookie", "session_token=opaque")],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(response.status, 200);
    assert_eq!(std::str::from_utf8(&response.body).unwrap(), LIST_BODY);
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

    let calls = calls.lock().await;
    assert_eq!(calls.list, [("space-1".to_string(), "user-1".to_string())]);
}

#[tokio::test]
async fn list_can_be_empty_without_a_space_id_field() {
    let store = SectionStore::new(
        |_space, _user| async { Ok(Vec::new()) },
        |_request| async { Ok(section()) },
        |_request| async { Ok(section()) },
        |_request| async {
            Ok(RemovedSection {
                id: "section-1".to_string(),
                released_bots: 0,
                released_groups: 0,
            })
        },
    );
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let response = post_json(&route.base, BOT_SECTIONS_LIST_PATH, "{}").await;
    assert_eq!(response.status, 200);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        r#"{"json":[]}"#
    );
}

#[tokio::test]
async fn create_serves_the_section_and_trims_the_name_before_the_store() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let response = post_json(&route.base, BOT_SECTIONS_CREATE_PATH, CREATE_INPUT).await;
    assert_eq!(response.status, 200);
    assert_eq!(std::str::from_utf8(&response.body).unwrap(), SECTION);

    let calls = calls.lock().await;
    assert_eq!(calls.create.len(), 1);
    assert_eq!(calls.create[0].user_id, "user-1");
    assert_eq!(calls.create[0].space_id, "space-1");
    assert_eq!(calls.create[0].bot_id.as_deref(), Some("bot-1"));
    assert!(calls.create[0].group_id.is_none());
    assert_eq!(calls.create[0].name, "New Section");
}

#[tokio::test]
async fn create_sends_a_group_target_and_ignores_unknown_keys() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let response = post_json(
        &route.base,
        BOT_SECTIONS_CREATE_PATH,
        r#"{"json":{"groupId":"group-1","name":"Group","extra":true}}"#,
    )
    .await;
    assert_eq!(response.status, 200);
    let calls = calls.lock().await;
    assert_eq!(calls.create[0].group_id.as_deref(), Some("group-1"));
    assert!(calls.create[0].bot_id.is_none());
}

#[tokio::test]
async fn update_and_remove_serve_node_bytes() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let updated = post_json(&route.base, BOT_SECTIONS_UPDATE_PATH, UPDATE_INPUT).await;
    assert_eq!(updated.status, 200);
    assert_eq!(std::str::from_utf8(&updated.body).unwrap(), SECTION);

    let removed = post_json(&route.base, BOT_SECTIONS_REMOVE_PATH, REMOVE_INPUT).await;
    assert_eq!(removed.status, 200);
    assert_eq!(
        std::str::from_utf8(&removed.body).unwrap(),
        r#"{"json":{"id":"section-1","releasedBots":1,"releasedGroups":2}}"#
    );

    let calls = calls.lock().await;
    assert_eq!(calls.update[0].section_id, "section-1");
    assert_eq!(calls.update[0].name, "Renamed");
    assert!(!calls.update[0].name_repaired);
    assert_eq!(calls.remove[0].section_id, "section-1");
}

#[tokio::test]
async fn writes_publish_the_same_roster_signal_as_node() {
    let (store, _) = ok_store();
    let (roster, published) = recording_roster();
    let (route, _stub, _) = start_sections_with_roster(actor_reply(), store, Some(roster)).await;

    let created = post_json(&route.base, BOT_SECTIONS_CREATE_PATH, CREATE_INPUT).await;
    assert_eq!(created.status, 200);
    // The stub store returns the same section for every update, so this also covers Node's
    // same-name no-op, which still publishes.
    let updated = post_json(&route.base, BOT_SECTIONS_UPDATE_PATH, UPDATE_INPUT).await;
    assert_eq!(updated.status, 200);
    let removed = post_json(&route.base, BOT_SECTIONS_REMOVE_PATH, REMOVE_INPUT).await;
    assert_eq!(removed.status, 200);
    assert_eq!(
        published.lock().await.as_slice(),
        ["space-1", "space-1", "space-1"]
    );

    // A list reads the roster; it does not change it.
    let listed = post_json(&route.base, BOT_SECTIONS_LIST_PATH, "{}").await;
    assert_eq!(listed.status, 200);
    assert_eq!(published.lock().await.len(), 3);
}

#[tokio::test]
async fn refused_writes_do_not_publish_a_roster_signal() {
    for make in [
        || SectionError::NotFound,
        || SectionError::NameConflict,
        || SectionError::SpaceDeleting,
    ] {
        let (roster, published) = recording_roster();
        let (route, _stub, _) =
            start_sections_with_roster(actor_reply(), error_store(make), Some(roster)).await;
        for (path, body) in [
            (BOT_SECTIONS_CREATE_PATH, CREATE_INPUT),
            (BOT_SECTIONS_UPDATE_PATH, UPDATE_INPUT),
            (BOT_SECTIONS_REMOVE_PATH, REMOVE_INPUT),
        ] {
            let response = post_json(&route.base, path, body).await;
            assert_ne!(response.status, 200);
        }
        assert!(published.lock().await.is_empty());
    }
}

#[tokio::test]
async fn a_lone_surrogate_update_is_flagged_for_the_store() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let response = post_json(
        &route.base,
        BOT_SECTIONS_UPDATE_PATH,
        r#"{"json":{"sectionId":"section-1","name":"\ud800"}}"#,
    )
    .await;
    assert_eq!(response.status, 200);
    let calls = calls.lock().await;
    assert!(calls.update[0].name_repaired);
    assert_eq!(calls.update[0].name, "\u{fffd}");
}

#[tokio::test]
async fn duplicate_names_follow_the_last_occurrence() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let first = post_json(
        &route.base,
        BOT_SECTIONS_UPDATE_PATH,
        r#"{"json":{"sectionId":"section-1","name":"\ud800","name":"\uFFFD"}}"#,
    )
    .await;
    assert_eq!(first.status, 200);
    {
        let calls = calls.lock().await;
        assert_eq!(calls.update[0].name, "\u{fffd}");
        assert!(!calls.update[0].name_repaired);
    }

    let (store, calls) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let second = post_json(
        &route.base,
        BOT_SECTIONS_UPDATE_PATH,
        r#"{"json":{"sectionId":"section-1","name":"\uFFFD","name":"\ud800"}}"#,
    )
    .await;
    assert_eq!(second.status, 200);
    assert!(calls.lock().await.update[0].name_repaired);
}

#[tokio::test]
async fn a_deep_sibling_does_not_hide_a_repaired_name() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let body = format!(
        r#"{{"json":{{"deep":{},"sectionId":"section-1","name":"\ud800"}}}}"#,
        "[".repeat(65) + &"]".repeat(65)
    );
    let response = post_json(&route.base, BOT_SECTIONS_UPDATE_PATH, &body).await;
    assert_eq!(response.status, 200);
    let calls = calls.lock().await;
    assert!(calls.update[0].name_repaired);
    assert_eq!(calls.update[0].name, "\u{fffd}");
}

#[tokio::test]
async fn a_deeply_nested_body_answers_malformed_without_crashing() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let mut body = String::from(r#"{"json":"#);
    body.push_str(&"[".repeat(10_000));
    body.push_str(&"]".repeat(10_000));
    body.push('}');
    let response = post_json(&route.base, BOT_SECTIONS_CREATE_PATH, &body).await;
    assert_eq!(response.status, 400);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Malformed request. Ensure the request body is properly formatted and the 'Content-Type' header is set correctly."}}"#
    );
}

#[tokio::test]
async fn a_malformed_skipped_string_answers_malformed_and_keeps_serving() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let mut body = String::from(r#"{"json":"#);
    body.push_str(&"[".repeat(200));
    body.push_str(r#""unterminated \" \\"#);
    let response = post_json(&route.base, BOT_SECTIONS_CREATE_PATH, &body).await;
    assert_eq!(response.status, 400);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Malformed request. Ensure the request body is properly formatted and the 'Content-Type' header is set correctly."}}"#
    );
    let after = post_json(&route.base, BOT_SECTIONS_CREATE_PATH, CREATE_INPUT).await;
    assert_eq!(after.status, 200);
}

#[tokio::test]
async fn route_matches_node_validation_envelopes() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let cases: [(&str, &str, &str); 10] = [
        (
            "create both targets",
            BOT_SECTIONS_CREATE_PATH,
            r#"{"json":{"botId":"b","groupId":"g","name":"ok"}}"#,
        ),
        (
            "create no target",
            BOT_SECTIONS_CREATE_PATH,
            r#"{"json":{"name":"ok"}}"#,
        ),
        (
            "create empty name",
            BOT_SECTIONS_CREATE_PATH,
            r#"{"json":{"botId":"b","name":"  \t\ufeff"}}"#,
        ),
        (
            "create long name",
            BOT_SECTIONS_CREATE_PATH,
            r#"{"json":{"botId":"b","name":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#,
        ),
        (
            "create empty bot id",
            BOT_SECTIONS_CREATE_PATH,
            r#"{"json":{"botId":"","name":"ok"}}"#,
        ),
        (
            "create number bot id",
            BOT_SECTIONS_CREATE_PATH,
            r#"{"json":{"botId":5,"name":"ok"}}"#,
        ),
        (
            "update empty section",
            BOT_SECTIONS_UPDATE_PATH,
            r#"{"json":{"sectionId":"","name":"ok"}}"#,
        ),
        (
            "update missing name",
            BOT_SECTIONS_UPDATE_PATH,
            r#"{"json":{"sectionId":"s"}}"#,
        ),
        (
            "remove empty section",
            BOT_SECTIONS_REMOVE_PATH,
            r#"{"json":{"sectionId":""}}"#,
        ),
        (
            "remove number section",
            BOT_SECTIONS_REMOVE_PATH,
            r#"{"json":{"sectionId":5}}"#,
        ),
    ];
    let expected = [
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"custom","message":"Provide exactly one of botId or groupId","path":["botId"]}]}}}"#,
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"custom","message":"Provide exactly one of botId or groupId","path":["botId"]}]}}}"#,
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["name"],"message":"Too small: expected string to have >=1 characters"}]}}}"#,
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_big","maximum":60,"inclusive":true,"path":["name"],"message":"Too big: expected string to have <=60 characters"}]}}}"#,
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["botId"],"message":"Too small: expected string to have >=1 characters"},{"code":"custom","message":"Provide exactly one of botId or groupId","path":["botId"]}]}}}"#,
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["botId"],"message":"Invalid input: expected string, received number"}]}}}"#,
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["sectionId"],"message":"Too small: expected string to have >=1 characters"}]}}}"#,
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["name"],"message":"Invalid input: expected string, received undefined"}]}}}"#,
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["sectionId"],"message":"Too small: expected string to have >=1 characters"}]}}}"#,
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["sectionId"],"message":"Invalid input: expected string, received number"}]}}}"#,
    ];
    for ((label, path, body), expected) in cases.into_iter().zip(expected) {
        let response = post_json(&route.base, path, body).await;
        assert_eq!(response.status, 400, "{label}");
        assert_eq!(
            std::str::from_utf8(&response.body).unwrap(),
            expected,
            "{label}"
        );
    }

    // No oRPC envelope is a single expected-object issue.
    let missing = post_json(&route.base, BOT_SECTIONS_CREATE_PATH, "{}").await;
    assert_eq!(missing.status, 400);
    assert_eq!(
        std::str::from_utf8(&missing.body).unwrap(),
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received undefined"}]}}}"#
    );

    let malformed = post_json(&route.base, BOT_SECTIONS_CREATE_PATH, "not json").await;
    assert_eq!(malformed.status, 400);
    assert_eq!(
        std::str::from_utf8(&malformed.body).unwrap(),
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Malformed request. Ensure the request body is properly formatted and the 'Content-Type' header is set correctly."}}"#
    );
}

#[tokio::test]
async fn route_matches_orpc_content_type_decoding() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let body = CREATE_INPUT.as_bytes().to_vec();

    let missing = post(&route.base, BOT_SECTIONS_CREATE_PATH, &[], body.clone()).await;
    assert_eq!(missing.status, 200);

    let mixed = post(
        &route.base,
        BOT_SECTIONS_CREATE_PATH,
        &[("content-type", "Application/JSON")],
        body.clone(),
    )
    .await;
    assert_eq!(mixed.status, 400);
    assert!(
        std::str::from_utf8(&mixed.body)
            .unwrap()
            .contains("expected object")
    );

    let patch = post(
        &route.base,
        BOT_SECTIONS_CREATE_PATH,
        &[("content-type", "application/json-patch+json")],
        body,
    )
    .await;
    assert_eq!(patch.status, 200);
}

#[tokio::test]
async fn route_maps_store_refusals_to_node_envelopes() {
    type ErrorCase = (fn() -> SectionError, u16, &'static str);
    let cases: [ErrorCase; 3] = [
        (|| SectionError::NotFound, 404, NOT_FOUND_BODY),
        (|| SectionError::NameConflict, 409, CONFLICT_BODY),
        (|| SectionError::SpaceDeleting, 409, DELETING_BODY),
    ];
    for (make, status, expected) in cases {
        let (route, _stub, _) = start_sections(actor_reply(), error_store(make)).await;
        let response = post_json(&route.base, BOT_SECTIONS_CREATE_PATH, CREATE_INPUT).await;
        assert_eq!(response.status, status);
        assert_eq!(std::str::from_utf8(&response.body).unwrap(), expected);
        let update = post_json(&route.base, BOT_SECTIONS_UPDATE_PATH, UPDATE_INPUT).await;
        assert_eq!(update.status, status);
        assert_eq!(std::str::from_utf8(&update.body).unwrap(), expected);
        let remove = post_json(&route.base, BOT_SECTIONS_REMOVE_PATH, REMOVE_INPUT).await;
        assert_eq!(remove.status, status);
        assert_eq!(std::str::from_utf8(&remove.body).unwrap(), expected);
    }
}

#[tokio::test]
async fn route_maps_a_database_outage_to_node_service_unavailable() {
    let secret = "synthetic-connection-detail";
    let store = error_store(move || {
        SectionError::Database(sqlx::Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            secret,
        )))
    });
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let response = post_json(&route.base, BOT_SECTIONS_LIST_PATH, "{}").await;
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
    let store =
        error_store(move || SectionError::Database(sqlx::Error::Protocol(secret.to_string())));
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let response = post_json(&route.base, BOT_SECTIONS_REMOVE_PATH, REMOVE_INPUT).await;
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
        (503, "ignored", 503, "Service Unavailable"),
    ] {
        let (store, _) = ok_store();
        let (route, _stub, _) =
            start_sections(StubReply::new(sidecar_status, sidecar_body), store).await;
        let response = post_json(&route.base, BOT_SECTIONS_LIST_PATH, "{}").await;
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
    let (store, _) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    for path in [
        BOT_SECTIONS_LIST_PATH,
        BOT_SECTIONS_CREATE_PATH,
        BOT_SECTIONS_UPDATE_PATH,
        BOT_SECTIONS_REMOVE_PATH,
    ] {
        let response = raw_post(&route.base, path, &[("content-length", "17000000")]).await;
        assert_eq!(response.status, 413, "{path}");
        assert_eq!(
            std::str::from_utf8(&response.body).unwrap(),
            r#"{"error":"Request body is too large. Upload limit: 10 MiB per file."}"#
        );
    }

    let (store, _) = ok_store();
    let (stub, _) = start_stub(StubReply::new(200, r#"{"actor":null}"#)).await;
    let state = BotSectionsState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
        store,
        None,
    )
    .unwrap();
    let signed_out = TestServer::start(sections_router(state)).await;
    let response = raw_post(
        &signed_out.base,
        BOT_SECTIONS_LIST_PATH,
        &[("content-length", "17000000")],
    )
    .await;
    assert_eq!(response.status, 401);
}

#[tokio::test]
async fn route_serves_only_the_exact_targets_and_post() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let client = reqwest::Client::new();
    for path in [
        BOT_SECTIONS_LIST_PATH,
        BOT_SECTIONS_CREATE_PATH,
        BOT_SECTIONS_UPDATE_PATH,
        BOT_SECTIONS_REMOVE_PATH,
    ] {
        for method in [
            reqwest::Method::GET,
            reqwest::Method::PUT,
            reqwest::Method::PATCH,
            reqwest::Method::DELETE,
            reqwest::Method::HEAD,
            reqwest::Method::OPTIONS,
        ] {
            let response = client
                .request(method.clone(), format!("{}{path}", route.base))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 404, "{method} {path}");
        }
        for variant in [
            format!("{path}/"),
            path.replace("/rpc/", "/RPC/"),
            format!("{path}X"),
            "/rpc/me".to_string(),
        ] {
            let response = client
                .post(format!("{}{variant}", route.base))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 404, "POST {variant}");
        }
    }

    for path in [
        "/rpc/botSections%2Flist",
        "/rpc/botSections/list%2F",
        "/rpc/botSection%73/list",
    ] {
        let response = raw_post(&route.base, path, &[]).await;
        assert_eq!(response.status, 404, "{path}");
    }
}

#[tokio::test]
async fn only_the_auth_token_keeps_bot_sections_off_but_other_auth_routes_on() {
    use rakazo_api_health::availability::{AccountItem, AvailabilityState, OwnedItems};
    use rakazo_api_health::claims::{Claims, ClaimsState};
    use rakazo_api_health::degraded::Degraded;
    use rakazo_api_health::health::HealthState;
    use rakazo_api_health::presets::PresetsState;

    let (stub, _seen) = start_stub(actor_reply()).await;
    let auth = || auth_client(&stub.base, Duration::from_secs(2));
    let health = HealthState::new(
        None,
        Arc::new(Degraded::new(&Url::parse("http://127.0.0.1:1").unwrap()).unwrap()),
    );
    let claims = ClaimsState::new(Claims::new(|| async { Ok(Vec::new()) }));
    let presets = PresetsState::with_limits(auth(), WEB_ORIGIN, 16 * 1024 * 1024, 10).unwrap();
    let items = OwnedItems::new(|_user| async { Ok(Vec::<AccountItem>::new()) });
    let availability =
        AvailabilityState::with_limits(auth(), WEB_ORIGIN, 16 * 1024 * 1024, 10, items).unwrap();
    let app = rakazo_api_health::router_with_routes(
        health,
        claims,
        rakazo_api_health::AuthenticatedRoutes {
            presets: Some(presets),
            availability: Some(availability),
            ..Default::default()
        },
    );
    let server = TestServer::start(app).await;

    let presets_response = post(
        &server.base,
        "/rpc/capabilities/sourcePresets",
        &[("origin", WEB_ORIGIN)],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(presets_response.status, 200);
    let availability_response = post(
        &server.base,
        "/rpc/availability/items",
        &[("origin", WEB_ORIGIN)],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(availability_response.status, 200);
    let sections = post_json(&server.base, BOT_SECTIONS_LIST_PATH, "{}").await;
    assert_eq!(sections.status, 404);
}

#[tokio::test]
async fn router_without_a_sidecar_token_does_not_mount_the_routes() {
    use rakazo_api_health::claims::{Claims, ClaimsState};
    use rakazo_api_health::degraded::Degraded;
    use rakazo_api_health::health::HealthState;

    let health = HealthState::new(
        None,
        Arc::new(Degraded::new(&Url::parse("http://127.0.0.1:1").unwrap()).unwrap()),
    );
    let claims = ClaimsState::new(Claims::new(|| async { Ok(Vec::new()) }));
    let app = rakazo_api_health::router_with_routes(health, claims, Default::default());
    let server = TestServer::start(app).await;
    for path in [
        BOT_SECTIONS_LIST_PATH,
        BOT_SECTIONS_CREATE_PATH,
        BOT_SECTIONS_UPDATE_PATH,
        BOT_SECTIONS_REMOVE_PATH,
    ] {
        let response = post_json(&server.base, path, "{}").await;
        assert_eq!(response.status, 404, "{path}");
    }
}

#[tokio::test]
async fn route_never_echoes_the_sidecar_token() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_sections(actor_reply(), store).await;
    let response = post_json(&route.base, BOT_SECTIONS_LIST_PATH, "{}").await;
    let all = format!(
        "{:?}{}",
        response.headers,
        String::from_utf8_lossy(&response.body)
    );
    assert!(!all.contains(TOKEN), "{all}");

    let (stub, seen) = start_stub(actor_reply()).await;
    let state = BotSectionsState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
        ok_store().0,
        None,
    )
    .unwrap();
    let route = TestServer::start(sections_router(state)).await;
    let _ = post_json(&route.base, BOT_SECTIONS_LIST_PATH, "{}").await;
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
