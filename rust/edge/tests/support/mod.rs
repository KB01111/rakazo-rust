#![allow(dead_code)]

use std::convert::Infallible;
use std::error::Error;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::header::{HOST, HeaderName, HeaderValue};
use http::{HeaderMap, Method, Request, Response, StatusCode, Uri, Version};
use http_body::Frame;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty, Full, StreamBody};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

use rakazo_edge::config::{EdgeConfig, Routes};
use rakazo_edge::log::Logger;
use rakazo_edge::shutdown::{ServeOptions, serve};
use rakazo_edge::upstream::Upstream as UpstreamConfig;

pub type BoxError = Box<dyn Error + Send + Sync>;
pub type TestBody = UnsyncBoxBody<Bytes, BoxError>;

pub fn body_empty() -> TestBody {
    Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed_unsync()
}

pub fn body_full(bytes: impl Into<Bytes>) -> TestBody {
    Full::new(bytes.into())
        .map_err(|never| match never {})
        .boxed_unsync()
}

pub fn body_from_incoming(body: Incoming) -> TestBody {
    body.map_err(|error| -> BoxError { Box::new(error) })
        .boxed_unsync()
}

pub fn body_stream(
    receiver: tokio::sync::mpsc::Receiver<Result<Frame<Bytes>, Infallible>>,
) -> TestBody {
    StreamBody::new(ReceiverStream::new(receiver))
        .map_err(|never| match never {})
        .boxed_unsync()
}

pub fn response(status: StatusCode, body: TestBody) -> Response<TestBody> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response
}

pub fn text_response(status: StatusCode, text: &'static str) -> Response<TestBody> {
    response(status, body_full(Bytes::from_static(text.as_bytes())))
}

pub struct Edge {
    pub addr: SocketAddr,
    pub logs: Arc<Mutex<Vec<String>>>,
    shutdown: CancellationToken,
    join: Option<JoinHandle<std::io::Result<()>>>,
}

impl Edge {
    pub async fn start(upstream: &str) -> Self {
        Self::start_routed(upstream, "").await
    }

    pub async fn start_routed(upstream: &str, routes: &str) -> Self {
        Self::start_with_routes(upstream, routes, ServeOptions::default()).await
    }

    pub async fn start_with(upstream: &str, options: ServeOptions) -> Self {
        Self::start_with_routes(upstream, "", options).await
    }

    pub async fn start_with_routes(upstream: &str, routes: &str, options: ServeOptions) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let upstream = UpstreamConfig::parse(upstream).unwrap();
        let routes = Routes::parse(routes, None, &upstream).unwrap();
        let config = EdgeConfig {
            listen: addr,
            upstream,
            routes,
            client_ip_header: HeaderName::from_static("x-forwarded-for"),
        };
        let logs = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&logs);
        let logger = Logger::new(move |line| sink.lock().unwrap().push(line.to_string()));
        let shutdown = CancellationToken::new();
        let token = shutdown.clone();
        let join =
            tokio::spawn(async move { serve(listener, config, logger, token, options).await });
        Self {
            addr,
            logs,
            shutdown,
            join: Some(join),
        }
    }

    pub fn log_lines(&self) -> Vec<String> {
        self.logs.lock().unwrap().clone()
    }

    pub fn trigger_shutdown(&self) {
        self.shutdown.cancel();
    }

    pub async fn stop(mut self) {
        self.shutdown.cancel();
        if let Some(join) = self.join.take() {
            let _ = tokio::time::timeout(Duration::from_secs(10), join).await;
        }
    }

    pub async fn wait_for_stop(mut self) -> std::io::Result<()> {
        self.shutdown.cancel();
        match self.join.take() {
            Some(join) => join.await.unwrap(),
            None => Ok(()),
        }
    }
}

impl Drop for Edge {
    fn drop(&mut self) {
        self.shutdown.cancel();
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

#[derive(Clone, Debug)]
pub struct Record {
    pub method: Method,
    pub uri: Uri,
    pub version: Version,
    pub headers: HeaderMap,
    pub peer: SocketAddr,
}

impl Record {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn header_values(&self, name: &str) -> Vec<String> {
        self.headers
            .get_all(name)
            .iter()
            .filter_map(|value| value.to_str().ok().map(str::to_string))
            .collect()
    }
}

pub struct Upstream {
    pub addr: SocketAddr,
    records: Arc<Mutex<Vec<Record>>>,
    shutdown: CancellationToken,
    join: Option<JoinHandle<()>>,
}

impl Upstream {
    pub async fn start<F, Fut>(handler: F) -> Self
    where
        F: Fn(Request<Incoming>, SocketAddr) -> Fut + Send + Sync + Clone + 'static,
        Fut: Future<Output = Response<TestBody>> + Send + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let records = Arc::new(Mutex::new(Vec::new()));
        let shutdown = CancellationToken::new();
        let token = shutdown.clone();
        let records_for_loop = Arc::clone(&records);
        let join = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    biased;
                    _ = token.cancelled() => break,
                    accepted = listener.accept() => accepted,
                };
                let Ok((stream, peer)) = accepted else {
                    break;
                };
                let handler = handler.clone();
                let records = Arc::clone(&records_for_loop);
                tokio::spawn(async move {
                    let service = service_fn(move |request: Request<Incoming>| {
                        let handler = handler.clone();
                        let records = Arc::clone(&records);
                        async move {
                            let record = Record {
                                method: request.method().clone(),
                                uri: request.uri().clone(),
                                version: request.version(),
                                headers: request.headers().clone(),
                                peer,
                            };
                            records.lock().unwrap().push(record);
                            let response = handler(request, peer).await;
                            Ok::<_, Infallible>(response)
                        }
                    });
                    let _ = http1::Builder::new()
                        .keep_alive(true)
                        .max_headers(512)
                        .preserve_header_case(true)
                        .auto_date_header(false)
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades()
                        .await;
                });
            }
        });
        Self {
            addr,
            records,
            shutdown,
            join: Some(join),
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn records(&self) -> Vec<Record> {
        self.records.lock().unwrap().clone()
    }

    pub fn last(&self) -> Option<Record> {
        self.records.lock().unwrap().last().cloned()
    }

    pub async fn stop(mut self) {
        self.shutdown.cancel();
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

impl Drop for Upstream {
    fn drop(&mut self) {
        self.shutdown.cancel();
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

pub struct RawUpstream {
    pub addr: SocketAddr,
    records: Arc<Mutex<Vec<String>>>,
    shutdown: CancellationToken,
    join: Option<JoinHandle<()>>,
}

impl RawUpstream {
    pub async fn start<F, Fut>(handler: F) -> Self
    where
        F: Fn(TcpStream, Arc<Mutex<Vec<String>>>) -> Fut + Send + Sync + Clone + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let records = Arc::new(Mutex::new(Vec::new()));
        let shutdown = CancellationToken::new();
        let token = shutdown.clone();
        let records_for_loop = Arc::clone(&records);
        let join = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    biased;
                    _ = token.cancelled() => break,
                    accepted = listener.accept() => accepted,
                };
                let Ok((stream, _peer)) = accepted else {
                    break;
                };
                let handler = handler.clone();
                let records = Arc::clone(&records_for_loop);
                tokio::spawn(async move {
                    handler(stream, records).await;
                });
            }
        });
        Self {
            addr,
            records,
            shutdown,
            join: Some(join),
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn records(&self) -> Vec<String> {
        self.records.lock().unwrap().clone()
    }

    pub async fn stop(mut self) {
        self.shutdown.cancel();
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

impl Drop for RawUpstream {
    fn drop(&mut self) {
        self.shutdown.cancel();
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

pub async fn read_request_head(stream: &mut TcpStream) -> std::io::Result<(String, Vec<u8>)> {
    let mut buffer = Vec::new();
    loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let end = position + 4;
            let rest = buffer.split_off(end);
            let head = String::from_utf8_lossy(&buffer).to_string();
            return Ok((head, rest));
        }
        let mut chunk = [0_u8; 8192];
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "connection closed before request headers",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

#[derive(Clone, Debug)]
pub struct RawHead {
    pub status: u16,
    pub headers: Vec<(String, String)>,
}

impl RawHead {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Clone, Debug)]
pub struct RawResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RawResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect()
    }
}

pub struct RawSession {
    stream: TcpStream,
    buffer: Vec<u8>,
}

impl RawSession {
    pub async fn connect(addr: SocketAddr) -> std::io::Result<Self> {
        let stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;
        Ok(Self {
            stream,
            buffer: Vec::new(),
        })
    }

    pub async fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.stream.write_all(bytes).await?;
        self.stream.flush().await
    }

    /// Reads until the peer closes, discarding any bytes still buffered.
    pub async fn read_eof(&mut self) -> std::io::Result<()> {
        self.buffer.clear();
        loop {
            let mut chunk = [0_u8; 1024];
            let read = self.stream.read(&mut chunk).await?;
            if read == 0 {
                return Ok(());
            }
        }
    }

    pub fn take_buffer(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buffer)
    }

    async fn fill_headers(&mut self) -> std::io::Result<usize> {
        loop {
            if let Some(position) = self
                .buffer
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
            {
                return Ok(position + 4);
            }
            let mut chunk = [0_u8; 8192];
            let read = self.stream.read(&mut chunk).await?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed before response headers",
                ));
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    pub async fn read_head(&mut self) -> std::io::Result<RawHead> {
        let end = self.fill_headers().await?;
        let head_bytes = self.buffer.drain(..end).collect::<Vec<_>>();
        let head = String::from_utf8_lossy(&head_bytes).to_string();
        let mut lines = head.split("\r\n");
        let status_line = lines.next().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "no status line")
        })?;
        let mut status_parts = status_line.split_whitespace();
        let _version = status_parts.next();
        let status = status_parts
            .next()
            .and_then(|value| value.parse::<u16>().ok())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad status"))?;
        let mut headers = Vec::new();
        for line in lines {
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.push((name.to_string(), value.trim().to_string()));
            }
        }
        Ok(RawHead { status, headers })
    }

    async fn fill_to(&mut self, length: usize) -> std::io::Result<()> {
        while self.buffer.len() < length {
            let mut chunk = [0_u8; 8192];
            let read = self.stream.read(&mut chunk).await?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed mid-body",
                ));
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
        Ok(())
    }

    async fn read_line(&mut self) -> std::io::Result<String> {
        loop {
            if let Some(position) = self.buffer.windows(2).position(|window| window == b"\r\n") {
                let line = self.buffer.drain(..position).collect::<Vec<_>>();
                self.buffer.drain(..2);
                return Ok(String::from_utf8_lossy(&line).to_string());
            }
            let mut chunk = [0_u8; 1024];
            let read = self.stream.read(&mut chunk).await?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed in chunk framing",
                ));
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    async fn read_chunked_body(&mut self) -> std::io::Result<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            let line = self.read_line().await?;
            let size_text = line.split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(size_text, 16).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid chunk size")
            })?;
            if size == 0 {
                loop {
                    let trailer = self.read_line().await?;
                    if trailer.is_empty() {
                        return Ok(body);
                    }
                }
            }
            self.fill_to(size + 2).await?;
            body.extend(self.buffer.drain(..size));
            self.buffer.drain(..2);
        }
    }

    async fn read_to_eof(&mut self) -> std::io::Result<Vec<u8>> {
        loop {
            let mut chunk = [0_u8; 8192];
            let read = self.stream.read(&mut chunk).await?;
            if read == 0 {
                return Ok(std::mem::take(&mut self.buffer));
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    pub async fn read_response(&mut self, head_request: bool) -> std::io::Result<RawResponse> {
        let head = loop {
            let head = self.read_head().await?;
            if head.status == 100 {
                continue;
            }
            break head;
        };
        let no_body = head_request
            || (100..200).contains(&head.status)
            || head.status == 204
            || head.status == 304;
        let chunked = head
            .header("transfer-encoding")
            .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
        let content_length = head
            .header("content-length")
            .and_then(|value| value.parse::<usize>().ok());
        let body = if no_body {
            Vec::new()
        } else if chunked {
            self.read_chunked_body().await?
        } else if let Some(length) = content_length {
            self.fill_to(length).await?;
            self.buffer.drain(..length).collect()
        } else {
            self.read_to_eof().await?
        };
        Ok(RawResponse {
            status: head.status,
            headers: head.headers,
            body,
        })
    }
}

pub async fn raw_exchange(addr: SocketAddr, request: &str) -> std::io::Result<RawResponse> {
    let mut session = RawSession::connect(addr).await?;
    session.write_all(request.as_bytes()).await?;
    session.read_response(false).await
}

pub struct TestClient {
    client: Client<HttpConnector, TestBody>,
}

impl TestClient {
    pub fn new() -> Self {
        Self {
            client: Client::builder(TokioExecutor::new()).build_http::<TestBody>(),
        }
    }

    pub async fn send(
        &self,
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: TestBody,
    ) -> Result<SimpleResponse, BoxError> {
        let mut request = Request::new(body);
        *request.method_mut() = Method::from_bytes(method.as_bytes())?;
        *request.uri_mut() = format!("http://{addr}{path}").parse::<Uri>()?;
        *request.version_mut() = Version::HTTP_11;
        request
            .headers_mut()
            .insert(HOST, HeaderValue::from_str(&addr.to_string())?);
        for (name, value) in headers {
            request.headers_mut().append(
                HeaderName::from_bytes(name.as_bytes())?,
                HeaderValue::from_str(value)?,
            );
        }
        let response = self.client.request(request).await?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body().collect().await?.to_bytes();
        Ok(SimpleResponse {
            status,
            headers,
            body,
        })
    }
}

#[derive(Clone, Debug)]
pub struct SimpleResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl SimpleResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn header_values(&self, name: &str) -> Vec<String> {
        self.headers
            .get_all(name)
            .iter()
            .filter_map(|value| value.to_str().ok().map(str::to_string))
            .collect()
    }
}

pub async fn wait_until<F>(mut predicate: F, timeout: Duration) -> bool
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if predicate() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub struct DropNotify(pub Arc<Notify>);

impl Drop for DropNotify {
    fn drop(&mut self) {
        self.0.notify_waiters();
    }
}
