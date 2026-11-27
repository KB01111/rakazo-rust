mod support;

use std::time::Duration;

use bytes::Bytes;
use http::header::{CONTENT_LENGTH, HeaderValue};
use http::{Request, StatusCode};
use hyper::body::Incoming;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::time::timeout;

use rakazo_edge::shutdown::ServeOptions;
use support::{
    Edge, RawSession, TestClient, Upstream, body_empty, body_full, response, wait_until,
};

#[tokio::test]
async fn head_204_and_304_responses_have_no_body() {
    let upstream = Upstream::start(|request: Request<Incoming>, _peer| async move {
        match request.uri().path() {
            "/head" => {
                let mut response =
                    response(StatusCode::OK, body_full(Bytes::from_static(b"hello")));
                response
                    .headers_mut()
                    .insert(CONTENT_LENGTH, HeaderValue::from_static("5"));
                response
                    .headers_mut()
                    .insert("x-kind", HeaderValue::from_static("head"));
                response
            }
            "/no-content" => {
                let mut response = response(StatusCode::NO_CONTENT, body_empty());
                response
                    .headers_mut()
                    .insert("x-kind", HeaderValue::from_static("204"));
                response
            }
            "/not-modified" => {
                let mut response = response(StatusCode::NOT_MODIFIED, body_empty());
                response
                    .headers_mut()
                    .insert("etag", HeaderValue::from_static("\"abc\""));
                response
            }
            _ => response(StatusCode::NOT_FOUND, body_empty()),
        }
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let head = client
        .send(edge.addr, "HEAD", "/head", &[], body_empty())
        .await
        .unwrap();
    assert_eq!(head.status, StatusCode::OK);
    assert!(head.body.is_empty());
    assert_eq!(head.header("content-length"), Some("5"));
    assert_eq!(head.header("x-kind"), Some("head"));

    let no_content = client
        .send(edge.addr, "GET", "/no-content", &[], body_empty())
        .await
        .unwrap();
    assert_eq!(no_content.status, StatusCode::NO_CONTENT);
    assert!(no_content.body.is_empty());
    assert_eq!(no_content.header("x-kind"), Some("204"));

    let not_modified = client
        .send(edge.addr, "GET", "/not-modified", &[], body_empty())
        .await
        .unwrap();
    assert_eq!(not_modified.status, StatusCode::NOT_MODIFIED);
    assert!(not_modified.body.is_empty());
    assert_eq!(not_modified.header("etag"), Some("\"abc\""));

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn proxies_health_and_ready() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_full(Bytes::from_static(b"ok")))
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    for path in ["/health", "/ready"] {
        let result = client
            .send(edge.addr, "GET", path, &[], body_empty())
            .await
            .unwrap();
        assert_eq!(result.status, StatusCode::OK);
        assert_eq!(result.body, Bytes::from_static(b"ok"));
    }

    let paths = upstream
        .records()
        .iter()
        .map(|record| record.uri.path().to_string())
        .collect::<Vec<_>>();
    assert_eq!(paths, ["/health", "/ready"]);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn denies_internal_paths_without_contacting_the_api() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    for path in [
        "/internal",
        "/internal/health",
        "/internal/metrics?secret=1",
        "/foo/../internal/health",
        "/%2e/internal/health",
        "/%2E/internal/health",
        "/%69nternal/health",
        "/foo/%2e%2e/internal/health?query=1",
        "/foo/%2E%2E/internal/health",
    ] {
        let result = client
            .send(edge.addr, "GET", path, &[], body_empty())
            .await
            .unwrap();
        assert_eq!(result.status, StatusCode::NOT_FOUND, "{path}");
    }
    assert!(
        upstream.records().is_empty(),
        "the API must not see internal routes"
    );

    let proxied = client
        .send(edge.addr, "GET", "/internals", &[], body_empty())
        .await
        .unwrap();
    assert_eq!(proxied.status, StatusCode::OK);
    assert_eq!(upstream.records().len(), 1);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn proxies_extension_methods() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    for method in ["QUERY", "PROPFIND", "PATCH", "OPTIONS"] {
        let result = client
            .send(edge.addr, method, "/api/extension", &[], body_empty())
            .await
            .unwrap();
        assert_eq!(result.status, StatusCode::OK, "{method}");
    }

    let methods = upstream
        .records()
        .iter()
        .map(|record| record.method.as_str().to_string())
        .collect::<Vec<_>>();
    assert_eq!(methods, ["QUERY", "PROPFIND", "PATCH", "OPTIONS"]);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn preserves_raw_paths_and_query() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let paths = [
        "/a%2Fb?x=1",
        "//double/slash",
        "/trailing?",
        "/a/%2e%2e/b",
        "/encoded%20space?q=%2F",
    ];
    for path in paths {
        let result = client
            .send(edge.addr, "GET", path, &[], body_empty())
            .await
            .unwrap();
        assert_eq!(result.status, StatusCode::OK, "{path}");
    }

    let seen = upstream
        .records()
        .iter()
        .map(|record| {
            record
                .uri
                .path_and_query()
                .map(|value| value.as_str().to_string())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    assert_eq!(seen, paths);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn conflicting_framing_never_reaches_upstream_as_both() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut session = RawSession::connect(edge.addr).await.unwrap();
    session
        .write_all(
            format!(
                "POST /conflict HTTP/1.1\r\nHost: {}\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let result = timeout(Duration::from_secs(5), session.read_response(false)).await;
    match result {
        Ok(Ok(response)) => assert!(
            response.status == 400 || response.status == 200,
            "unexpected status {}",
            response.status
        ),
        Ok(Err(_)) => {
            // A server may answer and close without a readable body; a close is also a rejection.
        }
        Err(_) => panic!("edge did not settle conflicting framing"),
    }

    if let Some(record) = upstream.last() {
        assert!(
            !(record.header("content-length").is_some()
                && record.header("transfer-encoding").is_some()),
            "the edge must never forward both framings"
        );
    }

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn keep_alive_reuses_the_client_and_upstream_connections() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_full(Bytes::from_static(b"ok")))
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut session = RawSession::connect(edge.addr).await.unwrap();
    for _ in 0..2 {
        session
            .write_all(
                format!(
                    "GET /keep-alive HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\n\r\n",
                    edge.addr
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let response = timeout(Duration::from_secs(5), session.read_response(false))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"ok");
    }

    let records = upstream.records();
    assert_eq!(records.len(), 2);
    assert_eq!(
        records[0].peer, records[1].peer,
        "the edge should reuse its upstream connection"
    );

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn idle_client_connection_closes_after_the_header_read_timeout() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_empty())
    })
    .await;
    let edge = Edge::start_with(
        &upstream.url(),
        ServeOptions {
            header_read_timeout: Duration::from_millis(100),
            shutdown_grace: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(1),
            upstream_idle_timeout: Duration::from_secs(1),
        },
    )
    .await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    let mut buffer = [0_u8; 16];
    let read = timeout(Duration::from_secs(2), stream.read(&mut buffer))
        .await
        .expect("idle connection should be closed by the header read timeout")
        .unwrap();
    assert_eq!(read, 0);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn upstream_request_records_are_not_retried() {
    let upstream = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        let mut response = response(StatusCode::OK, body_full(Bytes::from_static(b"once")));
        response
            .headers_mut()
            .insert("x-once", HeaderValue::from_static("1"));
        response
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let result = client
        .send(edge.addr, "POST", "/once", &[], body_empty())
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.body, Bytes::from_static(b"once"));
    assert!(
        wait_until(|| upstream.records().len() == 1, Duration::from_secs(5)).await,
        "one client request must produce exactly one upstream request"
    );

    edge.stop().await;
    upstream.stop().await;
}
