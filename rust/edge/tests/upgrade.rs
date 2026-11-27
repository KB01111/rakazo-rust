mod support;

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use support::{Edge, RawSession, RawUpstream, read_request_head, wait_until};

fn upgrade_request(edge: std::net::SocketAddr, path: &str, connection: &str) -> String {
    format!(
        "GET {path} HTTP/1.1\r\nHost: {edge}\r\nConnection: {connection}\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: https://app.example\r\nAuthorization: Bearer device-token\r\nCookie: session=abc\r\n\r\n"
    )
}

#[tokio::test]
async fn tunnels_the_device_upgrade_and_copies_bytes_both_ways() {
    let upstream = RawUpstream::start(|mut stream: TcpStream, records| async move {
        let (head, _rest) = read_request_head(&mut stream).await.unwrap();
        records.lock().unwrap().push(head);
        stream
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: test-accept\r\n\r\n",
            )
            .await
            .unwrap();
        let mut buffer = [0_u8; 1024];
        loop {
            match stream.read(&mut buffer).await {
                Ok(0) => break,
                Ok(read) => {
                    if stream.write_all(&buffer[..read]).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(
            upgrade_request(
                edge.addr,
                "/api/devices/connect?token=x%2Fy",
                "keep-alive, Upgrade",
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let (head, rest) = timeout(Duration::from_secs(5), read_request_head(&mut stream))
        .await
        .unwrap()
        .unwrap();
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    assert!(
        head.contains("Connection: Upgrade") || head.contains("connection: Upgrade"),
        "{head}"
    );
    assert!(
        head.contains("Upgrade: websocket") || head.contains("upgrade: websocket"),
        "{head}"
    );
    assert!(head.contains("test-accept"), "{head}");
    assert!(rest.is_empty());

    stream.write_all(b"hello-tunnel").await.unwrap();
    let mut echoed = vec![0_u8; 64];
    let read = timeout(Duration::from_secs(5), stream.read(&mut echoed))
        .await
        .expect("tunnel should echo bytes")
        .unwrap();
    assert_eq!(&echoed[..read], b"hello-tunnel");

    assert!(
        wait_until(|| !upstream.records().is_empty(), Duration::from_secs(5)).await,
        "upstream should receive the handshake"
    );
    let upstream_head = upstream.records().first().cloned().unwrap();
    assert!(
        upstream_head.starts_with("GET /api/devices/connect?token=x%2Fy HTTP/1.1"),
        "{upstream_head}"
    );
    for expected in [
        "authorization: bearer device-token",
        "cookie: session=abc",
        "origin: https://app.example",
        "sec-websocket-key: dghlihnhbxbszsbub25jzq==",
        "sec-websocket-version: 13",
    ] {
        assert!(
            upstream_head.to_ascii_lowercase().contains(expected),
            "missing {expected:?} in {upstream_head}"
        );
    }
    assert!(
        upstream_head
            .to_ascii_lowercase()
            .contains("connection: upgrade"),
        "{upstream_head}"
    );
    assert!(
        upstream_head
            .to_ascii_lowercase()
            .contains("x-forwarded-for: 127.0.0.1"),
        "{upstream_head}"
    );
    assert!(!upstream_head.to_ascii_lowercase().contains("x-remove"));

    drop(stream);
    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn half_close_is_propagated_through_the_tunnel() {
    let upstream = RawUpstream::start(|mut stream: TcpStream, _records| async move {
        let _ = read_request_head(&mut stream).await.unwrap();
        stream
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
            )
            .await
            .unwrap();
        let mut buffer = [0_u8; 1024];
        loop {
            match stream.read(&mut buffer).await {
                Ok(0) => {
                    let _ = stream.write_all(b"after-eof").await;
                    let _ = stream.shutdown().await;
                    break;
                }
                Ok(read) => {
                    if stream.write_all(&buffer[..read]).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(upgrade_request(edge.addr, "/api/devices/connect", "Upgrade").as_bytes())
        .await
        .unwrap();
    let (head, _rest) = timeout(Duration::from_secs(5), read_request_head(&mut stream))
        .await
        .unwrap()
        .unwrap();
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");

    stream.write_all(b"last-byte").await.unwrap();
    stream.shutdown().await.unwrap();
    let mut rest = Vec::new();
    timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("half-close should still allow upstream-to-client bytes")
        .unwrap();
    assert!(String::from_utf8_lossy(&rest).contains("last-byte"));
    assert!(String::from_utf8_lossy(&rest).contains("after-eof"));

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn forwards_a_401_upgrade_response_with_the_revocation_header() {
    let body = b"device revoked";
    let upstream = RawUpstream::start(move |mut stream: TcpStream, records| async move {
        let (head, _rest) = read_request_head(&mut stream).await.unwrap();
        records.lock().unwrap().push(head);
        let response = format!(
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nx-rakazo-device-revoked: true\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        let _ = stream.shutdown().await;
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut session = RawSession::connect(edge.addr).await.unwrap();
    session
        .write_all(upgrade_request(edge.addr, "/api/devices/connect", "Upgrade").as_bytes())
        .await
        .unwrap();
    let response = timeout(Duration::from_secs(5), session.read_response(false))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.status, 401);
    assert_eq!(response.header("x-rakazo-device-revoked"), Some("true"));
    assert_eq!(response.header("content-type"), Some("text/plain"));
    assert_eq!(response.body, body);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn wrong_paths_and_other_upgrades_are_404() {
    let upstream = RawUpstream::start(|mut stream: TcpStream, records| async move {
        let (head, _rest) = read_request_head(&mut stream).await.unwrap();
        records.lock().unwrap().push(head);
        let _ = stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n")
            .await;
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    for request in [
        upgrade_request(edge.addr, "/nope", "Upgrade"),
        upgrade_request(edge.addr, "/api/devices/connect/extra", "Upgrade"),
        upgrade_request(edge.addr, "/internal/devices/connect", "Upgrade"),
        format!(
            "POST /api/devices/connect HTTP/1.1\r\nHost: {}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
            edge.addr
        ),
        format!(
            "GET /api/devices/connect HTTP/1.1\r\nHost: {}\r\nConnection: Upgrade\r\nUpgrade: h2c\r\n\r\n",
            edge.addr
        ),
    ] {
        let mut session = RawSession::connect(edge.addr).await.unwrap();
        session.write_all(request.as_bytes()).await.unwrap();
        let response = timeout(Duration::from_secs(5), session.read_response(false))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.status, 404, "{request}");
    }

    assert!(
        upstream.records().is_empty(),
        "denied upgrades must not reach the API"
    );

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn upstream_abort_before_the_handshake_returns_502() {
    let upstream = RawUpstream::start(|mut stream: TcpStream, _records| async move {
        let _ = read_request_head(&mut stream).await.unwrap();
        let _ = stream.shutdown().await;
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut session = RawSession::connect(edge.addr).await.unwrap();
    session
        .write_all(upgrade_request(edge.addr, "/api/devices/connect", "Upgrade").as_bytes())
        .await
        .unwrap();
    let response = timeout(Duration::from_secs(5), session.read_response(false))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.status, 502);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn upstream_abort_after_the_handshake_closes_both_sides() {
    let upstream = RawUpstream::start(|mut stream: TcpStream, _records| async move {
        let _ = read_request_head(&mut stream).await.unwrap();
        let _ = stream
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
            )
            .await;
        let _ = stream.shutdown().await;
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(upgrade_request(edge.addr, "/api/devices/connect", "Upgrade").as_bytes())
        .await
        .unwrap();
    let (head, _rest) = timeout(Duration::from_secs(5), read_request_head(&mut stream))
        .await
        .unwrap()
        .unwrap();
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");

    let mut rest = Vec::new();
    timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("client side should close after the upstream aborts")
        .unwrap();
    assert!(rest.is_empty());

    drop(stream);
    edge.stop().await;
    upstream.stop().await;
}
