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

fn parse_arguments<I>(arguments: I) -> Result<bool, std::io::Error>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    let arguments = arguments
        .into_iter()
        .map(|argument| {
            argument.into_string().map_err(|_| {
                std::io::Error::new(ErrorKind::InvalidInput, "arguments must be valid Unicode")
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    match arguments.as_slice() {
        [] => Ok(false),
        [argument] if argument == "--check" => Ok(true),
        _ => Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "usage: rakazo-edge [--check]",
        )),
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let check = parse_arguments(std::env::args_os().skip(1))?;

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

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::parse_arguments;

    #[test]
    fn parses_the_supported_argument_set() {
        assert!(!parse_arguments(Vec::<OsString>::new()).unwrap());
        assert!(parse_arguments(vec![OsString::from("--check")]).unwrap());
    }

    #[test]
    fn rejects_unknown_arguments() {
        let error = parse_arguments(vec![OsString::from("--other")]).unwrap_err();
        assert!(error.to_string().contains("usage"));
    }

    #[test]
    fn rejects_non_unicode_arguments_without_panicking() {
        let error = parse_arguments(vec![non_unicode_os()]).unwrap_err();
        assert!(error.to_string().contains("valid Unicode"));
    }

    fn non_unicode_os() -> OsString {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![0xff])
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0xd800])
        }
    }
}
