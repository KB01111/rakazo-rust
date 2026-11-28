//! Real-PostgreSQL proof for the readiness probe.
//!
//! The real-server case runs only when `RAKAZO_API_TEST_DATABASE_URL` points at a disposable
//! database. The silent-server case is offline and always runs.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use rakazo_api_health::config::{Config, DATABASE_URL_ENV, INTERNAL_URL_ENV};
use rakazo_api_health::db::{DATABASE_CHECK_TIMEOUT, Database};

const CLOSED_INTERNAL: &str = "http://127.0.0.1:1";

fn config(database_url: &str) -> Config {
    Config::from_values(&HashMap::from([
        (DATABASE_URL_ENV.to_string(), database_url.to_string()),
        (INTERNAL_URL_ENV.to_string(), CLOSED_INTERNAL.to_string()),
    ]))
    .unwrap()
}

fn real_database_url() -> Option<String> {
    std::env::var("RAKAZO_API_TEST_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

#[tokio::test]
async fn probe_succeeds_against_real_postgres() {
    let Some(database_url) = real_database_url() else {
        eprintln!("skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable PostgreSQL database");
        return;
    };
    let database = Database::new(&config(&database_url)).unwrap();
    let probe = database.probe();
    assert!(probe.check().await);
    assert!(probe.check().await);
}

#[tokio::test]
async fn probe_fails_within_the_deadline_when_postgres_never_answers() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let accepted = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
        drop(stream);
    });

    let database = Database::new(&config(&format!(
        "postgres://synthetic:synthetic@{address}/synthetic"
    )))
    .unwrap();
    let started = Instant::now();
    assert!(!database.probe().check().await);
    assert!(
        started.elapsed() < DATABASE_CHECK_TIMEOUT + Duration::from_secs(2),
        "probe took {:?}",
        started.elapsed()
    );
    accepted.abort();
}

#[tokio::test]
async fn probe_reports_a_closed_port_as_unreachable() {
    let database = Database::new(&config(
        "postgres://synthetic:synthetic@127.0.0.1:1/synthetic",
    ))
    .unwrap();
    assert!(!database.probe().check().await);
}
