use std::collections::HashMap;

use rakazo_api_health::config::{
    AUTH_SIDECAR_TOKEN_ENV, Config, DATABASE_URL_ENV, DB_POOL_MAX_ENV, DEFAULT_MAX_UPLOAD_SIZE_MB,
    DEFAULT_WEB_ORIGIN, INTERNAL_URL_ENV, LISTEN_ENV, MAX_UPLOAD_SIZE_MB_ENV,
    NOTIFICATIONS_TOKEN_ENV, SECURITY_EVENTS_TOKEN_ENV, WEB_ORIGIN_ENV, WebOrigin,
};

const SECRET: &str = "synthetic-secret-password";
const SIDECAR_TOKEN: &str = "synthetic-auth-sidecar-token-0123456789";

fn values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

fn valid() -> HashMap<String, String> {
    values(&[
        (LISTEN_ENV, "127.0.0.1:3110"),
        (
            DATABASE_URL_ENV,
            "postgres://synthetic:synthetic@127.0.0.1:55432/synthetic",
        ),
        (INTERNAL_URL_ENV, "http://api:3100"),
        (DB_POOL_MAX_ENV, "2"),
    ])
}

#[test]
fn valid_config_parses() {
    let config = Config::from_values(&valid()).unwrap();
    assert_eq!(config.listen.to_string(), "127.0.0.1:3110");
    assert_eq!(config.db_pool_max, 2);
    assert_eq!(
        config.internal_health_url().as_str(),
        "http://api:3100/internal/health"
    );
}

#[test]
fn optional_values_take_their_defaults() {
    let config = Config::from_values(&values(&[
        (
            DATABASE_URL_ENV,
            "postgresql://synthetic:synthetic@127.0.0.1:55432/synthetic",
        ),
        (INTERNAL_URL_ENV, "http://api:3100/"),
    ]))
    .unwrap();
    assert_eq!(config.listen.to_string(), "127.0.0.1:3110");
    assert_eq!(config.db_pool_max, 2);
    assert_eq!(config.web_origin.configured(), DEFAULT_WEB_ORIGIN);
    assert_eq!(config.max_upload_size_bytes, 10 * 1024 * 1024);
    assert!(config.auth_sidecar_token.is_none());
    assert_eq!(
        config.internal_health_url().as_str(),
        "http://api:3100/internal/health"
    );
    assert_eq!(
        config.internal_session_url().as_str(),
        "http://api:3100/internal/auth/session"
    );
    assert_eq!(config.rpc_body_limit(), 16 * 1024 * 1024);
}

#[test]
fn notifications_token_is_optional_and_validated() {
    let mut enabled = valid();
    enabled.insert(
        NOTIFICATIONS_TOKEN_ENV.to_string(),
        "synthetic-notifications-token-0123456789".to_string(),
    );
    let config = Config::from_values(&enabled).unwrap();
    assert_eq!(
        config
            .notifications_token
            .as_ref()
            .map(|token| token.as_str()),
        Some("synthetic-notifications-token-0123456789")
    );
    assert_eq!(
        config.internal_roster_url().as_str(),
        "http://api:3100/internal/notifications/roster"
    );
    assert!(!format!("{config:?}").contains("synthetic-notifications-token"));
    assert!(format!("{config:?}").contains("NotificationsToken(<redacted>)"));

    let mut short = valid();
    short.insert(NOTIFICATIONS_TOKEN_ENV.to_string(), "short".to_string());
    assert!(Config::from_values(&short).is_err());
}

#[test]
fn bot_section_routes_require_both_tokens() {
    use rakazo_api_health::bot_sections::routes_configured;

    let neither = Config::from_values(&valid()).unwrap();
    let mut auth = valid();
    auth.insert(
        AUTH_SIDECAR_TOKEN_ENV.to_string(),
        SIDECAR_TOKEN.to_string(),
    );
    let only_auth = Config::from_values(&auth).unwrap();
    let mut notifications = valid();
    notifications.insert(
        NOTIFICATIONS_TOKEN_ENV.to_string(),
        "synthetic-notifications-token-0123456789".to_string(),
    );
    let only_notifications = Config::from_values(&notifications).unwrap();
    let mut both = auth.clone();
    both.insert(
        NOTIFICATIONS_TOKEN_ENV.to_string(),
        "synthetic-notifications-token-0123456789".to_string(),
    );
    let both = Config::from_values(&both).unwrap();

    assert!(!routes_configured(&neither));
    assert!(!routes_configured(&only_auth));
    assert!(!routes_configured(&only_notifications));
    assert!(routes_configured(&both));
}

#[test]
fn security_events_token_is_optional_and_validated() {
    let mut enabled = valid();
    enabled.insert(
        SECURITY_EVENTS_TOKEN_ENV.to_string(),
        "synthetic-security-events-token-0123456789".to_string(),
    );
    let config = Config::from_values(&enabled).unwrap();
    assert_eq!(
        config
            .security_events_token
            .as_ref()
            .map(|token| token.as_str()),
        Some("synthetic-security-events-token-0123456789")
    );
    assert_eq!(
        config.internal_security_events_url().as_str(),
        "http://api:3100/internal/security-events"
    );
    assert!(!format!("{config:?}").contains("synthetic-security-events-token"));
    assert!(format!("{config:?}").contains("SecurityEventsToken(<redacted>)"));

    let mut short = valid();
    short.insert(SECURITY_EVENTS_TOKEN_ENV.to_string(), "short".to_string());
    assert!(Config::from_values(&short).is_err());
}

#[test]
fn approval_rule_routes_require_the_auth_and_security_events_tokens() {
    use rakazo_api_health::approval_rules::routes_configured;

    let neither = Config::from_values(&valid()).unwrap();
    let mut auth = valid();
    auth.insert(
        AUTH_SIDECAR_TOKEN_ENV.to_string(),
        SIDECAR_TOKEN.to_string(),
    );
    let only_auth = Config::from_values(&auth).unwrap();
    let mut security = valid();
    security.insert(
        SECURITY_EVENTS_TOKEN_ENV.to_string(),
        "synthetic-security-events-token-0123456789".to_string(),
    );
    let only_security = Config::from_values(&security).unwrap();
    let mut both = auth.clone();
    both.insert(
        SECURITY_EVENTS_TOKEN_ENV.to_string(),
        "synthetic-security-events-token-0123456789".to_string(),
    );
    let both = Config::from_values(&both).unwrap();

    assert!(!routes_configured(&neither));
    assert!(!routes_configured(&only_auth));
    assert!(!routes_configured(&only_security));
    assert!(routes_configured(&both));
}

#[test]
fn auth_sidecar_configuration_is_optional_and_validated() {
    let mut enabled = valid();
    enabled.insert(
        AUTH_SIDECAR_TOKEN_ENV.to_string(),
        SIDECAR_TOKEN.to_string(),
    );
    enabled.insert(
        WEB_ORIGIN_ENV.to_string(),
        " https://app.example.test/ ".to_string(),
    );
    enabled.insert(MAX_UPLOAD_SIZE_MB_ENV.to_string(), "25".to_string());
    let config = Config::from_values(&enabled).unwrap();
    assert_eq!(
        config
            .auth_sidecar_token
            .as_ref()
            .map(|token| token.as_str()),
        Some(SIDECAR_TOKEN)
    );
    assert_eq!(config.web_origin.configured(), "https://app.example.test");
    assert_eq!(config.max_upload_size_bytes, 25 * 1024 * 1024);
    let encoded = (25u64 * 1024 * 1024).div_ceil(3) * 4 + 1024 * 1024;
    assert_eq!(config.rpc_body_limit(), encoded.max(16 * 1024 * 1024));

    let blank = values(&[(AUTH_SIDECAR_TOKEN_ENV, "   ")]);
    let mut input = valid();
    input.extend(blank);
    assert!(
        Config::from_values(&input)
            .unwrap()
            .auth_sidecar_token
            .is_none()
    );

    let thirty_one = "a".repeat(31);
    for token in ["short", thirty_one.as_str()] {
        let mut input = valid();
        input.insert(AUTH_SIDECAR_TOKEN_ENV.to_string(), token.to_string());
        let error = Config::from_values(&input)
            .err()
            .unwrap_or_else(|| panic!("token {token:?} should fail"));
        let text = error.to_string();
        assert!(text.contains("RAKAZO_AUTH_SIDECAR_TOKEN"), "{text}");
        assert!(!text.contains(token) || token.is_empty(), "{text}");
    }

    let mut input = valid();
    input.insert(AUTH_SIDECAR_TOKEN_ENV.to_string(), "a".repeat(32));
    assert!(Config::from_values(&input).is_ok());
}

#[test]
fn invalid_web_origin_or_upload_limit_fails_without_revealing_it() {
    for web_origin in [
        format!("not-a-url-{SECRET}"),
        "ftp://app.example.test".to_string(),
        "app.example.test".to_string(),
    ] {
        let mut input = valid();
        input.insert(WEB_ORIGIN_ENV.to_string(), web_origin);
        let error = Config::from_values(&input)
            .err()
            .unwrap_or_else(|| panic!("web origin should fail"));
        let text = error.to_string();
        assert!(text.contains("WEB_ORIGIN"), "{text}");
        assert!(!text.contains(SECRET), "{text}");
    }

    for upload in ["0", "-1", "two", "1.5", "4294967296"] {
        let mut input = valid();
        input.insert(MAX_UPLOAD_SIZE_MB_ENV.to_string(), upload.to_string());
        let error = Config::from_values(&input)
            .err()
            .unwrap_or_else(|| panic!("upload {upload:?} should fail"));
        assert!(
            error.to_string().contains("MAX_UPLOAD_SIZE_MB"),
            "{upload:?}: {error}"
        );
    }
}

#[test]
fn web_origin_normalizes_like_node() {
    let configured = WebOrigin::parse("https://APP.EXAMPLE.TEST:443/path/").unwrap();
    assert_eq!(configured.configured(), "https://APP.EXAMPLE.TEST:443/path");
    assert!(configured.accepts("https://app.example.test"));
    assert!(configured.accepts("https://APP.EXAMPLE.TEST:443"));
    assert!(!configured.accepts("https://www.example.test"));

    let loopback = WebOrigin::parse("http://localhost:5173").unwrap();
    assert!(loopback.accepts("http://127.0.0.1:5173"));
    assert!(loopback.accepts("http://[::1]:5173"));
    assert!(!loopback.accepts("http://localhost:19006"));
}

#[test]
fn default_upload_limit_uses_node_attachment_size() {
    assert_eq!(DEFAULT_MAX_UPLOAD_SIZE_MB, 10);
    let mut input = valid();
    input.insert(
        AUTH_SIDECAR_TOKEN_ENV.to_string(),
        SIDECAR_TOKEN.to_string(),
    );
    let config = Config::from_values(&input).unwrap();
    assert_eq!(config.max_upload_size_bytes, 10 * 1024 * 1024);
}

#[test]
fn invalid_listen_fails() {
    for listen in [
        "not-an-address",
        "127.0.0.1",
        "http://127.0.0.1:3110",
        "127.0.0.1:99999",
    ] {
        let mut input = valid();
        input.insert(LISTEN_ENV.to_string(), listen.to_string());
        let error = Config::from_values(&input)
            .err()
            .unwrap_or_else(|| panic!("{listen:?} should fail"));
        assert!(
            error.to_string().contains("RAKAZO_API_LISTEN"),
            "{listen:?}: {error}"
        );
    }
}

#[test]
fn invalid_database_url_fails_without_revealing_it() {
    for database_url in [
        format!("not-a-url-{SECRET}"),
        format!("mysql://synthetic:{SECRET}@127.0.0.1:3306/synthetic"),
        "postgres://".to_string(),
        format!("postgres://synthetic:{SECRET}@/synthetic"),
    ] {
        let mut input = valid();
        input.insert(DATABASE_URL_ENV.to_string(), database_url);
        let error = Config::from_values(&input)
            .err()
            .unwrap_or_else(|| panic!("database URL should fail"));
        let text = error.to_string();
        assert!(text.contains("DATABASE_URL"), "{text}");
        assert!(!text.contains(SECRET), "{text}");
    }
}

#[test]
fn invalid_internal_url_fails_without_revealing_it() {
    for internal_url in [
        format!("not-a-url-{SECRET}"),
        "ftp://api:3100".to_string(),
        "http://api:3100/internal".to_string(),
        format!("http://synthetic:{SECRET}@api:3100"),
    ] {
        let mut input = valid();
        input.insert(INTERNAL_URL_ENV.to_string(), internal_url);
        let error = Config::from_values(&input)
            .err()
            .unwrap_or_else(|| panic!("internal URL should fail"));
        let text = error.to_string();
        assert!(text.contains("RAKAZO_API_INTERNAL_URL"), "{text}");
        assert!(!text.contains(SECRET), "{text}");
    }
}

#[test]
fn invalid_pool_size_fails() {
    for pool in ["0", "-1", "two", "1.5", ""] {
        let mut input = valid();
        input.insert(DB_POOL_MAX_ENV.to_string(), pool.to_string());
        let error = Config::from_values(&input)
            .err()
            .unwrap_or_else(|| panic!("pool {pool:?} should fail"));
        assert!(
            error.to_string().contains("RAKAZO_API_DB_POOL_MAX"),
            "{pool:?}: {error}"
        );
    }
}

#[test]
fn missing_required_values_fail() {
    let mut without_database = valid();
    without_database.remove(DATABASE_URL_ENV);
    assert!(
        Config::from_values(&without_database)
            .err()
            .unwrap_or_else(|| panic!("database URL is required"))
            .to_string()
            .contains("DATABASE_URL")
    );

    let mut without_internal = valid();
    without_internal.remove(INTERNAL_URL_ENV);
    assert!(
        Config::from_values(&without_internal)
            .err()
            .unwrap_or_else(|| panic!("internal URL is required"))
            .to_string()
            .contains("RAKAZO_API_INTERNAL_URL")
    );
}

#[test]
fn debug_output_redacts_the_database_url() {
    let mut input = valid();
    input.insert(
        DATABASE_URL_ENV.to_string(),
        format!("postgres://synthetic:{SECRET}@127.0.0.1:55432/synthetic"),
    );
    let config = Config::from_values(&input).unwrap();
    let debug = format!("{config:?}");
    assert!(!debug.contains(SECRET), "{debug}");
    assert!(!debug.contains("synthetic@"), "{debug}");
}

#[test]
fn debug_output_redacts_the_auth_sidecar_token() {
    let mut input = valid();
    input.insert(
        AUTH_SIDECAR_TOKEN_ENV.to_string(),
        SIDECAR_TOKEN.to_string(),
    );
    let config = Config::from_values(&input).unwrap();
    let debug = format!("{config:?}");
    assert!(!debug.contains(SIDECAR_TOKEN), "{debug}");
    assert!(debug.contains("<redacted>"), "{debug}");
}
