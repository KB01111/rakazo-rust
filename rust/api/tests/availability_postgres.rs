//! Real-PostgreSQL proof that the availability read keeps every `app.*` setting transaction-local.
//!
//! Runs only when `RAKAZO_API_TEST_DATABASE_URL` points at a disposable migrated database. The
//! pool holds one connection, so the settings read after the route's transaction runs on the same
//! backend the route used.

use std::collections::HashMap;

use rakazo_api_health::availability::OwnedItems;
use rakazo_api_health::config::{Config, DATABASE_URL_ENV, INTERNAL_URL_ENV};
use rakazo_api_health::db::Database;
use rakazo_api_health::rls::rls_bypass_key;
use sqlx::Row;

const CLOSED_INTERNAL: &str = "http://127.0.0.1:1";

fn real_database_url() -> Option<String> {
    std::env::var("RAKAZO_API_TEST_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn config(database_url: &str) -> Config {
    Config::from_values(&HashMap::from([
        (DATABASE_URL_ENV.to_string(), database_url.to_string()),
        (INTERNAL_URL_ENV.to_string(), CLOSED_INTERNAL.to_string()),
    ]))
    .unwrap()
}

#[tokio::test]
async fn a_reused_pool_connection_keeps_no_system_settings() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let config = config(&database_url);
    let database = Database::new(&config).unwrap();
    let pool = database.pool();
    let items = OwnedItems::from_pool(pool.clone(), rls_bypass_key(&database_url));

    let before: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool)
        .await
        .unwrap();
    // A user with no rows still opens the transaction, sets the context, runs all six queries,
    // and commits.
    let rows = items.rows("synthetic-user-with-no-items").await.unwrap();
    assert!(rows.is_empty());

    let after: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(before, after, "the pool did not reuse its one connection");

    let row = sqlx::query(
        r#"SELECT current_setting('app.rls_bypass', true) AS bypass,
                  current_setting('app.rls_bypass_key', true) AS key,
                  current_setting('app.space_id', true) AS space_id,
                  current_setting('app.user_id', true) AS user_id,
                  current_setting('app.vault_access_version', true) AS version"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // A transaction-local set_config leaves the setting at its reset value, which is an empty
    // string for a GUC that existed only in that transaction. None of them may keep the bypass.
    for column in ["bypass", "key", "space_id", "user_id", "version"] {
        let value: Option<String> = row.try_get(column).unwrap();
        let value = value.unwrap_or_default();
        assert!(
            value.is_empty(),
            "{column} leaked past the transaction: {value:?}"
        );
    }
}
