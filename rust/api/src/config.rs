//! Environment configuration for `rakazo-api-health`.
//!
//! Every value is validated before the listener binds. Error messages name the variable but never
//! include its value, because the database URL carries a password.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::net::SocketAddr;
use std::str::FromStr;

use sqlx::postgres::PgConnectOptions;
use url::Url;

pub const LISTEN_ENV: &str = "RAKAZO_API_LISTEN";
pub const DATABASE_URL_ENV: &str = "DATABASE_URL";
pub const INTERNAL_URL_ENV: &str = "RAKAZO_API_INTERNAL_URL";
pub const DB_POOL_MAX_ENV: &str = "RAKAZO_API_DB_POOL_MAX";

pub const DEFAULT_LISTEN: &str = "127.0.0.1:3110";
pub const DEFAULT_DB_POOL_MAX: u32 = 2;

const ENV_NAMES: [&str; 4] = [
    LISTEN_ENV,
    DATABASE_URL_ENV,
    INTERNAL_URL_ENV,
    DB_POOL_MAX_ENV,
];

#[derive(Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub database_url: String,
    pub internal_url: Url,
    pub db_pool_max: u32,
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

        Ok(Self {
            listen,
            database_url,
            internal_url,
            db_pool_max,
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
    #[error("{0} must be valid Unicode")]
    NonUnicodeEnv(&'static str),
    #[error("the internal health HTTP client could not be built")]
    HttpClient,
}

impl fmt::Debug for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Config")
            .field("listen", &self.listen)
            .field("database_url", &"<redacted>")
            .field("internal_url", &self.internal_url)
            .field("db_pool_max", &self.db_pool_max)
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
