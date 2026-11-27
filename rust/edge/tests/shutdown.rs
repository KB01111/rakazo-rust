mod support;

use std::convert::Infallible;
use std::future::pending;
use std::time::Duration;

use bytes::Bytes;
use http::{Request, StatusCode};
use http_body::Frame;
use hyper::body::Incoming;
#[cfg(unix)]
use tokio::io::AsyncBufReadExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::time::timeout;

use rakazo_edge::shutdown::ServeOptions;
use support::{Edge, TestClient, Upstream, body_empty, body_full, body_stream, response};

#[cfg(unix)]
async fn wait_for_connection_refused(address: std::net::SocketAddr) {
    timeout(Duration::from_secs(5), async {
        loop {
            if TcpStream::connect(address).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("new connections should be refused after shutdown starts");
}

#[tokio::test]
async fn an_ordinary_request_finishes_during_shutdown_and_new_connections_are_refused() {
    let release = std::sync::Arc::new(Semaphore::new(0));
    let upstream = Upstream::start({
        let release = std::sync::Arc::clone(&release);
        move |_request: Request<Incoming>, _peer| {
            let release = std::sync::Arc::clone(&release);
            async move {
                let _permit = release.acquire().await;
                response(StatusCode::OK, body_full(Bytes::from_static(b"finished")))
            }
        }
    })
    .await;
    let edge = Edge::start_with(
        &upstream.url(),
        ServeOptions {
            shutdown_grace: Duration::from_secs(2),
            ..ServeOptions::default()
        },
    )
    .await;
    let client = TestClient::new();

    let request = tokio::spawn(async move {
        client
            .send(edge.addr, "GET", "/slow", &[], body_empty())
            .await
    });
    assert!(
        support::wait_until(|| !upstream.records().is_empty(), Duration::from_secs(5)).await,
        "upstream should start the request"
    );

    edge.trigger_shutdown();
    #[cfg(unix)]
    wait_for_connection_refused(edge.addr).await;
    release.add_permits(1);

    let result = timeout(Duration::from_secs(5), request)
        .await
        .expect("in-flight request should finish")
        .unwrap()
        .unwrap();
    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.body, Bytes::from_static(b"finished"));

    let address = edge.addr;
    edge.wait_for_stop().await.unwrap();
    assert!(
        TcpStream::connect(address).await.is_err(),
        "the listener should be closed after shutdown"
    );
    upstream.stop().await;
}

#[tokio::test]
async fn idle_connections_close_when_shutdown_starts() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start_with(
        &upstream.url(),
        ServeOptions {
            shutdown_grace: Duration::from_secs(2),
            ..ServeOptions::default()
        },
    )
    .await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    edge.trigger_shutdown();
    let mut buffer = [0_u8; 16];
    let read = timeout(Duration::from_secs(5), stream.read(&mut buffer))
        .await
        .expect("idle connection should close promptly");
    match read {
        Ok(0) => {}
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
        other => panic!("unexpected idle-close result: {other:?}"),
    }

    edge.wait_for_stop().await.unwrap();
    upstream.stop().await;
}

#[tokio::test]
async fn a_connection_that_finishes_a_request_during_shutdown_then_closes() {
    let release = std::sync::Arc::new(Semaphore::new(0));
    let upstream = Upstream::start({
        let release = std::sync::Arc::clone(&release);
        move |_request: Request<Incoming>, _peer| {
            let release = std::sync::Arc::clone(&release);
            async move {
                let _permit = release.acquire().await;
                response(StatusCode::OK, body_full(Bytes::from_static(b"finished")))
            }
        }
    })
    .await;
    let edge = Edge::start_with(
        &upstream.url(),
        ServeOptions {
            shutdown_grace: Duration::from_secs(2),
            ..ServeOptions::default()
        },
    )
    .await;

    let mut session = support::RawSession::connect(edge.addr).await.unwrap();
    session
        .write_all(
            format!(
                "GET /finish HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    assert!(
        support::wait_until(|| !upstream.records().is_empty(), Duration::from_secs(5)).await,
        "upstream should start the request"
    );

    edge.trigger_shutdown();
    release.add_permits(1);
    let response = timeout(Duration::from_secs(5), session.read_response(false))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.status, 200);
    timeout(Duration::from_secs(1), session.read_eof())
        .await
        .expect("keep-alive connection should close after the in-flight response")
        .unwrap();

    edge.wait_for_stop().await.unwrap();
    upstream.stop().await;
}

#[tokio::test]
async fn a_stream_is_cut_at_the_shutdown_grace_deadline() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Frame<Bytes>, Infallible>>(4);
        sender
            .send(Ok(Frame::data(Bytes::from_static(b"first"))))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _sender = sender;
            pending::<()>().await;
        });
        response(StatusCode::OK, body_stream(receiver))
    })
    .await;
    let edge = Edge::start_with(
        &upstream.url(),
        ServeOptions {
            shutdown_grace: Duration::from_millis(100),
            ..ServeOptions::default()
        },
    )
    .await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(
            format!(
                "GET /stream HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut buffer = [0_u8; 8192];
    let read = timeout(Duration::from_secs(5), stream.read(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    assert!(read > 0);

    edge.trigger_shutdown();
    let mut rest = Vec::new();
    timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("stream should be cut at the grace deadline")
        .unwrap();

    edge.wait_for_stop().await.unwrap();
    upstream.stop().await;
}

#[tokio::test]
async fn an_upgrade_tunnel_is_cut_at_the_shutdown_grace_deadline() {
    let upstream = support::RawUpstream::start(|mut stream: TcpStream, _records| async move {
        let _ = support::read_request_head(&mut stream).await.unwrap();
        let _ = stream
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
            )
            .await;
        pending::<()>().await;
    })
    .await;
    let edge = Edge::start_with(
        &upstream.url(),
        ServeOptions {
            shutdown_grace: Duration::from_millis(100),
            ..ServeOptions::default()
        },
    )
    .await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(
            format!(
                "GET /api/devices/connect HTTP/1.1\r\nHost: {}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let (head, _rest) = timeout(
        Duration::from_secs(5),
        support::read_request_head(&mut stream),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");

    edge.trigger_shutdown();
    let mut rest = Vec::new();
    timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("upgrade should be cut at the grace deadline")
        .unwrap();

    edge.wait_for_stop().await.unwrap();
    upstream.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn sigterm_stops_accepting_and_exits_cleanly() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_full(Bytes::from_static(b"ok")))
    })
    .await;

    let mut child = Command::new(env!("CARGO_BIN_EXE_rakazo-edge"))
        .env("RAKAZO_EDGE_LISTEN", "127.0.0.1:0")
        .env("RAKAZO_EDGE_UPSTREAM", upstream.url())
        .env_remove("RAKAZO_EDGE_ROUTES")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    let listening = timeout(Duration::from_secs(10), lines.next_line())
        .await
        .expect("edge should print its listening address")
        .unwrap()
        .unwrap();
    let address = listening
        .split("\"address\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .and_then(|value| value.parse::<std::net::SocketAddr>().ok())
        .unwrap_or_else(|| panic!("bad listening line: {listening}"));

    let status = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().unwrap().to_string())
        .status()
        .await
        .unwrap();
    assert!(status.success());

    let exit = timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("edge should exit after SIGTERM")
        .unwrap();
    assert!(exit.success(), "edge exited with {exit}");

    assert!(
        TcpStream::connect(address).await.is_err(),
        "the listener should be closed after SIGTERM"
    );

    upstream.stop().await;
}
