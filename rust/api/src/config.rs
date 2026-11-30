//! Environment configuration for `rakazo-api-health`.
//!
//! Every value is validated before the listener binds. Error messages name the variable but never
//! include its value, because the database URL carries a password.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::str::FromStr;

use sqlx::postgres::PgConnectOptions;
use url::Url;

pub const LISTEN_ENV: &str = "RAKAZO_API_LISTEN";
pub const DATABASE_URL_ENV: &str = "DATABASE_URL";
pub const INTERNAL_URL_ENV: &str = "RAKAZO_API_INTERNAL_URL";
pub const DB_POOL_MAX_ENV: &str = "RAKAZO_API_DB_POOL_MAX";
pub const AUTH_SIDECAR_TOKEN_ENV: &str = "RAKAZO_AUTH_SIDECAR_TOKEN";
pub const NOTIFICATIONS_TOKEN_ENV: &str = "RAKAZO_NOTIFICATIONS_TOKEN";
pub const SECURITY_EVENTS_TOKEN_ENV: &str = "RAKAZO_SECURITY_EVENTS_TOKEN";
pub const AUTH_SIDECAR_PATH: &str = "/internal/auth/session";
pub const ROSTER_NOTIFICATIONS_PATH: &str = "/internal/notifications/roster";
pub const SECURITY_EVENTS_PATH: &str = "/internal/security-events";
pub const WEB_ORIGIN_ENV: &str = "WEB_ORIGIN";
pub const MAX_UPLOAD_SIZE_MB_ENV: &str = "MAX_UPLOAD_SIZE_MB";

pub const DEFAULT_LISTEN: &str = "127.0.0.1:3110";
pub const DEFAULT_DB_POOL_MAX: u32 = 2;
pub const DEFAULT_WEB_ORIGIN: &str = "http://127.0.0.1:5173";
pub const DEFAULT_MAX_UPLOAD_SIZE_MB: u64 = 10;

const MIN_RPC_REQUEST_BYTES: u64 = 16 * 1024 * 1024;
/// Node's `uploadSizeFromEnv` keeps the MiB value within a safe byte range.
const MAX_UPLOAD_SIZE_MB_CEILING: u64 = 4_294_967_295;
const MIB: u64 = 1024 * 1024;

const ENV_NAMES: [&str; 9] = [
    LISTEN_ENV,
    DATABASE_URL_ENV,
    INTERNAL_URL_ENV,
    DB_POOL_MAX_ENV,
    AUTH_SIDECAR_TOKEN_ENV,
    NOTIFICATIONS_TOKEN_ENV,
    SECURITY_EVENTS_TOKEN_ENV,
    WEB_ORIGIN_ENV,
    MAX_UPLOAD_SIZE_MB_ENV,
];

#[derive(Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub database_url: String,
    pub internal_url: Url,
    pub db_pool_max: u32,
    pub web_origin: WebOrigin,
    pub max_upload_size_bytes: u64,
    /// The dedicated auth sidecar credential. The presets route mounts only when this is set.
    pub auth_sidecar_token: Option<AuthSidecarToken>,
    /// The dedicated roster-notification credential. The bot-section routes signal only when set.
    pub notifications_token: Option<NotificationsToken>,
    /// The dedicated security-event credential. The approval-rule routes audit only when set.
    pub security_events_token: Option<SecurityEventsToken>,
}

/// A dedicated credential that never appears in `Debug` output or an error message.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthSidecarToken(String);

impl AuthSidecarToken {
    /// Node accepts a dedicated secret of at least 32 JavaScript string units. Use UTF-16 units
    /// here so a non-ASCII token is measured exactly as Node measures it.
    pub fn new(value: &str) -> Result<Self, ConfigError> {
        if value.encode_utf16().count() < 32 {
            return Err(ConfigError::ShortAuthSidecarToken);
        }
        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AuthSidecarToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AuthSidecarToken(<redacted>)")
    }
}

/// The dedicated roster-notification credential, never shown in `Debug` output or an error.
#[derive(Clone, PartialEq, Eq)]
pub struct NotificationsToken(String);

impl NotificationsToken {
    /// Node accepts a dedicated secret of at least 32 JavaScript string units.
    pub fn new(value: &str) -> Result<Self, ConfigError> {
        if value.encode_utf16().count() < 32 {
            return Err(ConfigError::ShortNotificationsToken);
        }
        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for NotificationsToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NotificationsToken(<redacted>)")
    }
}

/// The dedicated security-event credential, never shown in `Debug` output or an error.
#[derive(Clone, PartialEq, Eq)]
pub struct SecurityEventsToken(String);

impl SecurityEventsToken {
    /// Node accepts a dedicated secret of at least 32 JavaScript string units.
    pub fn new(value: &str) -> Result<Self, ConfigError> {
        if value.encode_utf16().count() < 32 {
            return Err(ConfigError::ShortSecurityEventsToken);
        }
        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecurityEventsToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecurityEventsToken(<redacted>)")
    }
}

/// The web client's configured origin and the variants Node trusts for a request's Origin header.
///
/// Node keeps the configured string, adds `new URL(origin).origin` (which drops a default port,
/// lowercases the host, and drops a path), and, for a loopback host, adds the same-scheme/port
/// `localhost`, `127.0.0.1`, and `[::1]` twins. Request headers are normalized the same way.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WebOrigin {
    configured: String,
    variants: Vec<String>,
}

impl WebOrigin {
    pub fn parse(value: &str) -> Result<Self, ConfigError> {
        let value = value.trim();
        let mut end = value.len();
        while end > 0 && value.as_bytes().get(end - 1) == Some(&b'/') {
            end -= 1;
        }
        let configured = &value[..end];
        let parsed = Url::parse(configured).map_err(|_| ConfigError::InvalidWebOrigin)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ConfigError::InvalidWebOrigin);
        }

        let mut variants = vec![configured.to_string(), normalized_origin(&parsed)];
        let host = parsed.host_str();
        if is_loopback_host(host) {
            for twin_host in ["localhost", "127.0.0.1"] {
                if host == Some(twin_host) {
                    continue;
                }
                let mut twin = parsed.clone();
                if twin.set_host(Some(twin_host)).is_ok() {
                    variants.push(normalized_origin(&twin));
                }
            }
        }
        if matches!(host, Some("localhost" | "127.0.0.1")) {
            let mut twin = parsed;
            if twin.set_ip_host(IpAddr::V6(Ipv6Addr::LOCALHOST)).is_ok() {
                variants.push(normalized_origin(&twin));
            }
        }

        let mut unique = Vec::with_capacity(variants.len());
        for variant in variants {
            if !unique.iter().any(|existing| existing == &variant) {
                unique.push(variant);
            }
        }
        Ok(Self {
            configured: configured.to_string(),
            variants: unique,
        })
    }

    /// The configured string, exactly as Node's `absoluteHttpOrigin` returns it.
    pub fn configured(&self) -> &str {
        &self.configured
    }

    /// Whether Node's trusted-origin check accepts this request Origin.
    pub fn accepts(&self, origin: &str) -> bool {
        if origin.starts_with("rakazo://") {
            return true;
        }
        if self.variants.iter().any(|variant| variant == origin) {
            return true;
        }
        let Ok(parsed) = Url::parse(origin) else {
            return false;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            return false;
        }
        let normalized = normalized_origin(&parsed);
        self.variants.iter().any(|variant| variant == &normalized)
    }
}

fn normalized_origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("localhost" | "127.0.0.1" | "::1" | "[::1]"))
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var_os(name))
    }

    fn from_lookup<F>(lookup: F) -> Result<Self, ConfigError>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let mut values = HashMap::new();
        for name in ENV_NAMES {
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
        let listen_value =
            optional(values, LISTEN_ENV).unwrap_or_else(|| DEFAULT_LISTEN.to_string());
        let listen = listen_value
            .parse::<SocketAddr>()
            .map_err(|_| ConfigError::InvalidListen)?;

        let database_url = required(values, DATABASE_URL_ENV)?;
        validate_database_url(&database_url)?;

        let internal_url = required(values, INTERNAL_URL_ENV)?;
        let internal_url = validate_internal_url(&internal_url)?;

        let db_pool_max = match values.get(DB_POOL_MAX_ENV) {
            None => DEFAULT_DB_POOL_MAX,
            Some(value) => match value.trim().parse::<u32>() {
                Ok(size) if size > 0 => size,
                _ => return Err(ConfigError::InvalidPoolMax),
            },
        };

        let web_origin = match optional(values, WEB_ORIGIN_ENV) {
            Some(value) => WebOrigin::parse(&value)?,
            None => WebOrigin::parse(DEFAULT_WEB_ORIGIN)?,
        };

        let max_upload_size_mb = match optional(values, MAX_UPLOAD_SIZE_MB_ENV) {
            None => DEFAULT_MAX_UPLOAD_SIZE_MB,
            Some(value) => {
                let valid = !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
                match value.parse::<u64>() {
                    Ok(size) if valid && size > 0 && size <= MAX_UPLOAD_SIZE_MB_CEILING => size,
                    _ => return Err(ConfigError::InvalidMaxUploadSize),
                }
            }
        };

        let auth_sidecar_token = optional(values, AUTH_SIDECAR_TOKEN_ENV)
            .map(|value| AuthSidecarToken::new(&value))
            .transpose()?;
        let notifications_token = optional(values, NOTIFICATIONS_TOKEN_ENV)
            .map(|value| NotificationsToken::new(&value))
            .transpose()?;
        let security_events_token = optional(values, SECURITY_EVENTS_TOKEN_ENV)
            .map(|value| SecurityEventsToken::new(&value))
            .transpose()?;

        Ok(Self {
            listen,
            database_url,
            internal_url,
            db_pool_max,
            web_origin,
            max_upload_size_bytes: max_upload_size_mb * MIB,
            auth_sidecar_token,
            notifications_token,
            security_events_token,
        })
    }

    /// The base URL of Node's private health endpoint.
    pub fn internal_health_url(&self) -> Url {
        let mut url = self.internal_url.clone();
        url.set_path("/internal/health");
        url.set_query(None);
        url.set_fragment(None);
        url
    }

    /// Node's private session verifier.
    pub fn internal_session_url(&self) -> Url {
        let mut url = self.internal_url.clone();
        url.set_path(AUTH_SIDECAR_PATH);
        url.set_query(None);
        url.set_fragment(None);
        url
    }

    /// Node's private roster-notification endpoint.
    pub fn internal_roster_url(&self) -> Url {
        let mut url = self.internal_url.clone();
        url.set_path(ROSTER_NOTIFICATIONS_PATH);
        url.set_query(None);
        url.set_fragment(None);
        url
    }

    /// Node's private security-event sink.
    pub fn internal_security_events_url(&self) -> Url {
        let mut url = self.internal_url.clone();
        url.set_path(SECURITY_EVENTS_PATH);
        url.set_query(None);
        url.set_fragment(None);
        url
    }

    /// Node's signed-in RPC body ceiling: at least 16 MiB, or the base64 expansion of the upload
    /// limit plus a MiB for the envelope.
    pub fn rpc_body_limit(&self) -> u64 {
        self.max_upload_size_bytes
            .div_ceil(3)
            .saturating_mul(4)
            .saturating_add(MIB)
            .max(MIN_RPC_REQUEST_BYTES)
    }

    /// The upload size Node names in its 413 message.
    pub fn max_upload_size_mib(&self) -> u64 {
        self.max_upload_size_bytes / MIB
    }
}

fn optional(values: &HashMap<String, String>, name: &str) -> Option<String> {
    values
        .get(name)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn required(values: &HashMap<String, String>, name: &str) -> Result<String, ConfigError> {
    optional(values, name).ok_or(match name {
        DATABASE_URL_ENV => ConfigError::MissingDatabaseUrl,
        INTERNAL_URL_ENV => ConfigError::MissingInternalUrl,
        _ => ConfigError::MissingDatabaseUrl,
    })
}

fn validate_database_url(value: &str) -> Result<(), ConfigError> {
    let parsed = Url::parse(value).map_err(|_| ConfigError::InvalidDatabaseUrl)?;
    if !matches!(parsed.scheme(), "postgres" | "postgresql") {
        return Err(ConfigError::InvalidDatabaseUrl);
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(ConfigError::InvalidDatabaseUrl);
    }
    PgConnectOptions::from_str(value).map_err(|_| ConfigError::InvalidDatabaseUrl)?;
    Ok(())
}

fn validate_internal_url(value: &str) -> Result<Url, ConfigError> {
    let parsed = Url::parse(value).map_err(|_| ConfigError::InvalidInternalUrl)?;
    let bare_path = parsed.path().is_empty() || parsed.path() == "/";
    let allowed = matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some_and(|host| !host.is_empty())
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && bare_path;
    if !allowed {
        return Err(ConfigError::InvalidInternalUrl);
    }
    Ok(parsed)
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("DATABASE_URL is required")]
    MissingDatabaseUrl,
    #[error("RAKAZO_API_INTERNAL_URL is required")]
    MissingInternalUrl,
    #[error("RAKAZO_API_LISTEN is not a socket address")]
    InvalidListen,
    #[error("DATABASE_URL is not a valid PostgreSQL connection URL")]
    InvalidDatabaseUrl,
    #[error(
        "RAKAZO_API_INTERNAL_URL must be an http(s) base URL without a path, query, fragment, or credentials"
    )]
    InvalidInternalUrl,
    #[error("RAKAZO_API_DB_POOL_MAX must be a positive whole number")]
    InvalidPoolMax,
    #[error("RAKAZO_AUTH_SIDECAR_TOKEN must be at least 32 characters")]
    ShortAuthSidecarToken,
    #[error("RAKAZO_NOTIFICATIONS_TOKEN must be at least 32 characters")]
    ShortNotificationsToken,
    #[error("RAKAZO_SECURITY_EVENTS_TOKEN must be at least 32 characters")]
    ShortSecurityEventsToken,
    #[error("WEB_ORIGIN must be an absolute http(s) URL")]
    InvalidWebOrigin,
    #[error(
        "MAX_UPLOAD_SIZE_MB must be a positive integer number of MiB within the safe byte range"
    )]
    InvalidMaxUploadSize,
    #[error("{0} must be valid Unicode")]
    NonUnicodeEnv(&'static str),
    #[error("the internal health HTTP client could not be built")]
    HttpClient,
    #[error("the auth sidecar HTTP client could not be built")]
    AuthHttpClient,
    #[error("the roster notification HTTP client could not be built")]
    RosterHttpClient,
    #[error("the security event HTTP client could not be built")]
    SecurityEventsHttpClient,
    #[error("the source-presets body could not be built")]
    PresetsBody,
}

impl fmt::Debug for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Config")
            .field("listen", &self.listen)
            .field("database_url", &"<redacted>")
            .field("internal_url", &self.internal_url)
            .field("db_pool_max", &self.db_pool_max)
            .field("web_origin", &self.web_origin)
            .field("max_upload_size_bytes", &self.max_upload_size_bytes)
            .field("auth_sidecar_token", &self.auth_sidecar_token)
            .field("notifications_token", &self.notifications_token)
            .field("security_events_token", &self.security_events_token)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, ConfigError, DATABASE_URL_ENV, LISTEN_ENV};

    #[test]
    fn non_unicode_environment_values_fail_without_panicking() {
        let bad = non_unicode_os();
        let error = Config::from_lookup(|name| {
            if name == DATABASE_URL_ENV || name == LISTEN_ENV {
                Some(bad.clone())
            } else {
                None
            }
        })
        .unwrap_err();
        assert!(matches!(error, ConfigError::NonUnicodeEnv(_)));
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
