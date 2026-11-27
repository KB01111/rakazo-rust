//! One proxy handler with raw URI passthrough.
//!
//! Nothing in this module parses, buffers or reserializes a body. The incoming `Incoming` body is
//! handed to the upstream client, and the upstream `Incoming` body is returned to the client.

use std::error::Error;
use std::net::SocketAddr;
use std::time::Instant;

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode, Version};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::headers;
use crate::log::Logger;
use crate::upgrade;
use crate::upstream::Upstream;

pub type BoxError = Box<dyn Error + Send + Sync>;
pub type ProxyBody = UnsyncBoxBody<Bytes, BoxError>;

#[derive(Clone)]
pub struct AppState {
    pub(crate) client: Client<HttpConnector, Incoming>,
    pub(crate) upstream: Upstream,
    pub(crate) logger: Logger,
    pub(crate) force: CancellationToken,
    pub(crate) upgrades: TaskTracker,
    pub(crate) connect_timeout: std::time::Duration,
}

pub fn is_internal(path: &str) -> bool {
    path == "/internal" || path.starts_with("/internal/")
}

pub(crate) fn empty_body() -> ProxyBody {
    Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed_unsync()
}

pub(crate) fn incoming_body(body: Incoming) -> ProxyBody {
    body.map_err(|error| -> BoxError { Box::new(error) })
        .boxed_unsync()
}

pub(crate) fn status_response(status: StatusCode) -> Response<ProxyBody> {
    let mut response = Response::new(empty_body());
    *response.status_mut() = status;
    *response.version_mut() = Version::HTTP_11;
    response
}

pub async fn handle(
    mut request: Request<Incoming>,
    state: AppState,
    peer: SocketAddr,
) -> Response<ProxyBody> {
    let started = Instant::now();
    let method = request.method().clone();
    let path = request.uri().path().to_string();

    if is_internal(&path) {
        state.logger.request(
            method.as_str(),
            &path,
            StatusCode::NOT_FOUND,
            started.elapsed(),
            peer,
        );
        return status_response(StatusCode::NOT_FOUND);
    }

    if headers::is_upgrade_attempt(request.headers()) {
        if method == Method::GET
            && path == "/api/devices/connect"
            && headers::is_websocket_upgrade(request.headers())
        {
            return upgrade::handle(request, state, peer, started).await;
        }
        state.logger.request(
            method.as_str(),
            &path,
            StatusCode::NOT_FOUND,
            started.elapsed(),
            peer,
        );
        return status_response(StatusCode::NOT_FOUND);
    }

    if method == Method::CONNECT {
        state.logger.request(
            method.as_str(),
            &path,
            StatusCode::NOT_FOUND,
            started.elapsed(),
            peer,
        );
        return status_response(StatusCode::NOT_FOUND);
    }

    let Some(path_and_query) = request.uri().path_and_query().cloned() else {
        state.logger.request(
            method.as_str(),
            &path,
            StatusCode::BAD_REQUEST,
            started.elapsed(),
            peer,
        );
        return status_response(StatusCode::BAD_REQUEST);
    };
    let upstream_uri = match state.upstream.absolute_uri(&path_and_query) {
        Ok(uri) => uri,
        Err(_) => {
            state.logger.request(
                method.as_str(),
                &path,
                StatusCode::BAD_REQUEST,
                started.elapsed(),
                peer,
            );
            return status_response(StatusCode::BAD_REQUEST);
        }
    };

    headers::filter_request_headers(request.headers_mut(), peer.ip(), state.upstream.authority());
    *request.uri_mut() = upstream_uri;
    *request.version_mut() = Version::HTTP_11;

    let head_request = method == Method::HEAD;
    match state.client.request(request).await {
        Ok(response) => {
            state.logger.request(
                method.as_str(),
                &path,
                response.status(),
                started.elapsed(),
                peer,
            );
            copy_response(response, head_request)
        }
        Err(_) => {
            state.logger.request(
                method.as_str(),
                &path,
                StatusCode::BAD_GATEWAY,
                started.elapsed(),
                peer,
            );
            status_response(StatusCode::BAD_GATEWAY)
        }
    }
}

fn copy_response(mut response: Response<Incoming>, head_request: bool) -> Response<ProxyBody> {
    let status = response.status();
    let no_body =
        head_request || status == StatusCode::NO_CONTENT || status == StatusCode::NOT_MODIFIED;
    headers::filter_response_headers(response.headers_mut());
    response.map(|body| {
        if no_body {
            empty_body()
        } else {
            incoming_body(body)
        }
    })
}
