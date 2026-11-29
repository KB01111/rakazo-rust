//! Environment and route-table configuration for the edge.
//!
//! The edge proxies to the Node API by default. The topology phase adds named upstreams and `on`
//! routes only for exact raw targets: `GET`/`HEAD` `/health`, `/ready`, and
//! `/api/v1/integration-claims`, plus the authenticated `POST /rpc/capabilities/sourcePresets`,
//! `POST /rpc/availability/items`, `POST /rpc/availability/set`,
//! `POST /rpc/availability/chooseForSpace`, the four `POST /rpc/botSections/*` routes, and the
//! three `POST /rpc/approvalRules/*` routes.
//! `shadow` and `canary` still parse but refuse to start, so a later switch remains a
//! configuration change.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;

use http::HeaderName;
use serde::Deserialize;

use crate::upstream::Upstream;

/// The public integration-claims route the Rust service owns exactly.
pub const INTEGRATION_CLAIMS_PATH: &str = "/api/v1/integration-claims";

/// The authenticated source-presets route the Rust service owns exactly.
pub const SOURCE_PRESETS_PATH: &str = "/rpc/capabilities/sourcePresets";

/// The authenticated availability-items route the Rust service owns exactly.
pub const AVAILABILITY_ITEMS_PATH: &str = "/rpc/availability/items";

/// The authenticated availability-set route the Rust service owns exactly.
pub const AVAILABILITY_SET_PATH: &str = "/rpc/availability/set";

/// The authenticated availability-choose route the Rust service owns exactly.
pub const AVAILABILITY_CHOOSE_PATH: &str = "/rpc/availability/chooseForSpace";

/// The authenticated bot-section routes the Rust service owns exactly.
pub const BOT_SECTIONS_LIST_PATH: &str = "/rpc/botSections/list";
pub const BOT_SECTIONS_CREATE_PATH: &str = "/rpc/botSections/create";
pub const BOT_SECTIONS_UPDATE_PATH: &str = "/rpc/botSections/update";
pub const BOT_SECTIONS_REMOVE_PATH: &str = "/rpc/botSections/remove";

/// The authenticated approval-rule routes the Rust service owns exactly.
pub const APPROVAL_RULES_LIST_PATH: &str = "/rpc/approvalRules/list";
pub const APPROVAL_RULES_SET_PATH: &str = "/rpc/approvalRules/set";
pub const APPROVAL_RULES_REMOVE_PATH: &str = "/rpc/approvalRules/remove";

/// The only paths an `on` route may select.
const ON_PATHS: [&str; 14] = [
    "/health",
    "/ready",
    INTEGRATION_CLAIMS_PATH,
    SOURCE_PRESETS_PATH,
    AVAILABILITY_ITEMS_PATH,
    AVAILABILITY_SET_PATH,
    AVAILABILITY_CHOOSE_PATH,
    BOT_SECTIONS_LIST_PATH,
    BOT_SECTIONS_CREATE_PATH,
    BOT_SECTIONS_UPDATE_PATH,
    BOT_SECTIONS_REMOVE_PATH,
    APPROVAL_RULES_LIST_PATH,
    APPROVAL_RULES_SET_PATH,
    APPROVAL_RULES_REMOVE_PATH,
];

pub const LISTEN_ENV: &str = "RAKAZO_EDGE_LISTEN";
pub const UPSTREAM_ENV: &str = "RAKAZO_EDGE_UPSTREAM";
pub const ROUTES_ENV: &str = "RAKAZO_EDGE_ROUTES";
pub const CLIENT_IP_HEADER_ENV: &str = "RAKAZO_EDGE_CLIENT_IP_HEADER";

pub const DEFAULT_LISTEN: &str = "0.0.0.0:3100";
pub const DEFAULT_CLIENT_IP_HEADER: &str = "x-forwarded-for";

/// The modes this phase understands. `off` keeps the request on the default Node upstream,
/// `on` selects a named upstream for an exact owned target, and `shadow`/`canary` fail startup
/// until their behavior exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteMode {
    Off,
    Shadow,
    Canary,
    On,
}

impl RouteMode {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "off" => Ok(Self::Off),
            "shadow" => Ok(Self::Shadow),
            "canary" => Ok(Self::Canary),
            "on" => Ok(Self::On),
            other => Err(format!("unknown route mode {other:?}")),
        }
    }
}

/// One validated route entry. Only an `on` entry for an exact owned path selects an alternate
/// upstream; every other entry is retained to prove the table and to reject bad configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouteEntry {
    pub method: Option<String>,
    pub path: String,
    pub wildcard: bool,
    pub mode: RouteMode,
    pub upstream: Option<Upstream>,
}

#[derive(Clone, Debug, Default)]
pub struct Routes {
    entries: Vec<RouteEntry>,
}

impl Routes {
    pub fn entries(&self) -> &[RouteEntry] {
        &self.entries
    }

    /// The upstream for an exact raw method and path-and-query target. A query string, an encoded
    /// or normalized path, or any method the route does not name does not match. `HEAD` falls back
    /// to the `GET` route when no `HEAD` route is defined.
    pub fn upstream(&self, method: &str, raw_target: &str) -> Option<&Upstream> {
        let find = |method: &str| {
            self.entries
                .iter()
                .find(|entry| {
                    entry.mode == RouteMode::On
                        && !entry.wildcard
                        && entry.method.as_deref() == Some(method)
                        && entry.path == raw_target
                })
                .and_then(|entry| entry.upstream.as_ref())
        };
        find(method).or_else(|| if method == "HEAD" { find("GET") } else { None })
    }
}

#[derive(Clone, Debug)]
pub struct EdgeConfig {
    pub listen: SocketAddr,
    pub upstream: Upstream,
    pub routes: Routes,
    pub client_ip_header: HeaderName,
}

impl EdgeConfig {
    /// Reads the process environment. Missing optional values take their defaults. Only the four
    /// edge variables are read, and a non-Unicode value is a configuration error rather than a
    /// panic.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var_os(name))
    }

    fn from_lookup<F>(lookup: F) -> Result<Self, ConfigError>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let mut values = HashMap::new();
        for name in [LISTEN_ENV, UPSTREAM_ENV, ROUTES_ENV, CLIENT_IP_HEADER_ENV] {
            if let Some(value) = lookup(name) {
                let value = value
                    .into_string()
                    .map_err(|_| ConfigError::NonUnicodeEnv(name))?;
                values.insert(name.to_string(), value);
            }
        }
        Self::from_values(&values)
    }

    /// Reads configuration from an explicit map, which keeps tests independent of the process
    /// environment.
    pub fn from_values(values: &HashMap<String, String>) -> Result<Self, ConfigError> {
        let listen_value = values
            .get(LISTEN_ENV)
            .map(String::as_str)
            .unwrap_or(DEFAULT_LISTEN);
        let listen = listen_value
            .parse::<SocketAddr>()
            .map_err(|_| ConfigError::InvalidListen(listen_value.to_string()))?;

        let upstream_value = values
            .get(UPSTREAM_ENV)
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or(ConfigError::MissingUpstream)?;
        let upstream = Upstream::parse(upstream_value).map_err(ConfigError::InvalidUpstream)?;

        let client_ip_header_value = values
            .get(CLIENT_IP_HEADER_ENV)
            .map(String::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(DEFAULT_CLIENT_IP_HEADER);
        let client_ip_header = client_ip_header_value
            .parse::<HeaderName>()
            .map_err(|_| ConfigError::InvalidClientIpHeader(client_ip_header_value.to_string()))?;

        let routes = match values
            .get(ROUTES_ENV)
            .map(String::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(path) => Routes::from_file(Path::new(path), &upstream)?,
            None => Routes::default(),
        };

        Ok(Self {
            listen,
            upstream,
            routes,
            client_ip_header,
        })
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoutesFile {
    #[serde(default)]
    upstreams: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    routes: std::collections::BTreeMap<String, RouteValue>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum RouteValue {
    Mode(String),
    Table(RouteTable),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteTable {
    mode: String,
    #[serde(default)]
    upstream: Option<String>,
}

impl Routes {
    pub fn from_file(path: &Path, node: &Upstream) -> Result<Self, ConfigError> {
        let text = fs::read_to_string(path).map_err(|error| ConfigError::ReadRoutes {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        Self::parse(&text, Some(path), node)
    }

    pub fn parse(text: &str, path: Option<&Path>, node: &Upstream) -> Result<Self, ConfigError> {
        let table =
            toml::from_str::<RoutesFile>(text).map_err(|error| ConfigError::ParseRoutes {
                path: path.map(Path::to_path_buf),
                message: error.to_string(),
            })?;

        let mut upstreams = std::collections::BTreeMap::new();
        for (name, value) in table.upstreams {
            if !is_upstream_name(&name) {
                return Err(ConfigError::InvalidUpstreamName { name });
            }
            let upstream =
                Upstream::parse(&value).map_err(|message| ConfigError::InvalidNamedUpstream {
                    name: name.clone(),
                    message,
                })?;
            if name == "node" && upstream.authority() != node.authority() {
                return Err(ConfigError::ReservedUpstream {
                    upstream: name,
                    expected: node.authority().to_string(),
                    actual: upstream.authority().to_string(),
                });
            }
            upstreams.insert(name, upstream);
        }

        let mut entries = Vec::with_capacity(table.routes.len());
        for (key, value) in table.routes {
            let (method, route_path, wildcard) =
                parse_route_key(&key).map_err(|reason| ConfigError::UnknownRoute {
                    key: key.clone(),
                    reason,
                })?;
            let (mode_value, upstream_name) = match value {
                RouteValue::Mode(mode) => (mode, None),
                RouteValue::Table(table) => (table.mode, table.upstream),
            };
            let mode =
                RouteMode::parse(&mode_value).map_err(|message| ConfigError::InvalidMode {
                    key: key.clone(),
                    message,
                })?;

            let upstream = match mode {
                RouteMode::On => {
                    validate_on_route(&key, method.as_deref(), &route_path, wildcard)?;
                    let name = upstream_name.ok_or_else(|| ConfigError::InvalidOnRoute {
                        key: key.clone(),
                        reason: "on requires an upstream".to_string(),
                    })?;
                    Some(match name.as_str() {
                        "node" => node.clone(),
                        _ => upstreams.get(&name).cloned().ok_or_else(|| {
                            ConfigError::UnknownUpstream {
                                key: key.clone(),
                                name,
                            }
                        })?,
                    })
                }
                RouteMode::Off => {
                    if upstream_name.is_some() {
                        return Err(ConfigError::InvalidOffRoute { key });
                    }
                    None
                }
                RouteMode::Shadow | RouteMode::Canary => {
                    return Err(ConfigError::InvalidMode {
                        key,
                        message: format!(
                            "{} is not implemented; only off and exact health on routes are accepted",
                            mode_name(mode)
                        ),
                    });
                }
            };

            if entries.iter().any(|existing: &RouteEntry| {
                existing.path == route_path
                    && (existing.method.is_none() || method.is_none())
                    && existing.method != method
            }) {
                return Err(ConfigError::DuplicateRoute { key });
            }

            entries.push(RouteEntry {
                method,
                path: route_path,
                wildcard,
                mode,
                upstream,
            });
        }
        Ok(Self { entries })
    }
}

fn validate_on_route(
    key: &str,
    method: Option<&str>,
    path: &str,
    wildcard: bool,
) -> Result<(), ConfigError> {
    let reason = if wildcard {
        Some("on does not accept a wildcard")
    } else {
        match (method, path) {
            (
                Some("GET" | "HEAD"),
                SOURCE_PRESETS_PATH
                | AVAILABILITY_ITEMS_PATH
                | AVAILABILITY_SET_PATH
                | AVAILABILITY_CHOOSE_PATH
                | BOT_SECTIONS_LIST_PATH
                | BOT_SECTIONS_CREATE_PATH
                | BOT_SECTIONS_UPDATE_PATH
                | BOT_SECTIONS_REMOVE_PATH
                | APPROVAL_RULES_LIST_PATH
                | APPROVAL_RULES_SET_PATH
                | APPROVAL_RULES_REMOVE_PATH,
            ) => Some("the authenticated RPC routes are owned only for POST"),
            (
                Some("POST"),
                SOURCE_PRESETS_PATH
                | AVAILABILITY_ITEMS_PATH
                | AVAILABILITY_SET_PATH
                | AVAILABILITY_CHOOSE_PATH
                | BOT_SECTIONS_LIST_PATH
                | BOT_SECTIONS_CREATE_PATH
                | BOT_SECTIONS_UPDATE_PATH
                | BOT_SECTIONS_REMOVE_PATH
                | APPROVAL_RULES_LIST_PATH
                | APPROVAL_RULES_SET_PATH
                | APPROVAL_RULES_REMOVE_PATH,
            ) => None,
            (Some("GET" | "HEAD"), path) if ON_PATHS.contains(&path) => None,
            (Some("POST"), _) => Some(
                "POST is owned only for /rpc/capabilities/sourcePresets, /rpc/availability/items, /rpc/availability/set, /rpc/availability/chooseForSpace, the four /rpc/botSections/* routes and the three /rpc/approvalRules/* routes",
            ),
            (Some("GET" | "HEAD"), _) => Some(
                "on is limited to the exact paths /health, /ready, /api/v1/integration-claims, POST /rpc/capabilities/sourcePresets, POST /rpc/availability/items, POST /rpc/availability/set, POST /rpc/availability/chooseForSpace, the four POST /rpc/botSections/* routes and the three POST /rpc/approvalRules/* routes",
            ),
            (Some(_), _) => Some("on accepts only GET, HEAD, and the exact authenticated POSTs"),
            (None, _) => Some("on requires an explicit method"),
        }
    };
    match reason {
        Some(reason) => Err(ConfigError::InvalidOnRoute {
            key: key.to_string(),
            reason: reason.to_string(),
        }),
        None => Ok(()),
    }
}

fn is_upstream_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn mode_name(mode: RouteMode) -> &'static str {
    match mode {
        RouteMode::Off => "off",
        RouteMode::Shadow => "shadow",
        RouteMode::Canary => "canary",
        RouteMode::On => "on",
    }
}

/// A route key is `METHOD /path` or `/path`; a wildcard is a single trailing `/*`.
fn parse_route_key(key: &str) -> Result<(Option<String>, String, bool), String> {
    if key.is_empty() {
        return Err("route key is empty".to_string());
    }
    if key.trim() != key {
        return Err("route key has leading or trailing whitespace".to_string());
    }

    let (method, path) = match key.split_once(' ') {
        Some((method, path)) => {
            if method.is_empty() {
                return Err("route method is empty".to_string());
            }
            if !is_http_token(method) || !method.bytes().all(|byte| byte.is_ascii_uppercase()) {
                return Err(format!("invalid route method {method:?}"));
            }
            (Some(method.to_string()), path)
        }
        None => (None, key),
    };

    if path.is_empty() {
        return Err("route path is empty".to_string());
    }
    if !path.starts_with('/') {
        return Err(format!("route path {path:?} must start with /"));
    }
    if path.contains(' ') {
        return Err("route path contains whitespace".to_string());
    }
    if path.contains('?') || path.contains('#') {
        return Err("route path must not include a query or fragment".to_string());
    }
    let wildcard = match path.find('*') {
        Some(index) => {
            if index + 1 != path.len() || index == 0 || path.as_bytes()[index - 1] != b'/' {
                return Err("wildcard must be a single trailing /*".to_string());
            }
            true
        }
        None => false,
    };

    Ok((method, path.to_string(), wildcard))
}

fn is_http_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

#[derive(Debug)]
pub enum ConfigError {
    MissingUpstream,
    InvalidListen(String),
    InvalidUpstream(String),
    InvalidClientIpHeader(String),
    NonUnicodeEnv(&'static str),
    ReadRoutes {
        path: std::path::PathBuf,
        message: String,
    },
    ParseRoutes {
        path: Option<std::path::PathBuf>,
        message: String,
    },
    UnknownRoute {
        key: String,
        reason: String,
    },
    InvalidMode {
        key: String,
        message: String,
    },
    InvalidUpstreamName {
        name: String,
    },
    InvalidNamedUpstream {
        name: String,
        message: String,
    },
    ReservedUpstream {
        upstream: String,
        expected: String,
        actual: String,
    },
    UnknownUpstream {
        key: String,
        name: String,
    },
    InvalidOnRoute {
        key: String,
        reason: String,
    },
    InvalidOffRoute {
        key: String,
    },
    DuplicateRoute {
        key: String,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingUpstream => write!(formatter, "{UPSTREAM_ENV} is required"),
            Self::InvalidListen(value) => {
                write!(formatter, "{LISTEN_ENV} is not a socket address: {value:?}")
            }
            Self::InvalidUpstream(message) => {
                write!(formatter, "{UPSTREAM_ENV} is invalid: {message}")
            }
            Self::InvalidClientIpHeader(value) => {
                write!(
                    formatter,
                    "{CLIENT_IP_HEADER_ENV} is not a header name: {value:?}"
                )
            }
            Self::NonUnicodeEnv(name) => {
                write!(formatter, "{name} must be valid Unicode")
            }
            Self::ReadRoutes { path, message } => {
                write!(
                    formatter,
                    "cannot read routes file {}: {message}",
                    path.display()
                )
            }
            Self::ParseRoutes { path, message } => match path {
                Some(path) => write!(
                    formatter,
                    "invalid routes file {}: {message}",
                    path.display()
                ),
                None => write!(formatter, "invalid routes file: {message}"),
            },
            Self::UnknownRoute { key, reason } => {
                write!(formatter, "invalid route {key:?}: {reason}")
            }
            Self::InvalidMode { key, message } => {
                write!(formatter, "route {key:?} has an invalid mode: {message}")
            }
            Self::InvalidUpstreamName { name } => {
                write!(
                    formatter,
                    "upstream name {name:?} must be non-empty ASCII letters, digits, - or _"
                )
            }
            Self::InvalidNamedUpstream { name, message } => {
                write!(formatter, "upstream {name:?} is invalid: {message}")
            }
            Self::ReservedUpstream {
                upstream,
                expected,
                actual,
            } => write!(
                formatter,
                "upstream {upstream:?} is reserved for {UPSTREAM_ENV} ({expected}), not {actual}"
            ),
            Self::UnknownUpstream { key, name } => {
                write!(formatter, "route {key:?} names unknown upstream {name:?}")
            }
            Self::InvalidOnRoute { key, reason } => {
                write!(formatter, "route {key:?} cannot be on: {reason}")
            }
            Self::InvalidOffRoute { key } => {
                write!(
                    formatter,
                    "route {key:?} is off and must not select an upstream"
                )
            }
            Self::DuplicateRoute { key } => {
                write!(formatter, "route {key:?} duplicates another route")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::upstream::Upstream;

    use super::{
        CLIENT_IP_HEADER_ENV, ConfigError, EdgeConfig, LISTEN_ENV, ROUTES_ENV, RouteMode, Routes,
        UPSTREAM_ENV,
    };

    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

    struct TempRoutes(PathBuf);

    impl TempRoutes {
        fn new(contents: &str) -> Self {
            let id = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "rakazo-edge-routes-{}-{id}.toml",
                std::process::id()
            ));
            fs::write(&path, contents).unwrap();
            Self(path)
        }

        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }
    }

    impl Drop for TempRoutes {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn values(upstream: &str) -> HashMap<String, String> {
        HashMap::from([(UPSTREAM_ENV.to_string(), upstream.to_string())])
    }

    fn node() -> Upstream {
        Upstream::parse("http://api:3100").unwrap()
    }

    fn parse(text: &str) -> Result<Routes, ConfigError> {
        Routes::parse(text, None, &node())
    }

    fn parse_file(contents: &str) -> Result<Routes, ConfigError> {
        let file = TempRoutes::new(contents);
        Routes::from_file(Path::new(file.path()), &node())
    }

    fn parse_with_health(routes: &str) -> Result<Routes, ConfigError> {
        parse(&format!(
            "[upstreams]\nhealth = \"http://api-health:3110\"\n[routes]\n{routes}"
        ))
    }

    #[test]
    fn missing_upstream_fails() {
        let error = EdgeConfig::from_values(&HashMap::new()).unwrap_err();
        assert!(matches!(error, ConfigError::MissingUpstream));
    }

    #[test]
    fn empty_upstream_fails() {
        let error = EdgeConfig::from_values(&values("")).unwrap_err();
        assert!(matches!(error, ConfigError::MissingUpstream));
    }

    #[test]
    fn valid_config_uses_defaults() {
        let config = EdgeConfig::from_values(&values("http://api:3100")).unwrap();
        assert_eq!(config.listen.to_string(), "0.0.0.0:3100");
        assert_eq!(config.client_ip_header.as_str(), "x-forwarded-for");
        assert!(config.routes.entries().is_empty());
        assert_eq!(config.upstream.authority(), "api:3100");
    }

    #[test]
    fn invalid_listen_address_fails() {
        let mut input = values("http://api:3100");
        input.insert(LISTEN_ENV.to_string(), "not-an-address".to_string());
        let error = EdgeConfig::from_values(&input).unwrap_err();
        assert!(matches!(error, ConfigError::InvalidListen(value) if value == "not-an-address"));
    }

    #[test]
    fn invalid_upstream_fails() {
        for upstream in [
            "not a url",
            "https://api:3100",
            "http://",
            "http://api:3100/base",
            "http://user:pass@api:3100",
        ] {
            let error = EdgeConfig::from_values(&values(upstream)).unwrap_err();
            assert!(
                matches!(error, ConfigError::InvalidUpstream(_)),
                "{upstream} should fail"
            );
        }
    }

    #[test]
    fn invalid_client_ip_header_fails() {
        let mut input = values("http://api:3100");
        input.insert(CLIENT_IP_HEADER_ENV.to_string(), "not a header".to_string());
        let error = EdgeConfig::from_values(&input).unwrap_err();
        assert!(matches!(error, ConfigError::InvalidClientIpHeader(_)));
    }

    #[test]
    fn valid_routes_parse() {
        let file = TempRoutes::new(
            r#"
[routes]
"GET /health" = "off"
"/api/*" = "off"
"/ready" = "off"
"#,
        );
        let mut input = values("http://api:3100");
        input.insert(ROUTES_ENV.to_string(), file.path().to_string());
        let config = EdgeConfig::from_values(&input).unwrap();
        let entries = config.routes.entries();
        assert_eq!(entries.len(), 3);
        let health = entries
            .iter()
            .find(|entry| entry.path == "/health")
            .unwrap();
        assert_eq!(health.method.as_deref(), Some("GET"));
        assert_eq!(health.mode, RouteMode::Off);
        assert!(health.upstream.is_none());
        let wildcard = entries.iter().find(|entry| entry.path == "/api/*").unwrap();
        assert!(wildcard.wildcard);
        assert_eq!(wildcard.method, None);
        let ready = entries.iter().find(|entry| entry.path == "/ready").unwrap();
        assert_eq!(ready.method, None);
    }

    #[test]
    fn on_routes_and_named_upstreams_parse() {
        let routes = parse(
            r#"
[upstreams]
node = "http://api:3100"
health = "http://api-health:3110"

[routes]
"GET /health" = { mode = "on", upstream = "health" }
"GET /ready" = { mode = "on", upstream = "health" }
"HEAD /ready" = { mode = "on", upstream = "health" }
"/api/*" = "off"
"#,
        )
        .unwrap();
        assert_eq!(routes.entries().len(), 4);
        assert_eq!(
            routes.upstream("GET", "/health").unwrap().authority(),
            "api-health:3110"
        );
        assert_eq!(
            routes.upstream("HEAD", "/health").unwrap().authority(),
            "api-health:3110"
        );
        assert_eq!(
            routes.upstream("GET", "/ready").unwrap().authority(),
            "api-health:3110"
        );
        let fallback = routes
            .entries()
            .iter()
            .find(|entry| entry.path == "/api/*")
            .unwrap();
        assert_eq!(fallback.mode, RouteMode::Off);
        assert!(fallback.upstream.is_none());
    }

    #[test]
    fn health_routes_match_only_exact_raw_targets() {
        let routes = parse_with_health(
            r#"
"GET /health" = { mode = "on", upstream = "health" }
"GET /ready" = { mode = "on", upstream = "health" }
"#,
        )
        .unwrap();
        for method in ["GET", "HEAD"] {
            for path in ["/health", "/ready"] {
                assert!(routes.upstream(method, path).is_some(), "{method} {path}");
            }
        }
        for (method, path) in [
            ("GET", "/health?x=1"),
            ("GET", "/health?"),
            ("GET", "/health/"),
            ("GET", "/HEALTH"),
            ("GET", "/%68ealth"),
            ("GET", "//health"),
            ("GET", "/health/../health"),
            ("POST", "/health"),
            ("OPTIONS", "/health"),
            ("QUERY", "/health"),
            ("GET", "/api/health"),
            ("GET", "/internal/health"),
        ] {
            assert!(
                routes.upstream(method, path).is_none(),
                "{method} {path} must stay on Node"
            );
        }
    }

    #[test]
    fn source_presets_accepts_only_the_exact_post_target() {
        let routes = parse_with_health(
            r#"
"POST /rpc/capabilities/sourcePresets" = { mode = "on", upstream = "health" }
"#,
        )
        .unwrap();
        assert_eq!(routes.entries().len(), 1);
        assert_eq!(
            routes
                .upstream("POST", "/rpc/capabilities/sourcePresets")
                .unwrap()
                .authority(),
            "api-health:3110"
        );
        for (method, path) in [
            ("GET", "/rpc/capabilities/sourcePresets"),
            ("HEAD", "/rpc/capabilities/sourcePresets"),
            ("OPTIONS", "/rpc/capabilities/sourcePresets"),
            ("PUT", "/rpc/capabilities/sourcePresets"),
            ("PATCH", "/rpc/capabilities/sourcePresets"),
            ("DELETE", "/rpc/capabilities/sourcePresets"),
            ("POST", "/rpc/capabilities/sourcePresets/"),
            ("POST", "/rpc/capabilities/sourcePresets?"),
            ("POST", "/rpc/capabilities/sourcePresets?x=1"),
            ("POST", "/RPC/capabilities/sourcePresets"),
            ("POST", "/rpc/CAPABILITIES/sourcePresets"),
            ("POST", "/rpc/capabilities/SOURCEPRESETS"),
            ("POST", "/rpc/capabilities/source%50resets"),
            ("POST", "/rpc/%63apabilities/sourcePresets"),
            ("POST", "/rpc/capabilities/sourcePreset%73"),
            ("POST", "/rpc/capabilities/sourcePresets%2F"),
            ("POST", "/rpc/capabilities/sourcePreset"),
            ("POST", "/rpc/capabilities/sourcePresets/extra"),
            ("POST", "//rpc/capabilities/sourcePresets"),
            ("POST", "/rpc/capabilities/../capabilities/sourcePresets"),
        ] {
            assert!(
                routes.upstream(method, path).is_none(),
                "{method} {path} must stay on Node"
            );
        }
    }

    #[test]
    fn availability_items_accepts_only_the_exact_post_target() {
        let routes = parse_with_health(
            r#"
"POST /rpc/availability/items" = { mode = "on", upstream = "health" }
"#,
        )
        .unwrap();
        assert_eq!(routes.entries().len(), 1);
        assert_eq!(
            routes
                .upstream("POST", "/rpc/availability/items")
                .unwrap()
                .authority(),
            "api-health:3110"
        );
        for (method, path) in [
            ("GET", "/rpc/availability/items"),
            ("HEAD", "/rpc/availability/items"),
            ("OPTIONS", "/rpc/availability/items"),
            ("PUT", "/rpc/availability/items"),
            ("PATCH", "/rpc/availability/items"),
            ("DELETE", "/rpc/availability/items"),
            ("POST", "/rpc/availability/items/"),
            ("POST", "/rpc/availability/items?"),
            ("POST", "/rpc/availability/items?x=1"),
            ("POST", "/RPC/availability/items"),
            ("POST", "/rpc/AVAILABILITY/items"),
            ("POST", "/rpc/availability/ITEMS"),
            ("POST", "/rpc/availability%2Fitems"),
            ("POST", "/rpc/%61vailability/items"),
            ("POST", "/rpc/availability/item"),
            ("POST", "/rpc/availability/items/extra"),
            ("POST", "//rpc/availability/items"),
            ("POST", "/rpc/availability/../availability/items"),
        ] {
            assert!(
                routes.upstream(method, path).is_none(),
                "{method} {path} must stay on Node"
            );
        }
    }

    #[test]
    fn availability_set_accepts_only_the_exact_post_target() {
        let routes = parse_with_health(
            r#"
"POST /rpc/availability/set" = { mode = "on", upstream = "health" }
"#,
        )
        .unwrap();
        assert_eq!(routes.entries().len(), 1);
        assert_eq!(
            routes
                .upstream("POST", "/rpc/availability/set")
                .unwrap()
                .authority(),
            "api-health:3110"
        );
        for (method, path) in [
            ("GET", "/rpc/availability/set"),
            ("HEAD", "/rpc/availability/set"),
            ("OPTIONS", "/rpc/availability/set"),
            ("PUT", "/rpc/availability/set"),
            ("PATCH", "/rpc/availability/set"),
            ("DELETE", "/rpc/availability/set"),
            ("POST", "/rpc/availability/set/"),
            ("POST", "/rpc/availability/set?"),
            ("POST", "/rpc/availability/set?x=1"),
            ("POST", "/RPC/availability/set"),
            ("POST", "/rpc/AVAILABILITY/set"),
            ("POST", "/rpc/availability/SET"),
            ("POST", "/rpc/availability%2Fset"),
            ("POST", "/rpc/%61vailability/set"),
            ("POST", "/rpc/availability/se"),
            ("POST", "/rpc/availability/set/extra"),
            ("POST", "//rpc/availability/set"),
            ("POST", "/rpc/availability/../availability/set"),
        ] {
            assert!(
                routes.upstream(method, path).is_none(),
                "{method} {path} must stay on Node"
            );
        }
    }

    #[test]
    fn availability_choose_accepts_only_the_exact_post_target() {
        let routes = parse_with_health(
            r#"
"POST /rpc/availability/chooseForSpace" = { mode = "on", upstream = "health" }
"#,
        )
        .unwrap();
        assert_eq!(routes.entries().len(), 1);
        assert_eq!(
            routes
                .upstream("POST", "/rpc/availability/chooseForSpace")
                .unwrap()
                .authority(),
            "api-health:3110"
        );
        for (method, path) in [
            ("GET", "/rpc/availability/chooseForSpace"),
            ("HEAD", "/rpc/availability/chooseForSpace"),
            ("OPTIONS", "/rpc/availability/chooseForSpace"),
            ("PUT", "/rpc/availability/chooseForSpace"),
            ("PATCH", "/rpc/availability/chooseForSpace"),
            ("DELETE", "/rpc/availability/chooseForSpace"),
            ("POST", "/rpc/availability/chooseForSpace/"),
            ("POST", "/rpc/availability/chooseForSpace?"),
            ("POST", "/rpc/availability/chooseForSpace?x=1"),
            ("POST", "/RPC/availability/chooseForSpace"),
            ("POST", "/rpc/AVAILABILITY/chooseForSpace"),
            ("POST", "/rpc/availability/CHOOSEFORSPACE"),
            ("POST", "/rpc/availability%2FchooseForSpace"),
            ("POST", "/rpc/%61vailability/chooseForSpace"),
            ("POST", "/rpc/availability/chooseforspace"),
            ("POST", "/rpc/availability/chooseFor"),
            ("POST", "/rpc/availability/chooseForSpace/extra"),
            ("POST", "//rpc/availability/chooseForSpace"),
            ("POST", "/rpc/availability/../availability/chooseForSpace"),
        ] {
            assert!(
                routes.upstream(method, path).is_none(),
                "{method} {path} must stay on Node"
            );
        }
    }

    #[test]
    fn bot_sections_accept_only_the_exact_post_targets() {
        for path in [
            "/rpc/botSections/list",
            "/rpc/botSections/create",
            "/rpc/botSections/update",
            "/rpc/botSections/remove",
        ] {
            let routes = parse_with_health(&format!(
                "\"POST {path}\" = {{ mode = \"on\", upstream = \"health\" }}\n"
            ))
            .unwrap();
            assert_eq!(routes.entries().len(), 1, "{path}");
            assert_eq!(
                routes.upstream("POST", path).unwrap().authority(),
                "api-health:3110",
                "{path}"
            );
            for (method, other) in [
                ("GET", path.to_string()),
                ("HEAD", path.to_string()),
                ("OPTIONS", path.to_string()),
                ("PUT", path.to_string()),
                ("PATCH", path.to_string()),
                ("DELETE", path.to_string()),
                ("POST", format!("{path}/")),
                ("POST", format!("{path}?")),
                ("POST", format!("{path}?x=1")),
                ("POST", path.replace("/rpc/", "/RPC/")),
                ("POST", path.replace("botSections", "BOTSECTIONS")),
                (
                    "POST",
                    path.replacen("/rpc/botSections/", "/rpc/botSections%2F", 1),
                ),
                ("POST", path.replace("botSections", "bot%53ections")),
                ("POST", format!("{path}/extra")),
                ("POST", format!("/{path}")),
                (
                    "POST",
                    format!(
                        "/rpc/botSections/../botSections/{}",
                        &path["/rpc/botSections/".len()..]
                    ),
                ),
            ] {
                assert!(
                    routes.upstream(method, &other).is_none(),
                    "{method} {other} must stay on Node"
                );
            }
        }
    }

    #[test]
    fn approval_rules_accept_only_the_exact_post_targets() {
        for path in [
            "/rpc/approvalRules/list",
            "/rpc/approvalRules/set",
            "/rpc/approvalRules/remove",
        ] {
            let routes = parse_with_health(&format!(
                "\"POST {path}\" = {{ mode = \"on\", upstream = \"health\" }}\n"
            ))
            .unwrap();
            assert_eq!(routes.entries().len(), 1, "{path}");
            assert_eq!(
                routes.upstream("POST", path).unwrap().authority(),
                "api-health:3110",
                "{path}"
            );
            for (method, other) in [
                ("GET", path.to_string()),
                ("HEAD", path.to_string()),
                ("OPTIONS", path.to_string()),
                ("PUT", path.to_string()),
                ("PATCH", path.to_string()),
                ("DELETE", path.to_string()),
                ("POST", format!("{path}/")),
                ("POST", format!("{path}?")),
                ("POST", format!("{path}?x=1")),
                ("POST", path.replace("/rpc/", "/RPC/")),
                ("POST", path.replace("approvalRules", "APPROVALRULES")),
                (
                    "POST",
                    path.replacen("/rpc/approvalRules/", "/rpc/approvalRules%2F", 1),
                ),
                ("POST", path.replace("approvalRules", "approval%52ules")),
                ("POST", format!("{path}/extra")),
                ("POST", format!("/{path}")),
                (
                    "POST",
                    format!(
                        "/rpc/approvalRules/../approvalRules/{}",
                        &path["/rpc/approvalRules/".len()..]
                    ),
                ),
            ] {
                assert!(
                    routes.upstream(method, &other).is_none(),
                    "{method} {other} must stay on Node"
                );
            }
        }
    }

    #[test]
    fn integration_claims_matches_only_the_exact_raw_target() {
        let routes = parse_with_health(
            r#"
"GET /api/v1/integration-claims" = { mode = "on", upstream = "health" }
"#,
        )
        .unwrap();
        for method in ["GET", "HEAD"] {
            assert_eq!(
                routes
                    .upstream(method, "/api/v1/integration-claims")
                    .unwrap()
                    .authority(),
                "api-health:3110",
                "{method}"
            );
        }
        for (method, path) in [
            ("GET", "/api/v1/integration-claims?x=1"),
            ("GET", "/api/v1/integration-claims?"),
            ("GET", "/api/v1/integration-claims/"),
            ("GET", "/API/v1/integration-claims"),
            ("GET", "/api/v1/INTEGRATION-CLAIMS"),
            ("GET", "/api/v1/integration%2Dclaims"),
            ("GET", "/api/v1/integration%2dclaims"),
            ("GET", "/api/v1/integration-claim"),
            ("GET", "/api/v1/integration-claims/confirm"),
            ("GET", "//api/v1/integration-claims"),
            ("GET", "/api/v1/../v1/integration-claims"),
            ("POST", "/api/v1/integration-claims"),
            ("OPTIONS", "/api/v1/integration-claims"),
            ("QUERY", "/api/v1/integration-claims"),
        ] {
            assert!(
                routes.upstream(method, path).is_none(),
                "{method} {path} must stay on Node"
            );
        }
    }

    #[test]
    fn an_explicit_head_claims_route_is_accepted() {
        let routes = parse_with_health(
            r#"
"GET /api/v1/integration-claims" = { mode = "on", upstream = "health" }
"HEAD /api/v1/integration-claims" = { mode = "on", upstream = "health" }
"#,
        )
        .unwrap();
        assert_eq!(
            routes
                .upstream("HEAD", "/api/v1/integration-claims")
                .unwrap()
                .authority(),
            "api-health:3110"
        );
    }

    #[test]
    fn off_routes_never_match() {
        let routes = parse(
            r#"
[routes]
"GET /health" = "off"
"HEAD /ready" = "off"
"#,
        )
        .unwrap();
        assert!(routes.upstream("GET", "/health").is_none());
        assert!(routes.upstream("HEAD", "/ready").is_none());
    }

    #[test]
    fn head_prefers_an_explicit_head_route_and_otherwise_uses_get() {
        let routes = parse(
            r#"
[upstreams]
health = "http://api-health:3110"
head = "http://api-head:3111"

[routes]
"GET /health" = { mode = "on", upstream = "health" }
"HEAD /health" = { mode = "on", upstream = "head" }
"#,
        )
        .unwrap();
        assert_eq!(
            routes.upstream("GET", "/health").unwrap().authority(),
            "api-health:3110"
        );
        assert_eq!(
            routes.upstream("HEAD", "/health").unwrap().authority(),
            "api-head:3111"
        );

        let get_only = parse_with_health(
            r#"
"GET /health" = { mode = "on", upstream = "health" }
"#,
        )
        .unwrap();
        assert_eq!(
            get_only.upstream("HEAD", "/health").unwrap().authority(),
            "api-health:3110"
        );
    }

    #[test]
    fn on_rejects_inexact_methods_and_paths() {
        for key in [
            "POST /health",
            "OPTIONS /health",
            "GET /HEALTH",
            "GET /health/",
            "GET /health/*",
            "GET /health/extra",
            "GET /api/*",
            "GET /internal/health",
            "GET /internal/*",
            "/health",
            "/internal/health",
            "POST /api/v1/integration-claims",
            "OPTIONS /api/v1/integration-claims",
            "GET /api/v1/integration-claims/",
            "GET /API/v1/integration-claims",
            "GET /api/v1/integration%2Dclaims",
            "GET /api/v1/integration-claims/*",
            "GET /api/v1/*",
            "/api/v1/integration-claims",
            "GET /rpc/capabilities/sourcePresets",
            "HEAD /rpc/capabilities/sourcePresets",
            "OPTIONS /rpc/capabilities/sourcePresets",
            "POST /health",
            "POST /ready",
            "POST /api/v1/integration-claims",
            "POST /rpc/capabilities/sourcePresets/",
            "POST /RPC/capabilities/sourcePresets",
            "POST /rpc/capabilities/source%50resets",
            "POST /rpc/capabilities/sourcePresets/*",
            "POST /rpc/capabilities/*",
            "POST /rpc/capabilities/sourcePreset",
            "POST /rpc/me",
            "/rpc/capabilities/sourcePresets",
            "GET /rpc/availability/items",
            "HEAD /rpc/availability/items",
            "OPTIONS /rpc/availability/items",
            "POST /rpc/availability/items/",
            "POST /RPC/availability/items",
            "POST /rpc/availability%2Fitems",
            "POST /rpc/availability/*",
            "POST /rpc/availability/item",
            "/rpc/availability/items",
            "GET /rpc/availability/set",
            "HEAD /rpc/availability/set",
            "OPTIONS /rpc/availability/set",
            "POST /rpc/availability/set/",
            "POST /RPC/availability/set",
            "POST /rpc/availability%2Fset",
            "POST /rpc/availability/*",
            "POST /rpc/availability/se",
            "/rpc/availability/set",
            "GET /rpc/availability/chooseForSpace",
            "HEAD /rpc/availability/chooseForSpace",
            "OPTIONS /rpc/availability/chooseForSpace",
            "POST /rpc/availability/chooseForSpace/",
            "POST /RPC/availability/chooseForSpace",
            "POST /rpc/availability%2FchooseForSpace",
            "POST /rpc/availability/*",
            "POST /rpc/availability/chooseFor",
            "/rpc/availability/chooseForSpace",
            "GET /rpc/botSections/list",
            "HEAD /rpc/botSections/list",
            "OPTIONS /rpc/botSections/list",
            "PUT /rpc/botSections/create",
            "POST /rpc/botSections/list/",
            "POST /RPC/botSections/list",
            "POST /rpc/botSections%2Flist",
            "POST /rpc/botSections/*",
            "POST /rpc/botSections/listX",
            "POST /rpc/botSections/",
            "POST /rpc/botSections/list/add",
            "/rpc/botSections/list",
            "GET /rpc/approvalRules/list",
            "HEAD /rpc/approvalRules/list",
            "OPTIONS /rpc/approvalRules/list",
            "PUT /rpc/approvalRules/set",
            "POST /rpc/approvalRules/remove/",
            "POST /RPC/approvalRules/list",
            "POST /rpc/approvalRules%2Flist",
            "POST /rpc/approvalRules/*",
            "POST /rpc/approvalRules/listX",
            "POST /rpc/approvalRules/",
            "/rpc/approvalRules/list",
        ] {
            let text = format!(
                "[upstreams]\nhealth = \"http://api-health:3110\"\n[routes]\n\"{key}\" = {{ mode = \"on\", upstream = \"health\" }}\n"
            );
            let error = parse(&text).unwrap_err();
            assert!(
                matches!(error, ConfigError::InvalidOnRoute { .. }),
                "{key:?} should fail: {error}"
            );
        }
    }

    #[test]
    fn on_requires_a_known_upstream() {
        let missing = parse(
            "[upstreams]\nhealth = \"http://api-health:3110\"\n[routes]\n\"GET /health\" = { mode = \"on\" }\n",
        )
        .unwrap_err();
        assert!(matches!(missing, ConfigError::InvalidOnRoute { .. }));

        let unknown = parse(
            "[upstreams]\nhealth = \"http://api-health:3110\"\n[routes]\n\"GET /health\" = { mode = \"on\", upstream = \"other\" }\n",
        )
        .unwrap_err();
        assert!(matches!(unknown, ConfigError::UnknownUpstream { .. }));

        let node_route =
            parse("[routes]\n\"GET /health\" = { mode = \"on\", upstream = \"node\" }\n").unwrap();
        assert_eq!(
            node_route.upstream("GET", "/health").unwrap().authority(),
            "api:3100"
        );
    }

    #[test]
    fn off_rejects_an_upstream_selection() {
        let error = parse(
            "[upstreams]\nhealth = \"http://api-health:3110\"\n[routes]\n\"GET /health\" = { mode = \"off\", upstream = \"health\" }\n",
        )
        .unwrap_err();
        assert!(matches!(error, ConfigError::InvalidOffRoute { .. }));
    }

    #[test]
    fn the_node_upstream_name_must_match_the_environment_upstream() {
        let matching = parse("[upstreams]\nnode = \"http://api:3100\"\n").unwrap();
        assert!(matching.entries().is_empty());

        let error = parse("[upstreams]\nnode = \"http://elsewhere:3100\"\n").unwrap_err();
        assert!(matches!(error, ConfigError::ReservedUpstream { .. }));
    }

    #[test]
    fn duplicate_route_definitions_fail() {
        let method_and_bare =
            parse("[routes]\n\"/health\" = \"off\"\n\"GET /health\" = \"off\"\n").unwrap_err();
        assert!(matches!(
            method_and_bare,
            ConfigError::DuplicateRoute { .. }
        ));

        let repeated_toml_key =
            parse_file("[routes]\n\"/api/*\" = \"off\"\n\"/api/*\" = \"off\"\n").unwrap_err();
        assert!(matches!(repeated_toml_key, ConfigError::ParseRoutes { .. }));

        parse(
            "[upstreams]\nhealth = \"http://api-health:3110\"\n[routes]\n\"GET /health\" = { mode = \"on\", upstream = \"health\" }\n\"HEAD /health\" = { mode = \"on\", upstream = \"health\" }\n",
        )
        .unwrap();
    }

    #[test]
    fn unsupported_modes_fail() {
        for mode in ["shadow", "canary"] {
            let error = parse_file(&format!("[routes]\n\"/api/*\" = \"{mode}\"\n")).unwrap_err();
            assert!(
                matches!(error, ConfigError::InvalidMode { .. }),
                "{mode} should fail"
            );
        }
    }

    #[test]
    fn unknown_mode_fails() {
        let error = parse_file("[routes]\n\"/api/*\" = \"sometimes\"\n").unwrap_err();
        assert!(matches!(error, ConfigError::InvalidMode { .. }));
    }

    #[test]
    fn unknown_route_key_fails() {
        for key in [
            "",
            "api",
            "GET api",
            "get /api",
            "GET ",
            "/api?x=1",
            "GET /health?x=1",
            "/api/**",
            "/api/*/x",
        ] {
            let error = parse_file(&format!("[routes]\n\"{key}\" = \"off\"\n")).unwrap_err();
            assert!(
                matches!(error, ConfigError::UnknownRoute { .. }),
                "{key:?} should fail"
            );
        }
    }

    #[test]
    fn missing_routes_file_fails() {
        let path = std::env::temp_dir().join("rakazo-edge-routes-that-do-not-exist.toml");
        let error = Routes::from_file(&path, &node()).unwrap_err();
        assert!(matches!(error, ConfigError::ReadRoutes { .. }));
    }

    #[test]
    fn invalid_toml_and_unknown_top_level_keys_fail() {
        let invalid = TempRoutes::new("[routes\n");
        assert!(matches!(
            Routes::from_file(Path::new(invalid.path()), &node()),
            Err(ConfigError::ParseRoutes { .. })
        ));
        let unknown = TempRoutes::new("[other]\n\"/api/*\" = \"off\"\n");
        assert!(matches!(
            Routes::from_file(Path::new(unknown.path()), &node()),
            Err(ConfigError::ParseRoutes { .. })
        ));
    }

    #[test]
    fn empty_routes_file_is_valid() {
        let routes = parse_file("").unwrap();
        assert!(routes.entries().is_empty());
    }

    #[test]
    fn non_unicode_edge_variable_fails() {
        let bad = non_unicode_os();
        let error = EdgeConfig::from_lookup(|name| {
            if name == UPSTREAM_ENV {
                Some(bad.clone())
            } else {
                None
            }
        })
        .unwrap_err();
        assert!(matches!(error, ConfigError::NonUnicodeEnv(UPSTREAM_ENV)));
    }

    fn non_unicode_os() -> std::ffi::OsString {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            std::ffi::OsString::from_vec(vec![0xff])
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0xd800])
        }
    }
}
