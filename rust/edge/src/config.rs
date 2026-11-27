//! Environment and route-table configuration for the edge.
//!
//! The Wave 0 edge only proxies. Modes other than `off` parse but refuse to start, so a later
//! switch is a configuration change rather than a new code path.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;

use http::HeaderName;
use serde::Deserialize;

use crate::upstream::Upstream;

pub const LISTEN_ENV: &str = "RAKAZO_EDGE_LISTEN";
pub const UPSTREAM_ENV: &str = "RAKAZO_EDGE_UPSTREAM";
pub const ROUTES_ENV: &str = "RAKAZO_EDGE_ROUTES";
pub const CLIENT_IP_HEADER_ENV: &str = "RAKAZO_EDGE_CLIENT_IP_HEADER";

pub const DEFAULT_LISTEN: &str = "0.0.0.0:3100";
pub const DEFAULT_CLIENT_IP_HEADER: &str = "x-forwarded-for";

/// The only mode Wave 0 implements. The other modes are parsed so a future switch is a
/// configuration change, but they fail startup until their behavior exists.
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

/// One validated route entry. Wave 0 has no alternate handler, so the entry is retained only to
/// prove the table and to keep the parser ready for later modes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouteEntry {
    pub method: Option<String>,
    pub path: String,
    pub wildcard: bool,
    pub mode: RouteMode,
}

#[derive(Clone, Debug, Default)]
pub struct Routes {
    entries: Vec<RouteEntry>,
}

impl Routes {
    pub fn entries(&self) -> &[RouteEntry] {
        &self.entries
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
            Some(path) => Routes::from_file(Path::new(path))?,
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
    routes: std::collections::BTreeMap<String, String>,
}

impl Routes {
    pub fn from_file(path: &Path) -> Result<Self, ConfigError> {
        let text = fs::read_to_string(path).map_err(|error| ConfigError::ReadRoutes {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        Self::parse(&text, Some(path))
    }

    pub fn parse(text: &str, path: Option<&Path>) -> Result<Self, ConfigError> {
        let table =
            toml::from_str::<RoutesFile>(text).map_err(|error| ConfigError::ParseRoutes {
                path: path.map(Path::to_path_buf),
                message: error.to_string(),
            })?;
        let mut entries = Vec::with_capacity(table.routes.len());
        for (key, mode) in table.routes {
            let (method, route_path, wildcard) =
                parse_route_key(&key).map_err(|reason| ConfigError::UnknownRoute {
                    key: key.clone(),
                    reason,
                })?;
            let mode = RouteMode::parse(&mode).map_err(|message| ConfigError::InvalidMode {
                key: key.clone(),
                message,
            })?;
            if mode != RouteMode::Off {
                return Err(ConfigError::InvalidMode {
                    key,
                    message: format!(
                        "{} is not implemented; only off is accepted",
                        mode_name(mode)
                    ),
                });
            }
            entries.push(RouteEntry {
                method,
                path: route_path,
                wildcard,
                mode,
            });
        }
        Ok(Self { entries })
    }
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
        }
    }
}

impl std::error::Error for ConfigError {}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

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
        let wildcard = entries.iter().find(|entry| entry.path == "/api/*").unwrap();
        assert!(wildcard.wildcard);
        assert_eq!(wildcard.method, None);
        let ready = entries.iter().find(|entry| entry.path == "/ready").unwrap();
        assert_eq!(ready.method, None);
    }

    #[test]
    fn unsupported_modes_fail() {
        for mode in ["shadow", "canary", "on"] {
            let file = TempRoutes::new(&format!("[routes]\n\"/api/*\" = \"{mode}\"\n"));
            let error = Routes::from_file(std::path::Path::new(file.path())).unwrap_err();
            assert!(
                matches!(error, ConfigError::InvalidMode { .. }),
                "{mode} should fail"
            );
        }
    }

    #[test]
    fn unknown_mode_fails() {
        let file = TempRoutes::new("[routes]\n\"/api/*\" = \"sometimes\"\n");
        let error = Routes::from_file(std::path::Path::new(file.path())).unwrap_err();
        assert!(matches!(error, ConfigError::InvalidMode { .. }));
    }

    #[test]
    fn unknown_route_key_fails() {
        for key in [
            "", "api", "GET api", "get /api", "GET ", "/api?x=1", "/api/**", "/api/*/x",
        ] {
            let file = TempRoutes::new(&format!("[routes]\n\"{key}\" = \"off\"\n"));
            let error = Routes::from_file(std::path::Path::new(file.path())).unwrap_err();
            assert!(
                matches!(error, ConfigError::UnknownRoute { .. }),
                "{key:?} should fail"
            );
        }
    }

    #[test]
    fn missing_routes_file_fails() {
        let path = std::env::temp_dir().join("rakazo-edge-routes-that-do-not-exist.toml");
        let error = Routes::from_file(&path).unwrap_err();
        assert!(matches!(error, ConfigError::ReadRoutes { .. }));
    }

    #[test]
    fn invalid_toml_and_unknown_top_level_keys_fail() {
        let invalid = TempRoutes::new("[routes\n");
        assert!(matches!(
            Routes::from_file(std::path::Path::new(invalid.path())),
            Err(ConfigError::ParseRoutes { .. })
        ));
        let unknown = TempRoutes::new("[other]\n\"/api/*\" = \"off\"\n");
        assert!(matches!(
            Routes::from_file(std::path::Path::new(unknown.path())),
            Err(ConfigError::ParseRoutes { .. })
        ));
    }

    #[test]
    fn empty_routes_file_is_valid() {
        let file = TempRoutes::new("");
        let routes = Routes::from_file(std::path::Path::new(file.path())).unwrap();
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
