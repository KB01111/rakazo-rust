//! Real-PostgreSQL proof for the bot-section store.
//!
//! Runs only when `RAKAZO_API_TEST_DATABASE_URL` points at a disposable migrated database. The
//! cases prove that a reused pool connection keeps no `app.*` setting, that `create` and a real
//! rename wait on Node's Space advisory lock, and that `remove` locks the section row, counts what
//! it releases, and deletes it.

use std::collections::HashMap;
use std::time::Duration;

use rakazo_api_health::bot_sections::{
    BotSection, CreateSectionRequest, RemoveSectionRequest, SectionError, SectionStore,
    UpdateSectionRequest,
};
use rakazo_api_health::config::{Config, DATABASE_URL_ENV, DB_POOL_MAX_ENV, INTERNAL_URL_ENV};
use rakazo_api_health::db::Database;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Postgres, Transaction};

const CLOSED_INTERNAL: &str = "http://127.0.0.1:1";
const WAIT: Duration = Duration::from_millis(400);
const DEADLINE: Duration = Duration::from_secs(10);

fn real_database_url() -> Option<String> {
    std::env::var("RAKAZO_API_TEST_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn config(database_url: &str, pool_max: u32) -> Config {
    Config::from_values(&HashMap::from([
        (DATABASE_URL_ENV.to_string(), database_url.to_string()),
        (INTERNAL_URL_ENV.to_string(), CLOSED_INTERNAL.to_string()),
        (DB_POOL_MAX_ENV.to_string(), pool_max.to_string()),
    ]))
    .unwrap()
}

fn stamp(label: &str) -> String {
    format!(
        "sections-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos())
    )
}

/// A synthetic user, organization, Space, membership, one bot, one chat group, and two sections.
struct Fixture {
    stamp: String,
    user_id: String,
    organization_id: String,
    space_id: String,
    bot_id: String,
    group_id: String,
    first_section: String,
    second_section: String,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let stamp = stamp(label);
        Self {
            user_id: format!("{stamp}-user"),
            organization_id: format!("{stamp}-org"),
            space_id: format!("{stamp}-space"),
            bot_id: format!("{stamp}-bot"),
            group_id: format!("{stamp}-group"),
            first_section: format!("{stamp}-first"),
            second_section: format!("{stamp}-second"),
            stamp,
        }
    }

    /// Seeds as the tenant, so the bots row-level-security policy is satisfied without a bypass.
    async fn seed(&self, pool: &PgPool) {
        let mut transaction = pool.begin().await.unwrap();
        sqlx::query(
            r#"SELECT set_config('app.space_id', $1, true),
                      set_config('app.user_id', $2, true),
                      set_config('app.rls_bypass', 'off', true),
                      set_config('app.rls_bypass_key', '', true),
                      set_config('app.vault_access_version', '1', true)"#,
        )
        .bind(&self.space_id)
        .bind(&self.user_id)
        .execute(&mut *transaction)
        .await
        .unwrap();
        seed_rows(&mut transaction, self).await;
        transaction.commit().await.unwrap();
    }

    async fn cleanup(&self, pool: &PgPool) {
        sqlx::query(r#"DELETE FROM "organization" WHERE "id" = $1"#)
            .bind(&self.organization_id)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(r#"DELETE FROM "user" WHERE "id" = $1"#)
            .bind(&self.user_id)
            .execute(pool)
            .await
            .unwrap();
    }
}

async fn seed_rows(transaction: &mut Transaction<'_, Postgres>, fixture: &Fixture) {
    sqlx::query(
        r#"INSERT INTO "user" ("id", "name", "email", "emailVerified", "createdAt", "updatedAt")
           VALUES ($1, $1, $1 || '@rakazo.test', true, now(), now())"#,
    )
    .bind(&fixture.user_id)
    .execute(&mut **transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "organization" ("id", "name", "slug", "createdAt")
           VALUES ($1, $1, $1, now())"#,
    )
    .bind(&fixture.organization_id)
    .execute(&mut **transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "member" ("id", "organizationId", "userId", "role", "createdAt")
           VALUES ($1, $2, $3, 'owner', now())"#,
    )
    .bind(format!("{}-member", fixture.stamp))
    .bind(&fixture.organization_id)
    .bind(&fixture.user_id)
    .execute(&mut **transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "spaces" ("id", "organizationId", "name", "isDefault", "createdByUserId", "createdAt")
           VALUES ($1, $2, $1, true, $3, now())"#,
    )
    .bind(&fixture.space_id)
    .bind(&fixture.organization_id)
    .bind(&fixture.user_id)
    .execute(&mut **transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "space_members" ("id", "spaceId", "organizationId", "userId", "role", "createdAt")
           VALUES ($1, $2, $3, $4, 'owner', now())"#,
    )
    .bind(format!("{}-space-member", fixture.stamp))
    .bind(&fixture.space_id)
    .bind(&fixture.organization_id)
    .bind(&fixture.user_id)
    .execute(&mut **transaction)
    .await
    .unwrap();
    for (id, name, position) in [
        (&fixture.first_section, "First", 0),
        (&fixture.second_section, "Second", 1),
    ] {
        sqlx::query(
            r#"INSERT INTO "bot_sections" ("id", "spaceId", "userId", "name", "position", "createdAt", "updatedAt")
               VALUES ($1, $2, $3, $4, $5, now(), now())"#,
        )
        .bind(id)
        .bind(&fixture.space_id)
        .bind(&fixture.user_id)
        .bind(name)
        .bind(position)
        .execute(&mut **transaction)
        .await
        .unwrap();
    }
    sqlx::query(
        r#"INSERT INTO "bots" ("id", "spaceId", "userId", "name", "color", "sectionId", "createdAt", "updatedAt")
           VALUES ($1, $2, $3, 'Synthetic Bot', '#000000', $4, now(), now())"#,
    )
    .bind(&fixture.bot_id)
    .bind(&fixture.space_id)
    .bind(&fixture.user_id)
    .bind(&fixture.first_section)
    .execute(&mut **transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "chat_groups" ("id", "spaceId", "userId", "name", "sectionId", "createdAt", "updatedAt")
           VALUES ($1, $2, $3, 'Synthetic Group', $4, now(), now())"#,
    )
    .bind(&fixture.group_id)
    .bind(&fixture.space_id)
    .bind(&fixture.user_id)
    .bind(&fixture.first_section)
    .execute(&mut **transaction)
    .await
    .unwrap();
}

async fn holder(database_url: &str) -> PgPool {
    PgPoolOptions::new()
        .max_connections(1)
        .connect(database_url)
        .await
        .unwrap()
}

async fn current_section(pool: &PgPool, space_id: &str, table: &str, id: &str) -> Option<String> {
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(
        r#"SELECT set_config('app.space_id', $1, true),
                  set_config('app.user_id', '', true),
                  set_config('app.rls_bypass', 'off', true),
                  set_config('app.rls_bypass_key', '', true),
                  set_config('app.vault_access_version', '1', true)"#,
    )
    .bind(space_id)
    .execute(&mut *transaction)
    .await
    .unwrap();
    let value = sqlx::query_scalar(&format!(
        r#"SELECT "sectionId" FROM "{table}" WHERE "id" = $1"#
    ))
    .bind(id)
    .fetch_one(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    value
}

#[tokio::test]
async fn a_reused_pool_connection_keeps_no_tenant_settings() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let config = config(&database_url, 1);
    let database = Database::new(&config).unwrap();
    let pool = database.pool();
    let fixture = Fixture::new("settings");
    fixture.seed(&pool).await;

    let before: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool)
        .await
        .unwrap();
    let store = SectionStore::from_pool(pool.clone());
    let rows = store
        .list(&fixture.space_id, &fixture.user_id)
        .await
        .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
        ["First", "Second"]
    );
    // A refused write also opened the transaction and set the context before rolling back.
    let missing = store
        .create(CreateSectionRequest {
            user_id: fixture.user_id.clone(),
            space_id: fixture.space_id.clone(),
            bot_id: Some(format!("{}-missing", fixture.stamp)),
            group_id: None,
            name: "Missing".to_string(),
        })
        .await;
    assert!(matches!(missing, Err(SectionError::NotFound)));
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
    use sqlx::Row;
    for column in ["bypass", "key", "space_id", "user_id", "version"] {
        let value: Option<String> = row.try_get(column).unwrap();
        let value = value.unwrap_or_default();
        assert!(
            value.is_empty(),
            "{column} leaked past the transaction: {value:?}"
        );
    }

    fixture.cleanup(&pool).await;
}

#[tokio::test]
async fn create_and_a_real_rename_wait_on_the_space_lock() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let config = config(&database_url, 2);
    let database = Database::new(&config).unwrap();
    let pool = database.pool();
    let fixture = Fixture::new("space-lock");
    fixture.seed(&pool).await;
    let store = SectionStore::from_pool(pool.clone());

    let lock = holder(&database_url).await;
    let mut held = lock.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&fixture.space_id)
        .execute(&mut *held)
        .await
        .unwrap();

    let create_store = store.clone();
    let create_request = CreateSectionRequest {
        user_id: fixture.user_id.clone(),
        space_id: fixture.space_id.clone(),
        bot_id: Some(fixture.bot_id.clone()),
        group_id: None,
        name: "Waited".to_string(),
    };
    let mut create = tokio::spawn(async move { create_store.create(create_request).await });
    assert!(
        tokio::time::timeout(WAIT, &mut create).await.is_err(),
        "create did not wait on the Space advisory lock"
    );
    held.rollback().await.unwrap();

    let created = tokio::time::timeout(DEADLINE, create)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(created.id.starts_with('c'));
    assert_eq!(created.name, "Waited");
    assert_eq!(created.position, 2);
    assert_eq!(
        current_section(&pool, &fixture.space_id, "bots", &fixture.bot_id).await,
        Some(created.id.clone())
    );

    let mut held = lock.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&fixture.space_id)
        .execute(&mut *held)
        .await
        .unwrap();
    let update_store = store.clone();
    let update_request = UpdateSectionRequest {
        user_id: fixture.user_id.clone(),
        space_id: fixture.space_id.clone(),
        section_id: fixture.second_section.clone(),
        name: "Renamed".to_string(),
        name_repaired: false,
    };
    let mut update = tokio::spawn(async move { update_store.update(update_request).await });
    assert!(
        tokio::time::timeout(WAIT, &mut update).await.is_err(),
        "rename did not wait on the Space advisory lock"
    );
    held.rollback().await.unwrap();

    let renamed = tokio::time::timeout(DEADLINE, update)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(renamed.name, "Renamed");
    assert_eq!(renamed.id, fixture.second_section);

    // A same-name rename returns without taking the lock, as Node's does.
    let same_name = store
        .update(UpdateSectionRequest {
            user_id: fixture.user_id.clone(),
            space_id: fixture.space_id.clone(),
            section_id: fixture.second_section.clone(),
            name: "Renamed".to_string(),
            name_repaired: false,
        })
        .await
        .unwrap();
    assert_eq!(same_name.name, "Renamed");

    fixture.cleanup(&pool).await;
}

#[tokio::test]
async fn remove_waits_on_the_row_lock_and_releases_rows() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let config = config(&database_url, 2);
    let database = Database::new(&config).unwrap();
    let pool = database.pool();
    let fixture = Fixture::new("row-lock");
    fixture.seed(&pool).await;
    let store = SectionStore::from_pool(pool.clone());

    let lock = holder(&database_url).await;
    let mut held = lock.begin().await.unwrap();
    sqlx::query(r#"SELECT "id" FROM "bot_sections" WHERE "id" = $1 FOR UPDATE"#)
        .bind(&fixture.first_section)
        .execute(&mut *held)
        .await
        .unwrap();

    let remove_store = store.clone();
    let remove_request = RemoveSectionRequest {
        user_id: fixture.user_id.clone(),
        space_id: fixture.space_id.clone(),
        section_id: fixture.first_section.clone(),
    };
    let mut remove = tokio::spawn(async move { remove_store.remove_section(remove_request).await });
    assert!(
        tokio::time::timeout(WAIT, &mut remove).await.is_err(),
        "remove did not wait on the section row lock"
    );
    held.rollback().await.unwrap();

    let removed = tokio::time::timeout(DEADLINE, remove)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(removed.id, fixture.first_section);
    assert_eq!(removed.released_bots, 1);
    assert_eq!(removed.released_groups, 1);
    assert_eq!(
        current_section(&pool, &fixture.space_id, "bots", &fixture.bot_id).await,
        None
    );
    assert_eq!(
        current_section(&pool, &fixture.space_id, "chat_groups", &fixture.group_id).await,
        None
    );
    let remaining: i64 =
        sqlx::query_scalar(r#"SELECT COUNT(*) FROM "bot_sections" WHERE "id" = $1"#)
            .bind(&fixture.first_section)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, 0);

    fixture.cleanup(&pool).await;
}

/// The list order is `position` then `createdAt`, even when a later insert has a lower position.
#[tokio::test]
async fn list_orders_by_position_then_created_at() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let config = config(&database_url, 1);
    let database = Database::new(&config).unwrap();
    let pool = database.pool();
    let fixture = Fixture::new("order");
    fixture.seed(&pool).await;
    sqlx::query(r#"UPDATE "bot_sections" SET "position" = 1 WHERE "id" = $1"#)
        .bind(&fixture.first_section)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(r#"UPDATE "bot_sections" SET "position" = 0 WHERE "id" = $1"#)
        .bind(&fixture.second_section)
        .execute(&pool)
        .await
        .unwrap();
    let store = SectionStore::from_pool(pool.clone());
    let rows: Vec<BotSection> = store
        .list(&fixture.space_id, &fixture.user_id)
        .await
        .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
        ["Second", "First"]
    );
    fixture.cleanup(&pool).await;
}
