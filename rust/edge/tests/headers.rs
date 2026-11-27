mod support;

use std::time::Duration;

use bytes::Bytes;
use http::header::{HeaderValue, SET_COOKIE};
use http::{Request, StatusCode};
use hyper::body::Incoming;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

use support::{
    Edge, RawSession, RawUpstream, TestClient, Upstream, body_empty, body_full, read_request_head,
    response, wait_until,
};

#[tokio::test]
async fn forwards_duplicate_headers_with_their_casing() {
    let upstream = RawUpstream::start(|mut stream: TcpStream, records| async move {
        let (head, _rest) = read_request_head(&mut stream).await.unwrap();
        records.lock().unwrap().push(head);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let _ = stream.shutdown().await;
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut session = RawSession::connect(edge.addr).await.unwrap();
    session
        .write_all(
            format!(
                "GET /headers HTTP/1.1\r\nHost: {}\r\nX-Custom: One\r\nx-custom: Two\r\nX-MiXeD-CaSe: Value\r\nConnection: close\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let response = session.read_response(false).await.unwrap();
    assert_eq!(response.status, 200);

    assert!(
        wait_until(|| !upstream.records().is_empty(), Duration::from_secs(5)).await,
        "upstream should receive the request"
    );
    let head = upstream.records().first().cloned().unwrap();
    assert!(head.contains("X-Custom: One"), "{head}");
    assert!(head.contains("x-custom: Two"), "{head}");
    assert!(head.contains("X-MiXeD-CaSe: Value"), "{head}");
    let first = head.find("X-Custom: One").unwrap();
    let second = head.find("x-custom: Two").unwrap();
    assert!(first < second, "duplicate header order changed: {head}");

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn appends_the_peer_to_a_spoofed_xff_chain() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let result = client
        .send(
            edge.addr,
            "GET",
            "/xff",
            &[
                ("x-forwarded-for", "198.51.100.1, 203.0.113.5"),
                ("x-real-ip", "198.51.100.9"),
            ],
            body_empty(),
        )
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::OK);

    let record = upstream.last().unwrap();
    assert_eq!(
        record.header("x-forwarded-for"),
        Some("198.51.100.1, 203.0.113.5, 127.0.0.1")
    );
    assert_eq!(record.header("x-real-ip"), Some("198.51.100.9"));

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn strips_hop_by_hop_headers_and_connection_tokens() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut session = RawSession::connect(edge.addr).await.unwrap();
    session
        .write_all(
            format!(
                "GET /hop HTTP/1.1\r\nHost: {}\r\nConnection: close, X-Remove\r\nX-Remove: secret\r\nKeep-Alive: timeout=5\r\nProxy-Connection: close\r\nProxy-Authorization: Basic abc\r\nTE: trailers\r\nTrailer: x-trailer\r\nX-Keep: yes\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let response = session.read_response(false).await.unwrap();
    assert_eq!(response.status, 200);

    let record = upstream.last().unwrap();
    for name in [
        "x-remove",
        "keep-alive",
        "proxy-connection",
        "proxy-authorization",
        "te",
        "trailer",
        "connection",
        "transfer-encoding",
    ] {
        assert_eq!(record.header(name), None, "{name} should be stripped");
    }
    assert_eq!(record.header("x-keep"), Some("yes"));

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn preserves_each_set_cookie_value_separately() {
    let expires = "session=abc; Path=/; Expires=Wed, 21 Oct 2015 07:28:00 GMT";
    let other = "theme=dark; Path=/; HttpOnly";
    let upstream = Upstream::start(move |_request: Request<Incoming>, _peer| async move {
        let mut response = response(StatusCode::OK, body_empty());
        response
            .headers_mut()
            .append(SET_COOKIE, HeaderValue::from_static(expires));
        response
            .headers_mut()
            .append(SET_COOKIE, HeaderValue::from_static(other));
        response
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let result = client
        .send(edge.addr, "GET", "/cookies", &[], body_empty())
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.header_values("set-cookie"), [expires, other]);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn strips_response_hop_by_hop_headers() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        let mut response = response(StatusCode::OK, body_full(Bytes::from_static(b"ok")));
        response
            .headers_mut()
            .insert("connection", HeaderValue::from_static("close, X-Remove"));
        response
            .headers_mut()
            .insert("x-remove", HeaderValue::from_static("secret"));
        response
            .headers_mut()
            .insert("keep-alive", HeaderValue::from_static("timeout=5"));
        response
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let result = client
        .send(edge.addr, "GET", "/response-headers", &[], body_empty())
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.body, Bytes::from_static(b"ok"));
    assert_eq!(result.header("x-remove"), None);
    assert_eq!(result.header("connection"), None);
    assert_eq!(result.header("keep-alive"), None);
    assert_eq!(result.header("content-length"), Some("2"));

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn forwards_a_twelve_kibibyte_cookie_and_one_hundred_fifty_headers() {
    let cookie = format!("session={}", "a".repeat(12 * 1024));
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let mut headers: Vec<(String, String)> = vec![("cookie".to_string(), cookie.clone())];
    for index in 0..150 {
        headers.push((format!("x-many-{index}"), format!("value-{index}")));
    }
    let borrowed = headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect::<Vec<_>>();

    let result = client
        .send(edge.addr, "GET", "/many-headers", &borrowed, body_empty())
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::OK);

    let record = upstream.last().unwrap();
    assert_eq!(record.header("cookie"), Some(cookie.as_str()));
    assert_eq!(record.header("x-many-0"), Some("value-0"));
    assert_eq!(record.header("x-many-149"), Some("value-149"));

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn forwards_api_headers_untouched() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let mut headers = vec![
        ("authorization", "Bearer opaque-token"),
        ("cookie", "session=opaque"),
        ("origin", "https://app.example"),
        ("referer", "https://app.example/threads"),
        ("accept", "text/event-stream"),
        ("accept-language", "en-US"),
        ("accept-encoding", "gzip"),
        ("content-type", "application/json"),
        ("range", "bytes=0-10"),
        ("if-none-match", "\"etag\""),
        ("x-request-id", "request-1"),
        ("x-rakazo-build", "build-1"),
    ];
    let dynamic_names = (0..10)
        .map(|index| format!("x-rakazo-{index}"))
        .collect::<Vec<_>>();
    for name in &dynamic_names {
        headers.push((name.as_str(), "value"));
    }
    let result = client
        .send(edge.addr, "GET", "/api/headers", &headers, body_empty())
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::OK);

    let record = upstream.last().unwrap();
    assert_eq!(record.header("authorization"), Some("Bearer opaque-token"));
    assert_eq!(record.header("cookie"), Some("session=opaque"));
    assert_eq!(record.header("origin"), Some("https://app.example"));
    assert_eq!(record.header("accept"), Some("text/event-stream"));
    assert_eq!(record.header("x-request-id"), Some("request-1"));
    assert_eq!(record.header("x-rakazo-0"), Some("value"));

    edge.stop().await;
    upstream.stop().await;
}
