//! `rakazo-api-health` process entry point.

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

use std::ffi::OsString;
use std::io::{self, ErrorKind, Write as _};
use std::process::ExitCode;
use std::sync::Arc;

use rakazo_api_health::approval_rules::{
    ApprovalRuleStore, ApprovalRulesState, routes_configured as approval_rules_configured,
};
use rakazo_api_health::auth::AuthClient;
use rakazo_api_health::availability::{AvailabilityState, OwnedItems};
use rakazo_api_health::availability_choose::{AvailabilityChooseState, ChoicePlacement};
use rakazo_api_health::availability_set::{AvailabilitySetState, ItemPlacement};
use rakazo_api_health::bot_sections::{BotSectionsState, SectionStore, routes_configured};
use rakazo_api_health::claims::ClaimsState;
use rakazo_api_health::config::Config;
use rakazo_api_health::db::Database;
use rakazo_api_health::degraded::Degraded;
use rakazo_api_health::health::HealthState;
use rakazo_api_health::presets::PresetsState;
use rakazo_api_health::rls::rls_bypass_key;
use rakazo_api_health::roster::RosterSignal;
use rakazo_api_health::security_events::SecurityEventLog;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::runtime::Builder;

fn main() -> ExitCode {
    let runtime = match Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            emit_error(&format!("cannot start async runtime: {error}"));
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(std::env::args_os().skip(1).collect())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            emit_error(&error.to_string());
            ExitCode::FAILURE
        }
    }
}

fn parse_arguments<I>(arguments: I) -> Result<bool, std::io::Error>
where
    I: IntoIterator<Item = OsString>,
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
            "usage: rakazo-api-health [--check]",
        )),
    }
}

async fn run(arguments: Vec<OsString>) -> Result<(), Box<dyn std::error::Error>> {
    let check = parse_arguments(arguments)?;
    let config = Config::from_env()?;
    let database = Database::new(&config)?;
    let presets = presets_state(&config)?;
    let availability = availability_state(&config, &database)?;
    let availability_set = availability_set_state(&config, &database)?;
    let availability_choose = availability_choose_state(&config, &database)?;
    let bot_sections = bot_sections_state(&config, &database)?;
    let approval_rules = approval_rules_state(&config, &database)?;
    if check {
        emit_line(&json!({ "event": "check", "ok": true }).to_string());
        return Ok(());
    }

    let degraded = Degraded::new(&config.internal_health_url())?;
    // Registered before listening, so a supervisor that sends SIGTERM on the listening line
    // cannot hit the default disposition.
    let termination = termination_requested()?;
    let state = HealthState::new(Some(database.probe()), Arc::new(degraded));
    let claims = ClaimsState::new(database.claims());

    let listener = TcpListener::bind(config.listen).await?;
    let address = listener.local_addr()?;
    emit_line(&json!({ "event": "listening", "address": address.to_string() }).to_string());
    axum::serve(
        listener,
        rakazo_api_health::router_with_routes(
            state,
            claims,
            rakazo_api_health::AuthenticatedRoutes {
                presets,
                availability,
                availability_set,
                availability_choose,
                bot_sections,
                approval_rules,
            },
        ),
    )
    .with_graceful_shutdown(termination)
    .await?;
    Ok(())
}

/// Builds the authenticated route only when its dedicated token is configured.
fn presets_state(config: &Config) -> Result<Option<PresetsState>, Box<dyn std::error::Error>> {
    let Some(token) = config.auth_sidecar_token.clone() else {
        return Ok(None);
    };
    let auth = AuthClient::new(config.internal_session_url(), token)?;
    Ok(Some(PresetsState::new(auth, config)?))
}

/// The availability-items route mounts with the same token and reuses the shared pool. The bypass
/// key is derived here and lives only in the route's loader.
fn availability_state(
    config: &Config,
    database: &Database,
) -> Result<Option<AvailabilityState>, Box<dyn std::error::Error>> {
    let Some(token) = config.auth_sidecar_token.clone() else {
        return Ok(None);
    };
    let auth = AuthClient::new(config.internal_session_url(), token)?;
    let items = OwnedItems::from_pool(database.pool(), rls_bypass_key(&config.database_url));
    Ok(Some(AvailabilityState::new(auth, config, items)?))
}

/// The availability write route mounts with the same token and shares the pool and bypass key.
fn availability_set_state(
    config: &Config,
    database: &Database,
) -> Result<Option<AvailabilitySetState>, Box<dyn std::error::Error>> {
    let Some(token) = config.auth_sidecar_token.clone() else {
        return Ok(None);
    };
    let auth = AuthClient::new(config.internal_session_url(), token)?;
    let placement = ItemPlacement::from_pool(database.pool(), rls_bypass_key(&config.database_url));
    Ok(Some(AvailabilitySetState::new(auth, config, placement)?))
}

/// The batch write route mounts with the same token and shares the pool and bypass key.
fn availability_choose_state(
    config: &Config,
    database: &Database,
) -> Result<Option<AvailabilityChooseState>, Box<dyn std::error::Error>> {
    let Some(token) = config.auth_sidecar_token.clone() else {
        return Ok(None);
    };
    let auth = AuthClient::new(config.internal_session_url(), token)?;
    let choice = ChoicePlacement::from_pool(database.pool(), rls_bypass_key(&config.database_url));
    Ok(Some(AvailabilityChooseState::new(auth, config, choice)?))
}

/// The bot-section routes mount with the same token and share the pool. Every operation is
/// tenant-scoped, so they need no bypass key.
fn bot_sections_state(
    config: &Config,
    database: &Database,
) -> Result<Option<BotSectionsState>, Box<dyn std::error::Error>> {
    if !routes_configured(config) {
        return Ok(None);
    }
    let Some(token) = config.auth_sidecar_token.clone() else {
        return Ok(None);
    };
    let Some(roster) = RosterSignal::from_config(config)? else {
        return Ok(None);
    };
    let auth = AuthClient::new(config.internal_session_url(), token)?;
    let sections = SectionStore::from_pool(database.pool());
    Ok(Some(BotSectionsState::new(
        auth,
        config,
        sections,
        Some(roster),
    )?))
}

/// The approval-rule routes mount with both the auth token and Node's audit sink, and share the
/// pool. Every operation is tenant-scoped, so they need no bypass key.
fn approval_rules_state(
    config: &Config,
    database: &Database,
) -> Result<Option<ApprovalRulesState>, Box<dyn std::error::Error>> {
    if !approval_rules_configured(config) {
        return Ok(None);
    }
    let Some(token) = config.auth_sidecar_token.clone() else {
        return Ok(None);
    };
    let Some(security_events) = SecurityEventLog::from_config(config)? else {
        return Ok(None);
    };
    let auth = AuthClient::new(config.internal_session_url(), token)?;
    let rules = ApprovalRuleStore::from_pool(database.pool());
    Ok(Some(ApprovalRulesState::new(
        auth,
        config,
        rules,
        Some(security_events),
    )?))
}

fn emit_line(line: &str) {
    let mut stdout = io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

fn emit_error(message: &str) {
    let line = json!({ "event": "error", "message": message }).to_string();
    let mut stderr = io::stderr().lock();
    let _ = writeln!(stderr, "{line}");
    let _ = stderr.flush();
}

#[cfg(unix)]
fn termination_requested() -> io::Result<impl std::future::Future<Output = ()>> {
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
fn termination_requested() -> io::Result<impl std::future::Future<Output = ()>> {
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
    })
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
