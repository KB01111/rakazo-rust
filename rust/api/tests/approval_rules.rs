//! HTTP proof for the authenticated `approvalRules` routes.
//!
//! The store is injected, so these cases need no PostgreSQL. A local stub sidecar stands in for
//! Node's private session verifier. They pin Node's exact success bytes and field order, the empty
//! list, the legacy `category` output, the captured validation envelopes, the shared refusal
//! envelopes, the body ceiling, CORS/build/renewal/no-store headers, the exact path and method
//! boundary, and that the actor's ids reach only the store.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use rakazo_api_health::approval_rules::{
    APPROVAL_RULES_LIST_PATH, APPROVAL_RULES_REMOVE_PATH, APPROVAL_RULES_SET_PATH, ApprovalRule,
    ApprovalRuleStore, ApprovalRulesState, RemoveRuleRequest, RuleError, SetRuleRequest,
    SettingsScope, router as rules_router,
};
use rakazo_api_health::auth::{
    AUTH_SIDECAR_PATH, AUTH_SIDECAR_TOKEN_HEADER, AuthClient, CLIENT_BUILD_HEADER,
    SERVER_BUILD_HEADER,
};
use rakazo_api_health::config::AuthSidecarToken;
use rakazo_api_health::security_events::{SecurityEvent, SecurityEventLog};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use url::Url;

const TOKEN: &str = "synthetic-auth-sidecar-token-0123456789";
const WEB_ORIGIN: &str = "https://app.example.test";
const ACTOR_BODY: &str = r#"{"actor":{"userId":"user-1","spaceId":"space-1","email":"owner@example.test","isDeploymentOwner":false},"sessionId":"session-1"}"#;
const RULE: &str = r#"{"json":{"id":"rule-1","effect":"always_allow","matchKind":"tool","matchValue":"Bash","createdAt":"2026-01-01T00:00:00.123Z"}}"#;
const LIST_BODY: &str = r#"{"json":[{"id":"rule-1","effect":"always_allow","matchKind":"tool","matchValue":"Bash","createdAt":"2026-01-01T00:00:00.123Z"},{"id":"rule-2","effect":"require_approval","matchKind":"category","matchValue":"run","createdAt":"2026-01-01T00:00:00.500Z"}]}"#;
const SET_INPUT: &str = r#"{"json":{"scope":"account","effect":"deny","matchKind":"site","matchValue":"  Example.test  "}}"#;
const REMOVE_INPUT: &str = r#"{"json":{"scope":"space","id":"rule-1"}}"#;
const INTERNAL_BODY: &str = r#"{"json":{"defined":false,"code":"INTERNAL_SERVER_ERROR","status":500,"message":"Internal server error"}}"#;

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

fn recording_log() -> (SecurityEventLog, Arc<Mutex<Vec<SecurityEvent>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let log = SecurityEventLog::new(move |event| {
        let sink = Arc::clone(&sink);
        async move {
            sink.lock().await.push(event);
        }
    });
    (log, events)
}

#[derive(Clone, Default)]
struct Calls {
    list: Vec<(String, String, Option<SettingsScope>)>,
    set: Vec<SetRuleRequest>,
    remove: Vec<RemoveRuleRequest>,
}

type Captured = Arc<Mutex<Calls>>;

fn rule() -> ApprovalRule {
    ApprovalRule {
        id: "rule-1".to_string(),
        effect: "always_allow".to_string(),
        match_kind: "tool".to_string(),
        match_value: "Bash".to_string(),
        created_at: "2026-01-01T00:00:00.123Z".to_string(),
    }
}

/// A store that answers successes and records every call.
fn ok_store() -> (ApprovalRuleStore, Captured) {
    let calls = Arc::new(Mutex::new(Calls::default()));
    let list_calls = Arc::clone(&calls);
    let set_calls = Arc::clone(&calls);
    let remove_calls = Arc::clone(&calls);
    let store = ApprovalRuleStore::new(
        move |space_id, user_id, scope| {
            let list_calls = Arc::clone(&list_calls);
            async move {
                list_calls
                    .lock()
                    .await
                    .list
                    .push((space_id, user_id, scope));
                Ok(vec![
                    rule(),
                    ApprovalRule {
                        id: "rule-2".to_string(),
                        effect: "require_approval".to_string(),
                        match_kind: "category".to_string(),
                        match_value: "run".to_string(),
                        created_at: "2026-01-01T00:00:00.500Z".to_string(),
                    },
                ])
            }
        },
        move |request| {
            let set_calls = Arc::clone(&set_calls);
            async move {
                set_calls.lock().await.set.push(request);
                Ok(rule())
            }
        },
        move |request| {
            let remove_calls = Arc::clone(&remove_calls);
            async move {
                remove_calls.lock().await.remove.push(request);
                Ok(())
            }
        },
    );
    (store, calls)
}

/// A store with a fixed answer for every operation.
fn error_store(make: impl Fn() -> RuleError + Send + Sync + Clone + 'static) -> ApprovalRuleStore {
    let list_error = make.clone();
    let set_error = make.clone();
    let remove_error = make;
    ApprovalRuleStore::new(
        move |_space, _user, _scope| {
            let error = list_error();
            async move { Err(error) }
        },
        move |_request| {
            let error = set_error();
            async move { Err(error) }
        },
        move |_request| {
            let error = remove_error();
            async move { Err(error) }
        },
    )
}

async fn start_rules(
    reply: StubReply,
    store: ApprovalRuleStore,
) -> (TestServer, TestServer, Arc<Mutex<Vec<Recorded>>>) {
    start_rules_with(reply, store, None).await
}

async fn start_rules_with(
    reply: StubReply,
    store: ApprovalRuleStore,
    security_events: Option<SecurityEventLog>,
) -> (TestServer, TestServer, Arc<Mutex<Vec<Recorded>>>) {
    let (stub, seen) = start_stub(reply).await;
    let state = ApprovalRulesState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
        store,
        security_events,
    )
    .unwrap();
    (TestServer::start(rules_router(state)).await, stub, seen)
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
    let (route, _stub, seen) = start_rules(actor_reply(), store).await;
    let response = post(
        &route.base,
        APPROVAL_RULES_LIST_PATH,
        &[("origin", WEB_ORIGIN), ("cookie", "session_token=opaque")],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(response.status, 200);
    assert_eq!(std::str::from_utf8(&response.body).unwrap(), LIST_BODY);
    // A legacy `category` row is listed even though the input never accepts it.
    assert!(
        std::str::from_utf8(&response.body)
            .unwrap()
            .contains(r#""matchKind":"category""#)
    );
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

    assert_eq!(
        calls.lock().await.list,
        [("space-1".to_string(), "user-1".to_string(), None)]
    );
    // The sidecar receives the session headers and the dedicated token, never a body.
    let seen = seen.lock().await;
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0]
            .headers
            .get("cookie")
            .and_then(|value| value.to_str().ok()),
        Some("session_token=opaque")
    );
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
    assert!(!String::from_utf8_lossy(&response.body).contains(TOKEN));
    assert!(!String::from_utf8_lossy(&response.body).contains("space-1"));
    assert!(!String::from_utf8_lossy(&response.body).contains("user-1"));
}

#[tokio::test]
async fn list_can_be_empty_and_accepts_no_input() {
    let store = ApprovalRuleStore::new(
        |_space, _user, _scope| async { Ok(Vec::new()) },
        |_request| async { Ok(rule()) },
        |_request| async { Ok(()) },
    );
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    for body in [None, Some("{}")] {
        let response = match body {
            None => post(&route.base, APPROVAL_RULES_LIST_PATH, &[], Vec::new()).await,
            Some(body) => post_json(&route.base, APPROVAL_RULES_LIST_PATH, body).await,
        };
        assert_eq!(response.status, 200, "{body:?}");
        assert_eq!(
            std::str::from_utf8(&response.body).unwrap(),
            r#"{"json":[]}"#
        );
    }
}

#[tokio::test]
async fn scopes_reach_the_store_exactly() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    for (body, expected) in [
        (r#"{"json":{}}"#, None),
        (
            r#"{"json":{"scope":"account"}}"#,
            Some(SettingsScope::Account),
        ),
        (r#"{"json":{"scope":"space"}}"#, Some(SettingsScope::Space)),
    ] {
        let response = post_json(&route.base, APPROVAL_RULES_LIST_PATH, body).await;
        assert_eq!(response.status, 200, "{body}");
        let calls = calls.lock().await;
        assert_eq!(calls.list.last().unwrap().2, expected, "{body}");
    }
}

#[tokio::test]
async fn set_serves_the_rule_and_trims_the_match_value() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    let response = post_json(&route.base, APPROVAL_RULES_SET_PATH, SET_INPUT).await;
    assert_eq!(response.status, 200);
    assert_eq!(std::str::from_utf8(&response.body).unwrap(), RULE);

    let calls = calls.lock().await;
    assert_eq!(calls.set.len(), 1);
    let request = &calls.set[0];
    assert_eq!(request.user_id, "user-1");
    assert_eq!(request.space_id, "space-1");
    assert_eq!(request.scope, Some(SettingsScope::Account));
    assert_eq!(request.effect, "deny");
    assert_eq!(request.match_kind, "site");
    assert_eq!(request.match_value, "Example.test");

    // An omitted scope stays absent so the store resolves the copy itself.
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    let response = post_json(
        &route.base,
        APPROVAL_RULES_SET_PATH,
        r#"{"json":{"effect":"always_allow","matchKind":"tool","matchValue":"Bash"}}"#,
    )
    .await;
    assert_eq!(response.status, 200);
    assert_eq!(calls.lock().await.set[0].scope, None);
}

#[tokio::test]
async fn set_accepts_every_effect_and_input_match_kind() {
    for effect in ["always_allow", "require_approval", "deny"] {
        for kind in ["tool", "connector", "site"] {
            let (store, calls) = ok_store();
            let (route, _stub, _) = start_rules(actor_reply(), store).await;
            let body = format!(
                r#"{{"json":{{"effect":"{effect}","matchKind":"{kind}","matchValue":"value"}}}}"#
            );
            let response = post_json(&route.base, APPROVAL_RULES_SET_PATH, &body).await;
            assert_eq!(response.status, 200, "{effect}/{kind}");
            let calls = calls.lock().await;
            assert_eq!(calls.set[0].effect, effect);
            assert_eq!(calls.set[0].match_kind, kind);
        }
    }
}

#[tokio::test]
async fn remove_answers_ok_and_passes_the_id_and_scope() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    let response = post_json(&route.base, APPROVAL_RULES_REMOVE_PATH, REMOVE_INPUT).await;
    assert_eq!(response.status, 200);
    assert_eq!(
        std::str::from_utf8(&response.body).unwrap(),
        r#"{"json":{"ok":true}}"#
    );
    let calls = calls.lock().await;
    assert_eq!(calls.remove.len(), 1);
    assert_eq!(calls.remove[0].user_id, "user-1");
    assert_eq!(calls.remove[0].space_id, "space-1");
    assert_eq!(calls.remove[0].scope, Some(SettingsScope::Space));
    assert_eq!(calls.remove[0].id, "rule-1");
}

#[tokio::test]
async fn validation_envelopes_match_node() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    let cases: [(&str, &str, &str, &str); 8] = [
        (
            "list bad scope",
            APPROVAL_RULES_LIST_PATH,
            r#"{"json":{"scope":"bogus"}}"#,
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["account","space"],"path":["scope"],"message":"Invalid option: expected one of \"account\"|\"space\""}]}}}"#,
        ),
        (
            "list null",
            APPROVAL_RULES_LIST_PATH,
            r#"{"json":null}"#,
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received null"}]}}}"#,
        ),
        (
            "set empty",
            APPROVAL_RULES_SET_PATH,
            r#"{"json":{}}"#,
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["always_allow","require_approval","deny"],"path":["effect"],"message":"Invalid option: expected one of \"always_allow\"|\"require_approval\"|\"deny\""},{"code":"invalid_value","values":["tool","connector","site"],"path":["matchKind"],"message":"Invalid option: expected one of \"tool\"|\"connector\"|\"site\""},{"expected":"string","code":"invalid_type","path":["matchValue"],"message":"Invalid input: expected string, received undefined"}]}}}"#,
        ),
        (
            "set category",
            APPROVAL_RULES_SET_PATH,
            r#"{"json":{"effect":"deny","matchKind":"category","matchValue":"x"}}"#,
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["tool","connector","site"],"path":["matchKind"],"message":"Invalid option: expected one of \"tool\"|\"connector\"|\"site\""}]}}}"#,
        ),
        (
            "set blank value",
            APPROVAL_RULES_SET_PATH,
            "{\"json\":{\"effect\":\"deny\",\"matchKind\":\"tool\",\"matchValue\":\" \\t\\ufeff\"}}",
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["matchValue"],"message":"Too small: expected string to have >=1 characters"}]}}}"#,
        ),
        (
            "set number value",
            APPROVAL_RULES_SET_PATH,
            r#"{"json":{"effect":"deny","matchKind":"tool","matchValue":5}}"#,
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["matchValue"],"message":"Invalid input: expected string, received number"}]}}}"#,
        ),
        (
            "remove empty id",
            APPROVAL_RULES_REMOVE_PATH,
            r#"{"json":{"id":""}}"#,
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["id"],"message":"Too small: expected string to have >=1 characters"}]}}}"#,
        ),
        (
            "remove number id",
            APPROVAL_RULES_REMOVE_PATH,
            r#"{"json":{"id":5}}"#,
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["id"],"message":"Invalid input: expected string, received number"}]}}}"#,
        ),
    ];
    for (label, path, body, expected) in cases {
        let response = post_json(&route.base, path, body).await;
        assert_eq!(response.status, 400, "{label}");
        assert_eq!(
            std::str::from_utf8(&response.body).unwrap(),
            expected,
            "{label}"
        );
    }

    // No oRPC envelope is a single expected-object issue.
    for path in [APPROVAL_RULES_SET_PATH, APPROVAL_RULES_REMOVE_PATH] {
        let missing = post_json(&route.base, path, "{}").await;
        assert_eq!(missing.status, 400, "{path}");
        assert_eq!(
            std::str::from_utf8(&missing.body).unwrap(),
            r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received undefined"}]}}}"#,
            "{path}"
        );
    }

    let malformed = post_json(&route.base, APPROVAL_RULES_SET_PATH, "not json").await;
    assert_eq!(malformed.status, 400);
    assert_eq!(
        std::str::from_utf8(&malformed.body).unwrap(),
        r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Malformed request. Ensure the request body is properly formatted and the 'Content-Type' header is set correctly."}}"#
    );
}

#[tokio::test]
async fn validation_ignores_unknown_keys() {
    let (store, calls) = ok_store();
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    let response = post_json(
        &route.base,
        APPROVAL_RULES_SET_PATH,
        r#"{"json":{"effect":"deny","matchKind":"tool","matchValue":"Bash","extra":true}}"#,
    )
    .await;
    assert_eq!(response.status, 200);
    assert_eq!(calls.lock().await.set[0].match_value, "Bash");
}

#[tokio::test]
async fn route_matches_orpc_content_type_decoding() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    let body = SET_INPUT.as_bytes().to_vec();

    let missing = post(&route.base, APPROVAL_RULES_SET_PATH, &[], body.clone()).await;
    assert_eq!(missing.status, 200);

    let mixed = post(
        &route.base,
        APPROVAL_RULES_SET_PATH,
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
        APPROVAL_RULES_SET_PATH,
        &[("content-type", "application/json-patch+json")],
        body,
    )
    .await;
    assert_eq!(patch.status, 200);
}

#[tokio::test]
async fn route_maps_store_errors_to_node_envelopes() {
    let (route, _stub, _) = start_rules(actor_reply(), error_store(|| RuleError::Internal)).await;
    for (path, body) in [
        (APPROVAL_RULES_LIST_PATH, "{}"),
        (APPROVAL_RULES_SET_PATH, SET_INPUT),
        (APPROVAL_RULES_REMOVE_PATH, REMOVE_INPUT),
    ] {
        let response = post_json(&route.base, path, body).await;
        assert_eq!(response.status, 500, "{path}");
        assert_eq!(
            std::str::from_utf8(&response.body).unwrap(),
            INTERNAL_BODY,
            "{path}"
        );
    }
}

#[tokio::test]
async fn route_maps_a_database_outage_to_node_service_unavailable() {
    let secret = "synthetic-connection-detail";
    let store = error_store(move || {
        RuleError::Database(sqlx::Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            secret,
        )))
    });
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    let response = post_json(&route.base, APPROVAL_RULES_LIST_PATH, "{}").await;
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
    let store = error_store(move || RuleError::Database(sqlx::Error::Protocol(secret.to_string())));
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    let response = post_json(&route.base, APPROVAL_RULES_SET_PATH, SET_INPUT).await;
    assert_eq!(response.status, 500);
    assert_eq!(std::str::from_utf8(&response.body).unwrap(), INTERNAL_BODY);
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
        (500, "ignored", 500, INTERNAL_BODY),
        (503, "ignored", 503, "Service Unavailable"),
    ] {
        let (store, _) = ok_store();
        let (route, _stub, _) =
            start_rules(StubReply::new(sidecar_status, sidecar_body), store).await;
        let response = post_json(&route.base, APPROVAL_RULES_LIST_PATH, "{}").await;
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
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    for path in [
        APPROVAL_RULES_LIST_PATH,
        APPROVAL_RULES_SET_PATH,
        APPROVAL_RULES_REMOVE_PATH,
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
    let state = ApprovalRulesState::with_limits(
        auth_client(&stub.base, Duration::from_secs(2)),
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
        store,
        None,
    )
    .unwrap();
    let signed_out = TestServer::start(rules_router(state)).await;
    let response = raw_post(
        &signed_out.base,
        APPROVAL_RULES_LIST_PATH,
        &[("content-length", "17000000")],
    )
    .await;
    assert_eq!(response.status, 401);
}

#[tokio::test]
async fn route_serves_only_the_exact_targets_and_post() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    let client = reqwest::Client::new();
    for path in [
        APPROVAL_RULES_LIST_PATH,
        APPROVAL_RULES_SET_PATH,
        APPROVAL_RULES_REMOVE_PATH,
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
        "/rpc/approvalRules%2Flist",
        "/rpc/approvalRules/list%2F",
        "/rpc/approvalRule%73/list",
    ] {
        let response = raw_post(&route.base, path, &[]).await;
        assert_eq!(response.status, 404, "{path}");
    }
}

#[tokio::test]
async fn the_token_routes_do_not_echo_the_sidecar_token() {
    let (store, _) = ok_store();
    let (route, _stub, _) = start_rules(actor_reply(), store).await;
    for (path, body) in [
        (APPROVAL_RULES_LIST_PATH, "{}"),
        (APPROVAL_RULES_SET_PATH, SET_INPUT),
        (APPROVAL_RULES_REMOVE_PATH, REMOVE_INPUT),
    ] {
        let response = post_json(&route.base, path, body).await;
        assert_eq!(response.status, 200, "{path}");
        assert!(
            !String::from_utf8_lossy(&response.body).contains(TOKEN),
            "{path}"
        );
    }
}

#[tokio::test]
async fn set_and_remove_record_node_approval_audit_events() {
    let (store, _) = ok_store();
    let (log, events) = recording_log();
    let (route, _stub, _) = start_rules_with(actor_reply(), store, Some(log)).await;

    let set = post(
        &route.base,
        APPROVAL_RULES_SET_PATH,
        &[
            ("origin", WEB_ORIGIN),
            ("cookie", "session_token=opaque"),
            ("x-forwarded-for", " 203.0.113.7 , 10.0.0.9"),
            ("user-agent", "topology-audit/1.0"),
        ],
        SET_INPUT.as_bytes().to_vec(),
    )
    .await;
    assert_eq!(set.status, 200);
    let remove = post(
        &route.base,
        APPROVAL_RULES_REMOVE_PATH,
        &[
            ("origin", WEB_ORIGIN),
            ("cookie", "session_token=opaque"),
            ("user-agent", "topology-audit/2.0"),
        ],
        REMOVE_INPUT.as_bytes().to_vec(),
    )
    .await;
    assert_eq!(remove.status, 200);

    let events = events.lock().await;
    assert_eq!(events.len(), 2);
    let set_event = &events[0];
    assert_eq!(set_event.kind, "approval.policy.changed");
    assert_eq!(set_event.user_id.as_deref(), Some("user-1"));
    assert_eq!(set_event.space_id.as_deref(), Some("space-1"));
    assert_eq!(set_event.ip.as_deref(), Some("203.0.113.7"));
    assert_eq!(set_event.user_agent.as_deref(), Some("topology-audit/1.0"));
    assert_eq!(
        set_event.metadata,
        Some(serde_json::json!({
            "procedure": "approvalRules.set",
            "effect": "deny",
            "matchKind": "site",
        }))
    );

    let remove_event = &events[1];
    assert_eq!(remove_event.kind, "approval.policy.changed");
    assert_eq!(remove_event.ip, None);
    assert_eq!(
        remove_event.user_agent.as_deref(),
        Some("topology-audit/2.0")
    );
    assert_eq!(
        remove_event.metadata,
        Some(serde_json::json!({
            "procedure": "approvalRules.remove",
            "id": "rule-1",
        }))
    );
}

#[tokio::test]
async fn audit_events_are_absent_for_list_and_failed_writes() {
    let (store, _) = ok_store();
    let (log, events) = recording_log();
    let (route, _stub, _) = start_rules_with(actor_reply(), store, Some(log)).await;
    let list = post_json(&route.base, APPROVAL_RULES_LIST_PATH, "{}").await;
    assert_eq!(list.status, 200);
    assert!(events.lock().await.is_empty());

    let (log, events) = recording_log();
    let (route, _stub, _) = start_rules_with(
        actor_reply(),
        error_store(|| RuleError::Internal),
        Some(log),
    )
    .await;
    let failed = post_json(&route.base, APPROVAL_RULES_SET_PATH, SET_INPUT).await;
    assert_eq!(failed.status, 500);
    assert!(events.lock().await.is_empty());

    let (store, _) = ok_store();
    let (log, events) = recording_log();
    let (route, _stub, _) = start_rules_with(actor_reply(), store, Some(log)).await;
    let refused = post_json(&route.base, APPROVAL_RULES_SET_PATH, "{}").await;
    assert_eq!(refused.status, 400);
    assert!(events.lock().await.is_empty());
}

#[tokio::test]
async fn an_audit_user_agent_is_bounded_and_a_missing_forwarded_hop_stays_absent() {
    let (store, _) = ok_store();
    let (log, events) = recording_log();
    let (route, _stub, _) = start_rules_with(actor_reply(), store, Some(log)).await;
    let user_agent = "a".repeat(600);
    let response = post(
        &route.base,
        APPROVAL_RULES_SET_PATH,
        &[
            ("origin", WEB_ORIGIN),
            ("cookie", "session_token=opaque"),
            ("user-agent", &user_agent),
        ],
        SET_INPUT.as_bytes().to_vec(),
    )
    .await;
    assert_eq!(response.status, 200);
    let events = events.lock().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].ip, None);
    assert_eq!(events[0].user_agent.as_ref().map(String::len), Some(512));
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
        APPROVAL_RULES_LIST_PATH,
        APPROVAL_RULES_SET_PATH,
        APPROVAL_RULES_REMOVE_PATH,
    ] {
        let response = post_json(&server.base, path, "{}").await;
        assert_eq!(response.status, 404, "{path}");
    }
}
