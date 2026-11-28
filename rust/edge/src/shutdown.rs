//! Listener lifecycle, connection tracking and graceful shutdown.

use std::convert::Infallible;
use std::io;
use std::time::Duration;

use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::config::EdgeConfig;
use crate::log::Logger;
use crate::proxy;

pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(60);
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(30);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const UPSTREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
pub const MAX_HEADERS: usize = 256;

const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
#[cfg(unix)]
const EMFILE_RAW: i32 = 24;
#[cfg(windows)]
const EMFILE_RAW: i32 = 10024;
#[cfg(not(any(unix, windows)))]
const EMFILE_RAW: i32 = 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AcceptAction {
    Continue,
    Backoff,
    Fatal,
}

fn accept_action(error: &io::Error) -> AcceptAction {
    match error.kind() {
        io::ErrorKind::Interrupted
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::WouldBlock => AcceptAction::Continue,
        _ if error.raw_os_error() == Some(EMFILE_RAW) => AcceptAction::Backoff,
        _ => AcceptAction::Fatal,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ServeOptions {
    pub header_read_timeout: Duration,
    pub shutdown_grace: Duration,
    pub connect_timeout: Duration,
    pub upstream_idle_timeout: Duration,
}

impl Default for ServeOptions {
    fn default() -> Self {
        Self {
            header_read_timeout: HEADER_READ_TIMEOUT,
            shutdown_grace: SHUTDOWN_GRACE,
            connect_timeout: CONNECT_TIMEOUT,
            upstream_idle_timeout: UPSTREAM_IDLE_TIMEOUT,
        }
    }
}

/// Serves HTTP/1.1 until `shutdown` is cancelled.
///
/// On cancellation the listener is dropped first, so new connections are refused. Existing
/// connections stop keeping alive and finish their current request. At the grace deadline the
/// remaining connections are aborted, which also truncates response streams, and the upgrade
/// tunnels are cancelled.
pub async fn serve(
    listener: TcpListener,
    config: EdgeConfig,
    logger: Logger,
    shutdown: CancellationToken,
    options: ServeOptions,
) -> io::Result<()> {
    let mut connector = HttpConnector::new();
    connector.set_connect_timeout(Some(options.connect_timeout));
    connector.set_nodelay(true);
    connector.enforce_http(true);

    let client: Client<HttpConnector, Incoming> = Client::builder(TokioExecutor::new())
        .pool_idle_timeout(options.upstream_idle_timeout)
        .pool_timer(TokioTimer::new())
        .retry_canceled_requests(false)
        .set_host(false)
        .http1_preserve_header_case(true)
        .http1_max_headers(MAX_HEADERS)
        .build(connector);

    let state = proxy::AppState {
        client,
        upstream: config.upstream.clone(),
        routes: config.routes.clone(),
        logger: logger.clone(),
        force: CancellationToken::new(),
        upgrades: TaskTracker::new(),
        connect_timeout: options.connect_timeout,
    };

    let mut connections = JoinSet::new();
    loop {
        let accepted = tokio::select! {
            biased;
            _ = shutdown.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        match accepted {
            Ok((stream, peer)) => {
                let _ = stream.set_nodelay(true);
                let state = state.clone();
                let token = shutdown.clone();
                connections.spawn(async move {
                    serve_connection(stream, peer, state, token, options).await;
                });
            }
            Err(error) => match accept_action(&error) {
                AcceptAction::Continue => {
                    logger.error("accept interrupted");
                    tokio::task::yield_now().await;
                }
                AcceptAction::Backoff => {
                    logger.error("accept resource exhausted");
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        _ = tokio::time::sleep(ACCEPT_BACKOFF) => {}
                    }
                }
                AcceptAction::Fatal => {
                    logger.error("accept failed");
                    connections.abort_all();
                    state.force.cancel();
                    return Err(error);
                }
            },
        }
    }

    drop(listener);
    logger.shutdown();
    let shutdown_started = std::time::Instant::now();

    let drained = timeout(options.shutdown_grace, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        connections.abort_all();
        while connections.join_next().await.is_some() {}
    }

    // Upgrades get the remainder of the same grace window. Closing the tracker keeps new tunnels
    // out; existing ones may finish on their own until the deadline.
    state.upgrades.close();
    if !state.upgrades.is_empty() {
        let remaining = options
            .shutdown_grace
            .saturating_sub(shutdown_started.elapsed());
        let _ = timeout(remaining, state.upgrades.wait()).await;
    }
    state.force.cancel();
    let _ = timeout(options.connect_timeout, state.upgrades.wait()).await;
    Ok(())
}

async fn serve_connection(
    stream: TcpStream,
    peer: std::net::SocketAddr,
    state: proxy::AppState,
    shutdown: CancellationToken,
    options: ServeOptions,
) {
    let service = service_fn(move |request: hyper::Request<Incoming>| {
        let state = state.clone();
        async move { Ok::<_, Infallible>(proxy::handle(request, state, peer).await) }
    });

    let connection = http1::Builder::new()
        .keep_alive(true)
        .header_read_timeout(options.header_read_timeout)
        .timer(TokioTimer::new())
        .max_headers(MAX_HEADERS)
        .preserve_header_case(true)
        .auto_date_header(false)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    tokio::pin!(connection);

    let shutdown_wait = shutdown.cancelled();
    tokio::pin!(shutdown_wait);
    let mut graceful = false;
    loop {
        tokio::select! {
            _ = connection.as_mut() => break,
            _ = &mut shutdown_wait, if !graceful => {
                connection.as_mut().graceful_shutdown();
                graceful = true;
            }
        }
    }
}

/// Resolves on SIGTERM or SIGINT on Unix, and on Ctrl-C elsewhere.
///
/// Unix signal streams are registered before this returns, so a supervisor that sends SIGTERM as
/// soon as it sees the listening log cannot hit the default disposition.
#[cfg(unix)]
pub fn termination_requested() -> io::Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

#[cfg(not(unix))]
pub fn termination_requested() -> io::Result<impl std::future::Future<Output = ()>> {
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};

    use super::{AcceptAction, EMFILE_RAW, accept_action};

    #[test]
    fn treats_interrupted_and_aborted_accepts_as_transient() {
        for kind in [
            ErrorKind::Interrupted,
            ErrorKind::ConnectionAborted,
            ErrorKind::ConnectionReset,
            ErrorKind::WouldBlock,
        ] {
            assert_eq!(
                accept_action(&Error::from(kind)),
                AcceptAction::Continue,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn backs_off_when_descriptors_are_exhausted() {
        assert_eq!(
            accept_action(&Error::from_raw_os_error(EMFILE_RAW)),
            AcceptAction::Backoff
        );
    }

    #[test]
    fn exits_only_on_fatal_listener_errors() {
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::InvalidInput,
            ErrorKind::AddrInUse,
        ] {
            assert_eq!(
                accept_action(&Error::from(kind)),
                AcceptAction::Fatal,
                "{kind:?}"
            );
        }
    }
}
