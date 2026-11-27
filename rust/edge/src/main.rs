//! `rakazo-edge` process entry point.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

use std::io::ErrorKind;
use std::process::ExitCode;

use rakazo_edge::config::EdgeConfig;
use rakazo_edge::log::Logger;
use rakazo_edge::shutdown::{self, ServeOptions};
use tokio::net::TcpListener;
use tokio::runtime::Builder;
use tokio_util::sync::CancellationToken;

fn main() -> ExitCode {
    let runtime = match Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: cannot start async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let check = match arguments.as_slice() {
        [] => false,
        [argument] if argument == "--check" => true,
        _ => {
            return Err(Box::new(std::io::Error::new(
                ErrorKind::InvalidInput,
                "usage: rakazo-edge [--check]",
            )));
        }
    };

    let logger = Logger::stdout();
    let config = match EdgeConfig::from_env() {
        Ok(config) => config,
        Err(error) => {
            logger.error(&error.to_string());
            return Err(Box::new(error));
        }
    };

    if check {
        logger.check_ok();
        return Ok(());
    }

    let listener = TcpListener::bind(config.listen).await?;
    let address = listener.local_addr()?;

    let shutdown = CancellationToken::new();
    let termination = match shutdown::termination_requested() {
        Ok(termination) => termination,
        Err(error) => {
            logger.error(&format!("signal handling failed: {error}"));
            return Err(Box::new(error));
        }
    };
    let signal_token = shutdown.clone();
    tokio::spawn(async move {
        termination.await;
        signal_token.cancel();
    });

    logger.listening(address);
    shutdown::serve(listener, config, logger, shutdown, ServeOptions::default()).await?;
    Ok(())
}
