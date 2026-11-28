mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use http::{Request, StatusCode};
use hyper::body::Incoming;
use rakazo_edge::config::{CLIENT_IP_HEADER_ENV, LISTEN_ENV, ROUTES_ENV, UPSTREAM_ENV};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;

use support::{TestClient, Upstream, body_empty, body_full, response};

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

struct TempRoutes(PathBuf);

impl TempRoutes {
    fn new(contents: &str) -> Self {
        let id = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rakazo-edge-cli-routes-{}-{id}.toml",
            std::process::id()
        ));
        fs::write(&path, contents).unwrap();
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for TempRoutes {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn edge_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rakazo-edge"));
    // Tests start with no inherited edge configuration, so a developer's shell cannot change them.
    for name in [LISTEN_ENV, UPSTREAM_ENV, ROUTES_ENV, CLIENT_IP_HEADER_ENV] {
        command.env_remove(name);
    }
    command
}

#[tokio::test]
async fn check_accepts_a_valid_routes_file() {
    let routes = TempRoutes::new(
        r#"
[upstreams]
health = "http://127.0.0.1:3110"

[routes]
"GET /health" = { mode = "on", upstream = "health" }
"GET /ready" = { mode = "on", upstream = "health" }
"/api/*" = "off"
"#,
    );
    let output = edge_command()
        .arg("--check")
        .env("RAKAZO_EDGE_UPSTREAM", "http://127.0.0.1:3100")
        .env("RAKAZO_EDGE_ROUTES", routes.path())
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("\"ok\":true"));
}

#[tokio::test]
async fn check_rejects_bad_configuration() {
    let shadow = TempRoutes::new("[routes]\n\"/api/*\" = \"shadow\"\n");
    let unknown_key = TempRoutes::new("[routes]\n\"not-a-route\" = \"off\"\n");
    let unknown_upstream =
        TempRoutes::new("[routes]\n\"GET /health\" = { mode = \"on\", upstream = \"missing\" }\n");
    let cases = [
        (
            edge_command()
                .arg("--check")
                .env("RAKAZO_EDGE_UPSTREAM", "http://127.0.0.1:3100")
                .env("RAKAZO_EDGE_ROUTES", shadow.path())
                .output(),
            "not implemented",
        ),
        (
            edge_command()
                .arg("--check")
                .env("RAKAZO_EDGE_UPSTREAM", "http://127.0.0.1:3100")
                .env("RAKAZO_EDGE_ROUTES", unknown_key.path())
                .output(),
            "invalid route",
        ),
        (
            edge_command()
                .arg("--check")
                .env("RAKAZO_EDGE_UPSTREAM", "http://127.0.0.1:3100")
                .env("RAKAZO_EDGE_ROUTES", unknown_upstream.path())
                .output(),
            "unknown upstream",
        ),
        (
            edge_command().arg("--check").output(),
            "RAKAZO_EDGE_UPSTREAM is required",
        ),
        (
            edge_command()
                .arg("--check")
                .env("RAKAZO_EDGE_UPSTREAM", "https://127.0.0.1:3100")
                .output(),
            "scheme must be http",
        ),
        (
            edge_command()
                .arg("--check")
                .env("RAKAZO_EDGE_UPSTREAM", "http://127.0.0.1:3100")
                .env("RAKAZO_EDGE_LISTEN", "not-an-address")
                .output(),
            "not a socket address",
        ),
    ];
    for (output, expected) in cases {
        let output = output.await.unwrap();
        assert!(!output.status.success(), "should fail: {expected}");
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            combined.contains(expected),
            "expected {expected:?} in {combined}"
        );
    }
}

#[tokio::test]
async fn non_unicode_environment_returns_a_configuration_error() {
    let output = edge_command()
        .arg("--check")
        .env(UPSTREAM_ENV, non_unicode_os())
        .output()
        .await
        .unwrap();
    assert!(!output.status.success());
    let combined = combined_output(&output);
    assert!(
        !combined.to_ascii_lowercase().contains("panicked"),
        "{combined}"
    );
    assert!(combined.contains("must be valid Unicode"), "{combined}");
}

#[tokio::test]
async fn non_unicode_argument_returns_a_usage_error() {
    let output = edge_command().arg(non_unicode_os()).output().await.unwrap();
    assert!(!output.status.success());
    let combined = combined_output(&output);
    assert!(
        !combined.to_ascii_lowercase().contains("panicked"),
        "{combined}"
    );
    assert!(
        combined.contains("arguments must be valid Unicode"),
        "{combined}"
    );
}

fn combined_output(output: &std::process::Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn non_unicode_os() -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(vec![0xff])
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[0xd800])
    }
}

#[tokio::test]
async fn logs_redact_query_strings_and_secret_headers() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_full(Bytes::from_static(b"ok")))
    })
    .await;

    let mut child = edge_command()
        .env("RAKAZO_EDGE_LISTEN", "127.0.0.1:0")
        .env("RAKAZO_EDGE_UPSTREAM", upstream.url())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let listening = timeout(Duration::from_secs(10), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let address = listening
        .split("\"address\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .and_then(|value| value.parse::<std::net::SocketAddr>().ok())
        .unwrap_or_else(|| panic!("bad listening line: {listening}"));

    let client = TestClient::new();
    let result = client
        .send(
            address,
            "GET",
            "/api/log?token=supersecret",
            &[
                ("cookie", "session=supersecret"),
                ("authorization", "Bearer supersecret"),
                ("sec-websocket-key", "supersecret"),
            ],
            body_empty(),
        )
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::OK);

    let mut captured = vec![listening];
    loop {
        let line = timeout(Duration::from_secs(5), lines.next_line())
            .await
            .expect("edge should log the request")
            .unwrap()
            .expect("stdout should stay open");
        captured.push(line.clone());
        if line.contains("\"event\":\"request\"") {
            break;
        }
    }
    let _ = child.kill().await;
    let joined = captured.join("\n");
    assert!(joined.contains("\"path\":\"/api/log\""), "{joined}");
    assert!(!joined.contains("supersecret"), "{joined}");
    assert!(!joined.to_ascii_lowercase().contains("cookie"), "{joined}");
    assert!(
        !joined.to_ascii_lowercase().contains("authorization"),
        "{joined}"
    );
    assert!(
        !joined.to_ascii_lowercase().contains("sec-websocket"),
        "{joined}"
    );

    upstream.stop().await;
}
