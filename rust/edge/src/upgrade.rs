//! Dedicated tunnel for the device WebSocket handshake.
//!
//! Only `GET /api/devices/connect` with a WebSocket upgrade reaches this module; the caller answers
//! every other upgrade with 404. The tunnel forwards the handshake, then copies bytes in both
//! directions without interpreting frames.

use std::net::SocketAddr;
use std::time::Instant;

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode, Version};
use http_body_util::Empty;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::headers;
use crate::proxy::{AppState, ProxyBody, empty_body, incoming_body, status_response};

pub async fn handle(
    mut request: Request<Incoming>,
    state: AppState,
    peer: SocketAddr,
    started: Instant,
) -> Response<ProxyBody> {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let server_upgrade = hyper::upgrade::on(&mut request);

    let Some(path_and_query) = request.uri().path_and_query().cloned() else {
        return fail(
            &state,
            &method,
            &path,
            peer,
            started,
            StatusCode::BAD_REQUEST,
        );
    };
    let origin_uri = match state.upstream.origin_uri(&path_and_query) {
        Ok(uri) => uri,
        Err(_) => {
            return fail(
                &state,
                &method,
                &path,
                peer,
                started,
                StatusCode::BAD_REQUEST,
            );
        }
    };

    let mut upstream_request = Request::new(Empty::<Bytes>::new());
    *upstream_request.method_mut() = method.clone();
    *upstream_request.uri_mut() = origin_uri;
    *upstream_request.version_mut() = Version::HTTP_11;
    *upstream_request.headers_mut() = request.headers().clone();
    headers::filter_upgrade_request_headers(
        upstream_request.headers_mut(),
        peer.ip(),
        state.upstream.authority(),
    );

    let stream = match connect(&state).await {
        Ok(stream) => stream,
        Err(()) => {
            return fail(
                &state,
                &method,
                &path,
                peer,
                started,
                StatusCode::BAD_GATEWAY,
            );
        }
    };
    let io = TokioIo::new(stream);
    let handshake = timeout(
        state.connect_timeout,
        hyper::client::conn::http1::handshake::<_, Empty<Bytes>>(io),
    )
    .await;
    let (mut sender, connection) = match handshake {
        Ok(Ok(pair)) => pair,
        _ => {
            return fail(
                &state,
                &method,
                &path,
                peer,
                started,
                StatusCode::BAD_GATEWAY,
            );
        }
    };

    let force = state.force.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = force.cancelled() => {}
            _ = connection.with_upgrades() => {}
        }
    });

    let sent = tokio::select! {
        _ = state.force.cancelled() => {
            return fail(&state, &method, &path, peer, started, StatusCode::BAD_GATEWAY);
        }
        result = sender.send_request(upstream_request) => result,
    };
    let mut upstream_response = match sent {
        Ok(response) => response,
        Err(_) => {
            return fail(
                &state,
                &method,
                &path,
                peer,
                started,
                StatusCode::BAD_GATEWAY,
            );
        }
    };
    drop(sender);

    let status = upstream_response.status();
    state
        .logger
        .request(method.as_str(), &path, status, started.elapsed(), peer);

    if status == StatusCode::SWITCHING_PROTOCOLS {
        let upstream_upgrade = hyper::upgrade::on(&mut upstream_response);
        headers::filter_handshake_response_headers(upstream_response.headers_mut());
        let response = upstream_response.map(|_| empty_body());
        let upgrades = state.upgrades.clone();
        let force = state.force.clone();
        upgrades.spawn(async move {
            let joined = tokio::select! {
                _ = force.cancelled() => None,
                result = async { tokio::try_join!(server_upgrade, upstream_upgrade) } => Some(result),
            };
            if let Some(Ok((client_io, upstream_io))) = joined {
                let mut client_io = TokioIo::new(client_io);
                let mut upstream_io = TokioIo::new(upstream_io);
                tokio::select! {
                    _ = force.cancelled() => {}
                    _ = tokio::io::copy_bidirectional(&mut client_io, &mut upstream_io) => {}
                }
            }
        });
        return response;
    }

    headers::filter_response_headers(upstream_response.headers_mut());
    upstream_response.map(incoming_body)
}

fn fail(
    state: &AppState,
    method: &Method,
    path: &str,
    peer: SocketAddr,
    started: Instant,
    status: StatusCode,
) -> Response<ProxyBody> {
    state
        .logger
        .request(method.as_str(), path, status, started.elapsed(), peer);
    status_response(status)
}

async fn connect(state: &AppState) -> Result<TcpStream, ()> {
    let resolved = timeout(
        state.connect_timeout,
        tokio::net::lookup_host((state.upstream.host(), state.upstream.port())),
    )
    .await;
    let Ok(Ok(addresses)) = resolved else {
        return Err(());
    };
    let attempt = timeout(state.connect_timeout, async {
        for address in addresses {
            if let Ok(stream) = TcpStream::connect(address).await {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
        }
        Err(())
    })
    .await;
    match attempt {
        Ok(result) => result,
        Err(_) => Err(()),
    }
}
