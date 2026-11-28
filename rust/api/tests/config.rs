use std::collections::HashMap;

use rakazo_api_health::config::{
    Config, DATABASE_URL_ENV, DB_POOL_MAX_ENV, INTERNAL_URL_ENV, LISTEN_ENV,
};

const SECRET: &str = "synthetic-secret-password";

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
    assert_eq!(
        config.internal_health_url().as_str(),
        "http://api:3100/internal/health"
    );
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
