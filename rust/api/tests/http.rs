use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use rakazo_api_health::config::{
    AUTH_SIDECAR_TOKEN_ENV, Config, DATABASE_URL_ENV, DB_POOL_MAX_ENV, INTERNAL_URL_ENV,
    LISTEN_ENV, MAX_UPLOAD_SIZE_MB_ENV, WEB_ORIGIN_ENV,
};
use rakazo_api_health::db::{Database, Probe};
use rakazo_api_health::degraded::Degraded;
use rakazo_api_health::health::{self, HealthState};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use url::Url;

const HEALTHY: &str = r#"{"ok":true,"degraded":false}"#;
const DEGRADED: &str = r#"{"ok":true,"degraded":true}"#;
const CLOSED_INTERNAL: &str = "http://127.0.0.1:1";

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
struct InternalReply {
    status: u16,
    body: &'static str,
    delay: Duration,
    requests: Arc<AtomicUsize>,
    forwarded: Arc<AtomicUsize>,
}

async fn internal_handler(
    State(reply): State<InternalReply>,
    headers: HeaderMap,
) -> impl IntoResponse {
    reply.requests.fetch_add(1, Ordering::SeqCst);
    if headers.contains_key("x-forwarded-for") || headers.contains_key("forwarded") {
        reply.forwarded.fetch_add(1, Ordering::SeqCst);
    }
    if !reply.delay.is_zero() {
        tokio::time::sleep(reply.delay).await;
    }
    (
        StatusCode::from_u16(reply.status).unwrap(),
        [(header::CONTENT_TYPE, "application/json")],
        reply.body,
    )
}

async fn start_internal(
    status: u16,
    body: &'static str,
    delay: Duration,
) -> (TestServer, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let requests = Arc::new(AtomicUsize::new(0));
    let forwarded = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .fallback(internal_handler)
        .with_state(InternalReply {
            status,
            body,
            delay,
            requests: Arc::clone(&requests),
            forwarded: Arc::clone(&forwarded),
        });
    (TestServer::start(app).await, requests, forwarded)
}

fn always(value: bool) -> Arc<Probe> {
    Probe::new(move || async move { value })
}

fn counting(calls: Arc<AtomicUsize>, value: bool) -> Arc<Probe> {
    Probe::new(move || {
        let calls = Arc::clone(&calls);
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            value
        }
    })
}

async fn start_health(database: Option<Arc<Probe>>, internal_url: &str) -> TestServer {
    let degraded = Arc::new(Degraded::new(&Url::parse(internal_url).unwrap()).unwrap());
    TestServer::start(health::router(HealthState::new(database, degraded))).await
}

struct Reply {
    status: u16,
    content_type: Option<String>,
    body: Vec<u8>,
}

async fn send(client: &reqwest::Client, method: reqwest::Method, url: &str) -> Reply {
    let response = client.request(method, url).send().await.unwrap();
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body = response.bytes().await.unwrap().to_vec();
    Reply {
        status,
        content_type,
        body,
    }
}

async fn ready(internal_status: u16, internal_body: &'static str, database: bool) -> Reply {
    let (internal, _, _) = start_internal(internal_status, internal_body, Duration::ZERO).await;
    let server = start_health(Some(always(database)), &internal.base).await;
    send(
        &reqwest::Client::new(),
        reqwest::Method::GET,
        &format!("{}/ready", server.base),
    )
    .await
}

fn config_values(database_url: &str) -> std::collections::HashMap<String, String> {
    std::collections::HashMap::from([
        (DATABASE_URL_ENV.to_string(), database_url.to_string()),
        (INTERNAL_URL_ENV.to_string(), CLOSED_INTERNAL.to_string()),
    ])
}

#[tokio::test]
async fn health_is_constant_json_and_never_probes() {
    let (internal, requests, forwarded) = start_internal(200, HEALTHY, Duration::ZERO).await;
    let database_calls = Arc::new(AtomicUsize::new(0));
    let server = start_health(
        Some(counting(Arc::clone(&database_calls), true)),
        &internal.base,
    )
    .await;
    let client = reqwest::Client::new();

    let get = send(
        &client,
        reqwest::Method::GET,
        &format!("{}/health", server.base),
    )
    .await;
    assert_eq!(get.status, 200);
    assert_eq!(get.content_type.as_deref(), Some("application/json"));
    assert_eq!(get.body, b"{\"ok\":true}");

    let head = send(
        &client,
        reqwest::Method::HEAD,
        &format!("{}/health", server.base),
    )
    .await;
    assert_eq!(head.status, 200);
    assert_eq!(head.content_type.as_deref(), Some("application/json"));
    assert!(head.body.is_empty());

    assert_eq!(database_calls.load(Ordering::SeqCst), 0);
    assert_eq!(requests.load(Ordering::SeqCst), 0);
    assert_eq!(forwarded.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn ready_matrix_matches_node() {
    let healthy = ready(200, HEALTHY, true).await;
    assert_eq!(healthy.status, 200);
    assert_eq!(healthy.content_type.as_deref(), Some("application/json"));
    assert_eq!(healthy.body, b"{\"ok\":true,\"degraded\":false}");

    let degraded = ready(200, DEGRADED, true).await;
    assert_eq!(degraded.status, 503);
    assert_eq!(degraded.body, b"{\"ok\":false,\"degraded\":true}");

    let database = ready(200, HEALTHY, false).await;
    assert_eq!(database.status, 503);
    assert_eq!(
        database.body,
        b"{\"ok\":false,\"degraded\":false,\"database\":\"unreachable\"}"
    );

    let both = ready(200, DEGRADED, false).await;
    assert_eq!(both.status, 503);
    assert_eq!(
        both.body,
        b"{\"ok\":false,\"degraded\":true,\"database\":\"unreachable\"}"
    );
}

#[tokio::test]
async fn head_ready_keeps_the_status_and_headers_without_a_body() {
    let (internal, _, _) = start_internal(200, HEALTHY, Duration::ZERO).await;
    let server = start_health(Some(always(true)), &internal.base).await;
    let client = reqwest::Client::new();

    let healthy = send(
        &client,
        reqwest::Method::HEAD,
        &format!("{}/ready", server.base),
    )
    .await;
    assert_eq!(healthy.status, 200);
    assert_eq!(healthy.content_type.as_deref(), Some("application/json"));
    assert!(healthy.body.is_empty());

    let (internal, _, _) = start_internal(200, DEGRADED, Duration::ZERO).await;
    let server = start_health(Some(always(true)), &internal.base).await;
    let degraded = send(
        &client,
        reqwest::Method::HEAD,
        &format!("{}/ready", server.base),
    )
    .await;
    assert_eq!(degraded.status, 503);
    assert_eq!(degraded.content_type.as_deref(), Some("application/json"));
    assert!(degraded.body.is_empty());
}

#[tokio::test]
async fn only_get_and_head_on_the_two_paths_are_served() {
    let (internal, _, _) = start_internal(200, HEALTHY, Duration::ZERO).await;
    let server = start_health(Some(always(true)), &internal.base).await;
    let client = reqwest::Client::new();

    for (method, path) in [
        (reqwest::Method::GET, "/nope"),
        (reqwest::Method::GET, "/health/"),
        (reqwest::Method::GET, "/HEALTH"),
        (reqwest::Method::GET, "/internal/health"),
        (reqwest::Method::GET, "/ready/"),
        (reqwest::Method::POST, "/health"),
        (reqwest::Method::PUT, "/ready"),
        (reqwest::Method::DELETE, "/health"),
        (reqwest::Method::OPTIONS, "/health"),
    ] {
        let reply = send(&client, method.clone(), &format!("{}{path}", server.base)).await;
        assert_eq!(reply.status, 404, "{method} {path}");
    }

    let query = send(
        &client,
        reqwest::Method::GET,
        &format!("{}/health?x=1", server.base),
    )
    .await;
    assert_eq!(query.status, 200);
    assert_eq!(query.body, b"{\"ok\":true}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn database_failure_and_timeout_report_unreachable() {
    let failed = ready(200, HEALTHY, false).await;
    assert_eq!(failed.status, 503);
    assert_eq!(
        failed.body,
        b"{\"ok\":false,\"degraded\":false,\"database\":\"unreachable\"}"
    );

    let (internal, _, _) = start_internal(200, HEALTHY, Duration::ZERO).await;
    let hanging = Probe::new(|| async {
        tokio::time::sleep(Duration::from_secs(30)).await;
        true
    });
    let server = start_health(Some(hanging), &internal.base).await;
    let reply = tokio::time::timeout(
        Duration::from_secs(5),
        send(
            &reqwest::Client::new(),
            reqwest::Method::GET,
            &format!("{}/ready", server.base),
        ),
    )
    .await
    .expect("the probe deadline should end the request");
    assert_eq!(reply.status, 503);
    assert_eq!(
        reply.body,
        b"{\"ok\":false,\"degraded\":false,\"database\":\"unreachable\"}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_readiness_shares_one_probe() {
    let (internal, _, _) = start_internal(200, HEALTHY, Duration::ZERO).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let probe = Probe::new({
        let calls = Arc::clone(&calls);
        move || {
            let calls = Arc::clone(&calls);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(500)).await;
                false
            }
        }
    });
    let server = start_health(Some(probe), &internal.base).await;

    let mut handles = Vec::new();
    for _ in 0..8 {
        let url = format!("{}/ready", server.base);
        handles.push(tokio::spawn(async move {
            send(&reqwest::Client::new(), reqwest::Method::GET, &url).await
        }));
    }
    for handle in handles {
        let reply = handle.await.unwrap();
        assert_eq!(reply.status, 503);
        assert_eq!(
            reply.body,
            b"{\"ok\":false,\"degraded\":false,\"database\":\"unreachable\"}"
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let later = send(
        &reqwest::Client::new(),
        reqwest::Method::GET,
        &format!("{}/ready", server.base),
    )
    .await;
    assert_eq!(later.status, 503);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn degraded_failures_and_timeouts_are_degraded() {
    for (status, body) in [
        (500, HEALTHY),
        (200, "not json"),
        (200, "{}"),
        (200, r#"{"degraded":"true"}"#),
    ] {
        let reply = ready(status, body, true).await;
        assert_eq!(reply.status, 503, "{status} {body}");
        assert_eq!(reply.body, b"{\"ok\":false,\"degraded\":true}");
    }

    let server = start_health(Some(always(true)), CLOSED_INTERNAL).await;
    let unreachable = send(
        &reqwest::Client::new(),
        reqwest::Method::GET,
        &format!("{}/ready", server.base),
    )
    .await;
    assert_eq!(unreachable.status, 503);
    assert_eq!(unreachable.body, b"{\"ok\":false,\"degraded\":true}");

    let (internal, _, _) = start_internal(200, HEALTHY, Duration::from_secs(5)).await;
    let server = start_health(Some(always(true)), &internal.base).await;
    let slow = tokio::time::timeout(
        Duration::from_secs(5),
        send(
            &reqwest::Client::new(),
            reqwest::Method::GET,
            &format!("{}/ready", server.base),
        ),
    )
    .await
    .expect("the degraded deadline should end the request");
    assert_eq!(slow.status, 503);
    assert_eq!(slow.body, b"{\"ok\":false,\"degraded\":true}");
}

#[tokio::test]
async fn degraded_probe_sends_no_forwarding_headers() {
    let (internal, requests, forwarded) = start_internal(200, HEALTHY, Duration::ZERO).await;
    let server = start_health(Some(always(true)), &internal.base).await;
    let reply = send(
        &reqwest::Client::new(),
        reqwest::Method::GET,
        &format!("{}/ready", server.base),
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(forwarded.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn startup_does_not_connect_to_the_database() {
    let config = Config::from_values(&config_values(
        "postgres://synthetic:synthetic@127.0.0.1:1/synthetic",
    ))
    .unwrap();
    let database = Database::new(&config).unwrap();
    let (internal, _, _) = start_internal(200, HEALTHY, Duration::ZERO).await;
    let server = start_health(Some(database.probe()), &internal.base).await;
    let client = reqwest::Client::new();

    let health = send(
        &client,
        reqwest::Method::GET,
        &format!("{}/health", server.base),
    )
    .await;
    assert_eq!(health.status, 200);
    assert_eq!(health.body, b"{\"ok\":true}");

    let ready = send(
        &client,
        reqwest::Method::GET,
        &format!("{}/ready", server.base),
    )
    .await;
    assert_eq!(ready.status, 503);
    assert_eq!(
        ready.body,
        b"{\"ok\":false,\"degraded\":false,\"database\":\"unreachable\"}"
    );
}

const BIN: &str = env!("CARGO_BIN_EXE_rakazo-api-health");

fn cli() -> std::process::Command {
    let mut command = std::process::Command::new(BIN);
    for name in [
        LISTEN_ENV,
        DATABASE_URL_ENV,
        INTERNAL_URL_ENV,
        DB_POOL_MAX_ENV,
        AUTH_SIDECAR_TOKEN_ENV,
        WEB_ORIGIN_ENV,
        MAX_UPLOAD_SIZE_MB_ENV,
    ] {
        command.env_remove(name);
    }
    command
}

fn combined(output: &std::process::Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn check_accepts_valid_configuration_without_connecting() {
    let output = cli()
        .arg("--check")
        .env(LISTEN_ENV, "127.0.0.1:3110")
        .env(
            DATABASE_URL_ENV,
            "postgres://synthetic:synthetic@127.0.0.1:1/synthetic",
        )
        .env(INTERNAL_URL_ENV, CLOSED_INTERNAL)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", combined(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("\"event\":\"check\""), "{stdout}");
    assert!(stdout.contains("\"ok\":true"), "{stdout}");
}

#[test]
fn check_validates_the_auth_sidecar_only_when_configured() {
    let output = cli()
        .arg("--check")
        .env(
            DATABASE_URL_ENV,
            "postgres://synthetic:synthetic@127.0.0.1:1/synthetic",
        )
        .env(INTERNAL_URL_ENV, CLOSED_INTERNAL)
        .env(AUTH_SIDECAR_TOKEN_ENV, "synthetic-sidecar-token-0123456789")
        .env(WEB_ORIGIN_ENV, "https://app.example.test/")
        .env(MAX_UPLOAD_SIZE_MB_ENV, "25")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", combined(&output));

    let secret = "synthetic-short-token";
    let short = cli()
        .arg("--check")
        .env(
            DATABASE_URL_ENV,
            "postgres://synthetic:synthetic@127.0.0.1:1/synthetic",
        )
        .env(INTERNAL_URL_ENV, CLOSED_INTERNAL)
        .env(AUTH_SIDECAR_TOKEN_ENV, secret)
        .output()
        .unwrap();
    assert!(!short.status.success());
    assert!(combined(&short).contains("RAKAZO_AUTH_SIDECAR_TOKEN"));
    assert!(!combined(&short).contains(secret));
}

#[test]
fn check_rejects_bad_configuration_without_revealing_secrets() {
    let pool = cli()
        .arg("--check")
        .env(
            DATABASE_URL_ENV,
            "postgres://synthetic:synthetic@127.0.0.1:1/synthetic",
        )
        .env(INTERNAL_URL_ENV, CLOSED_INTERNAL)
        .env(DB_POOL_MAX_ENV, "0")
        .output()
        .unwrap();
    assert!(!pool.status.success());
    assert!(combined(&pool).contains("RAKAZO_API_DB_POOL_MAX"));

    let missing = cli()
        .arg("--check")
        .env(INTERNAL_URL_ENV, CLOSED_INTERNAL)
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(combined(&missing).contains("DATABASE_URL"));

    let secret = "synthetic-secret-password";
    let revealed = cli()
        .arg("--check")
        .env(DATABASE_URL_ENV, format!("not-a-url-{secret}"))
        .env(INTERNAL_URL_ENV, CLOSED_INTERNAL)
        .output()
        .unwrap();
    assert!(!revealed.status.success());
    assert!(!combined(&revealed).contains(secret));

    let unknown = cli().arg("--unknown").output().unwrap();
    assert!(!unknown.status.success());
    assert!(combined(&unknown).contains("usage"));
}

#[cfg(unix)]
#[tokio::test]
async fn sigterm_stops_the_service_promptly() {
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::process::Command;

    let mut child = Command::new(BIN)
        .env(LISTEN_ENV, "127.0.0.1:0")
        .env(
            DATABASE_URL_ENV,
            "postgres://synthetic:synthetic@127.0.0.1:1/synthetic",
        )
        .env(INTERNAL_URL_ENV, CLOSED_INTERNAL)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let listening = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
        .await
        .expect("the service should report its address")
        .unwrap()
        .expect("stdout should stay open");
    assert!(listening.contains("\"event\":\"listening\""), "{listening}");
    let address = listening
        .split("\"address\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the listening line should carry the address");

    let health = send(
        &reqwest::Client::new(),
        reqwest::Method::GET,
        &format!("http://{address}/health"),
    )
    .await;
    assert_eq!(health.status, 200);

    let pid = child.id().expect("the child should have a pid").to_string();
    let signal = std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .unwrap();
    assert!(signal.success());
    let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .expect("SIGTERM should stop the service")
        .unwrap();
    assert!(status.success(), "{status}");
}
