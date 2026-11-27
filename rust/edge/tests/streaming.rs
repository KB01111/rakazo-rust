mod support;

use std::convert::Infallible;
use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use http::{HeaderValue, Method, Request, Response, StatusCode};
use http_body::Frame;
use http_body_util::BodyExt;
use hyper::body::Incoming;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::timeout;

use support::{
    Edge, RawSession, TestBody, TestClient, Upstream, body_empty, body_from_incoming, body_full,
    body_stream, response, wait_until,
};

struct DropPermit(Arc<Semaphore>);

impl Drop for DropPermit {
    fn drop(&mut self) {
        self.0.add_permits(1);
    }
}

#[tokio::test]
async fn forwards_method_raw_uri_status_and_body() {
    let upstream = Upstream::start(|request: Request<Incoming>, _peer| async move {
        let method = request.method().clone();
        let uri = request.uri().clone();
        let mut response = response(StatusCode::CREATED, body_from_incoming(request.into_body()));
        response.headers_mut().insert(
            "x-echo-method",
            HeaderValue::from_str(method.as_str()).unwrap(),
        );
        response.headers_mut().insert(
            "x-echo-uri",
            HeaderValue::from_str(&uri.to_string()).unwrap(),
        );
        response
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let result = client
        .send(
            edge.addr,
            "POST",
            "/echo/x%2Fy?z=1",
            &[],
            body_full(Bytes::from_static(b"payload")),
        )
        .await
        .unwrap();

    assert_eq!(result.status, StatusCode::CREATED);
    assert_eq!(result.body, Bytes::from_static(b"payload"));
    assert_eq!(result.header("x-echo-method"), Some("POST"));
    assert_eq!(result.header("x-echo-uri"), Some("/echo/x%2Fy?z=1"));

    let record = upstream.last().unwrap();
    assert_eq!(record.method, Method::POST);
    assert_eq!(
        record.uri.path_and_query().map(|value| value.as_str()),
        Some("/echo/x%2Fy?z=1")
    );
    assert_eq!(record.version, http::Version::HTTP_11);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn streams_a_twenty_mebibyte_request_body() {
    let upstream = Upstream::start(|request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_from_incoming(request.into_body()))
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();
    let payload = Bytes::from(vec![0x5a_u8; 20 * 1024 * 1024]);

    let result = timeout(
        Duration::from_secs(60),
        client.send(edge.addr, "POST", "/large", &[], body_full(payload.clone())),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.body.len(), payload.len());
    assert_eq!(result.body, payload);

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn forwards_a_chunked_request_body() {
    let upstream = Upstream::start(|request: Request<Incoming>, _peer| async move {
        let body = request.into_body().collect().await.unwrap().to_bytes();
        response(StatusCode::OK, body_full(body))
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Frame<Bytes>, Infallible>>(8);
    sender
        .send(Ok(Frame::data(Bytes::from_static(b"one"))))
        .await
        .unwrap();
    sender
        .send(Ok(Frame::data(Bytes::from_static(b"two"))))
        .await
        .unwrap();
    sender
        .send(Ok(Frame::data(Bytes::from_static(b"three"))))
        .await
        .unwrap();
    drop(sender);

    let result = client
        .send(edge.addr, "POST", "/chunked", &[], body_stream(receiver))
        .await
        .unwrap();

    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.body, Bytes::from_static(b"onetwothree"));

    let record = upstream.last().unwrap();
    assert!(
        record
            .header("transfer-encoding")
            .is_some_and(|value| value.contains("chunked")),
        "edge should reframe the unknown-length body as chunked"
    );

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn sse_first_chunk_arrives_before_the_stream_finishes() {
    let release = Arc::new(Semaphore::new(0));
    let upstream = Upstream::start({
        let release = Arc::clone(&release);
        move |_request: Request<Incoming>, _peer| {
            let release = Arc::clone(&release);
            async move {
                let (sender, receiver) =
                    tokio::sync::mpsc::channel::<Result<Frame<Bytes>, Infallible>>(8);
                sender
                    .send(Ok(Frame::data(Bytes::from_static(b"data: first\n\n"))))
                    .await
                    .unwrap();
                tokio::spawn(async move {
                    let _permit = release.acquire().await;
                    let _ = sender
                        .send(Ok(Frame::data(Bytes::from_static(b"data: second\n\n"))))
                        .await;
                });
                let mut response = response(StatusCode::OK, body_stream(receiver));
                response
                    .headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
                response
            }
        }
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(
            format!(
                "GET /events HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();

    let mut first = vec![0_u8; 16 * 1024];
    let read = timeout(Duration::from_secs(5), stream.read(&mut first))
        .await
        .expect("first SSE chunk must not wait for the stream to finish")
        .unwrap();
    assert!(read > 0);
    assert!(
        String::from_utf8_lossy(&first[..read]).contains("data: first"),
        "first read: {}",
        String::from_utf8_lossy(&first[..read])
    );

    release.add_permits(1);
    let mut rest = Vec::new();
    timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("stream should finish after release")
        .unwrap();
    assert!(String::from_utf8_lossy(&rest).contains("data: second"));

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn ndjson_first_line_arrives_before_the_stream_finishes() {
    let release = Arc::new(Semaphore::new(0));
    let upstream = Upstream::start({
        let release = Arc::clone(&release);
        move |_request: Request<Incoming>, _peer| {
            let release = Arc::clone(&release);
            async move {
                let (sender, receiver) =
                    tokio::sync::mpsc::channel::<Result<Frame<Bytes>, Infallible>>(8);
                sender
                    .send(Ok(Frame::data(Bytes::from_static(
                        b"{\"event\":\"one\"}\n",
                    ))))
                    .await
                    .unwrap();
                tokio::spawn(async move {
                    let _permit = release.acquire().await;
                    let _ = sender
                        .send(Ok(Frame::data(Bytes::from_static(
                            b"{\"event\":\"two\"}\n",
                        ))))
                        .await;
                });
                let mut response = response(StatusCode::OK, body_stream(receiver));
                response.headers_mut().insert(
                    CONTENT_TYPE,
                    HeaderValue::from_static("application/x-ndjson"),
                );
                response
            }
        }
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(
            format!(
                "GET /lines HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();

    let mut first = vec![0_u8; 16 * 1024];
    let read = timeout(Duration::from_secs(5), stream.read(&mut first))
        .await
        .expect("first NDJSON line must not wait for the stream to finish")
        .unwrap();
    assert!(
        String::from_utf8_lossy(&first[..read]).contains("{\"event\":\"one\"}"),
        "first read: {}",
        String::from_utf8_lossy(&first[..read])
    );

    release.add_permits(1);
    let mut rest = Vec::new();
    timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("stream should finish after release")
        .unwrap();
    assert!(String::from_utf8_lossy(&rest).contains("{\"event\":\"two\"}"));

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn binary_stream_first_chunk_arrives_before_the_stream_finishes() {
    let release = Arc::new(Semaphore::new(0));
    let first_chunk = Bytes::from(vec![0xff_u8; 64 * 1024]);
    let upstream = Upstream::start({
        let release = Arc::clone(&release);
        let first_chunk = first_chunk.clone();
        move |_request: Request<Incoming>, _peer| {
            let release = Arc::clone(&release);
            let first_chunk = first_chunk.clone();
            async move {
                let (sender, receiver) =
                    tokio::sync::mpsc::channel::<Result<Frame<Bytes>, Infallible>>(8);
                sender.send(Ok(Frame::data(first_chunk))).await.unwrap();
                tokio::spawn(async move {
                    let _permit = release.acquire().await;
                    let _ = sender
                        .send(Ok(Frame::data(Bytes::from_static(b"tail"))))
                        .await;
                });
                let mut response = response(StatusCode::OK, body_stream(receiver));
                response
                    .headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("application/zip"));
                response
            }
        }
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(
            format!(
                "GET /download HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();

    let mut first = vec![0_u8; 16 * 1024];
    let read = timeout(Duration::from_secs(5), stream.read(&mut first))
        .await
        .expect("first binary chunk must not wait for the stream to finish")
        .unwrap();
    assert!(read > 0);
    let head_and_body = &first[..read];
    assert!(
        head_and_body
            .windows(4)
            .any(|window| window == [0xff, 0xff, 0xff, 0xff]),
        "first read should already contain payload bytes"
    );

    release.add_permits(1);
    let mut rest = Vec::new();
    timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("stream should finish after release")
        .unwrap();
    assert!(rest.windows(4).any(|window| window == b"tail"));

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn client_abort_drops_the_upstream_request() {
    let dropped = Arc::new(Semaphore::new(0));
    let upstream = Upstream::start({
        let dropped = Arc::clone(&dropped);
        move |_request: Request<Incoming>, _peer| {
            let dropped = Arc::clone(&dropped);
            async move {
                let _guard = DropPermit(dropped);
                pending::<Response<TestBody>>().await
            }
        }
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(
            format!(
                "GET /slow HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();

    assert!(
        wait_until(|| !upstream.records().is_empty(), Duration::from_secs(5)).await,
        "upstream should receive the request"
    );
    drop(stream);

    let _ = timeout(Duration::from_secs(5), dropped.acquire())
        .await
        .expect("edge should cancel the upstream request when the client disconnects")
        .unwrap();

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn upstream_refused_returns_502() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let refused = listener.local_addr().unwrap();
    drop(listener);

    let edge = Edge::start(&format!("http://{refused}")).await;
    let client = TestClient::new();
    let result = timeout(
        Duration::from_secs(10),
        client.send(edge.addr, "GET", "/health", &[], body_empty()),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(result.status, StatusCode::BAD_GATEWAY);

    edge.stop().await;
}

#[tokio::test]
async fn mid_body_upstream_drop_truncates_the_client_response() {
    let upstream = support::RawUpstream::start(|mut stream: TcpStream, records| async move {
        let (head, _rest) = support::read_request_head(&mut stream).await.unwrap();
        records.lock().unwrap().push(head);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n12345")
            .await
            .unwrap();
        let _ = stream.shutdown().await;
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut stream = TcpStream::connect(edge.addr).await.unwrap();
    stream
        .write_all(
            format!(
                "GET /truncated HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut response = Vec::new();
    timeout(Duration::from_secs(10), stream.read_to_end(&mut response))
        .await
        .expect("edge should close a truncated response instead of hanging")
        .unwrap();

    let text = String::from_utf8_lossy(&response);
    assert!(text.starts_with("HTTP/1.1 200 OK"), "{text}");
    assert!(text.ends_with("12345"), "{text}");

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn expect_100_continue_is_answered_and_the_body_is_forwarded() {
    let upstream = Upstream::start(|request: Request<Incoming>, _peer| async move {
        let body = request.into_body().collect().await.unwrap().to_bytes();
        response(StatusCode::OK, body_full(body))
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;

    let mut session = RawSession::connect(edge.addr).await.unwrap();
    session
        .write_all(
            format!(
                "POST /expect HTTP/1.1\r\nHost: {}\r\nContent-Length: 7\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
                edge.addr
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let provisional = timeout(Duration::from_secs(5), session.read_head())
        .await
        .expect("edge should send 100 Continue")
        .unwrap();
    assert_eq!(provisional.status, 100);

    session.write_all(b"payload").await.unwrap();
    let response = timeout(Duration::from_secs(5), session.read_response(false))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"payload");

    edge.stop().await;
    upstream.stop().await;
}

#[tokio::test]
async fn preserves_content_length_and_strips_transfer_encoding() {
    let upstream = Upstream::start(|request: Request<Incoming>, _peer| async move {
        let body = request.into_body().collect().await.unwrap().to_bytes();
        let mut response = response(StatusCode::OK, body_full(body));
        response.headers_mut().insert(
            CONTENT_LENGTH,
            HeaderValue::from_str(&format!("{}", 6)).unwrap(),
        );
        response
    })
    .await;
    let edge = Edge::start(&upstream.url()).await;
    let client = TestClient::new();

    let result = client
        .send(
            edge.addr,
            "POST",
            "/length",
            &[],
            body_full(Bytes::from_static(b"abcdef")),
        )
        .await
        .unwrap();

    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.header("content-length"), Some("6"));
    assert_eq!(result.body, Bytes::from_static(b"abcdef"));
    assert_eq!(result.header("transfer-encoding"), None);

    let record = upstream.last().unwrap();
    assert_eq!(record.header("content-length"), Some("6"));
    assert_eq!(record.header("transfer-encoding"), None);

    edge.stop().await;
    upstream.stop().await;
}
