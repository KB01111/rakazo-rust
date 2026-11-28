//! Real-PostgreSQL proof for the availability write route.
//!
//! Runs only when `RAKAZO_API_TEST_DATABASE_URL` points at a disposable migrated database whose
//! runtime login matches the stored row-level-security bypass key. The pool holds one connection,
//! so the settings read after the route's transaction runs on the same backend. Two concurrent
//! placements prove the advisory name lock serializes an owner's writes.

use std::collections::HashMap;

use rakazo_api_health::availability_set::{
    AvailabilityKind, ItemPlacement, SetAvailabilityRequest,
};
use rakazo_api_health::config::{Config, DATABASE_URL_ENV, INTERNAL_URL_ENV};
use rakazo_api_health::db::Database;
use rakazo_api_health::rls::rls_bypass_key;
use sqlx::{Connection, PgPool, Row};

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

struct Fixture {
    user_id: String,
    organization_id: String,
    spaces: Vec<String>,
}

/// Seeds one owner, one organization, and the given spaces with memberships under the app's
/// system context. The key must be the one the migrations registered.
async fn seed(pool: &PgPool, bypass_key: &str, tag: &str, spaces: &[&str]) -> Fixture {
    let user_id = format!("set-test-{tag}-user");
    let organization_id = format!("set-test-{tag}-org");
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(
        r#"SELECT set_config('app.space_id', '', true),
                  set_config('app.user_id', '', true),
                  set_config('app.rls_bypass', 'on', true),
                  set_config('app.rls_bypass_key', $1, true),
                  set_config('app.vault_access_version', '1', true)"#,
    )
    .bind(bypass_key)
    .execute(&mut *transaction)
    .await
    .unwrap();
    // A failed earlier run may have left the fixture behind; deleting it also cascades its spaces
    // and items, so the seed is idempotent.
    sqlx::query(r#"DELETE FROM "organization" WHERE "id" = $1"#)
        .bind(&organization_id)
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query(r#"DELETE FROM "user" WHERE "id" = $1"#)
        .bind(&user_id)
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO "user" ("id", "name", "email", "emailVerified", "createdAt", "updatedAt")
           VALUES ($1, $1, $2, true, now(), now())"#,
    )
    .bind(&user_id)
    .bind(format!("{user_id}@rakazo.test"))
    .execute(&mut *transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "organization" ("id", "name", "slug", "createdAt")
           VALUES ($1, $1, $1, now())"#,
    )
    .bind(&organization_id)
    .execute(&mut *transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "member" ("id", "organizationId", "userId", "role", "createdAt")
           VALUES ($1, $2, $3, 'owner', now())"#,
    )
    .bind(format!("{user_id}-member"))
    .bind(&organization_id)
    .bind(&user_id)
    .execute(&mut *transaction)
    .await
    .unwrap();
    for (index, space_id) in spaces.iter().enumerate() {
        sqlx::query(
            r#"INSERT INTO "spaces" ("id", "organizationId", "name", "isDefault", "createdAt")
               VALUES ($1, $2, $1, $3, now())"#,
        )
        .bind(*space_id)
        .bind(&organization_id)
        .bind(index == 0)
        .execute(&mut *transaction)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO "space_members" ("id", "spaceId", "organizationId", "userId", "role", "createdAt")
               VALUES ($1, $2, $3, $4, 'owner', now())"#,
        )
        .bind(format!("{space_id}-member"))
        .bind(*space_id)
        .bind(&organization_id)
        .bind(&user_id)
        .execute(&mut *transaction)
        .await
        .unwrap();
    }
    transaction.commit().await.unwrap();
    Fixture {
        user_id,
        organization_id,
        spaces: spaces.iter().map(|space| space.to_string()).collect(),
    }
}

async fn seed_skill(
    pool: &PgPool,
    bypass_key: &str,
    fixture: &Fixture,
    id: &str,
    name: &str,
    space: &str,
) {
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(
        r#"SELECT set_config('app.space_id', '', true),
                  set_config('app.user_id', '', true),
                  set_config('app.rls_bypass', 'on', true),
                  set_config('app.rls_bypass_key', $1, true),
                  set_config('app.vault_access_version', '1', true)"#,
    )
    .bind(bypass_key)
    .execute(&mut *transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "agent_skills"
             ("id", "spaceId", "userId", "name", "description", "content", "source", "allSpaces", "createdAt", "updatedAt")
           VALUES ($1, $2, $3, $4, 'Synthetic', 'Synthetic', 'user', false, now(), now())"#,
    )
    .bind(id)
    .bind(space)
    .bind(&fixture.user_id)
    .bind(name)
    .execute(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
}

async fn cleanup(pool: &PgPool, bypass_key: &str, fixture: &Fixture) {
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(
        r#"SELECT set_config('app.rls_bypass', 'on', true),
                  set_config('app.rls_bypass_key', $1, true)"#,
    )
    .bind(bypass_key)
    .execute(&mut *transaction)
    .await
    .unwrap();
    sqlx::query(r#"DELETE FROM "organization" WHERE "id" = $1"#)
        .bind(&fixture.organization_id)
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query(r#"DELETE FROM "user" WHERE "id" = $1"#)
        .bind(&fixture.user_id)
        .execute(&mut *transaction)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
}

fn request(
    fixture: &Fixture,
    id: &str,
    kind: AvailabilityKind,
    space: &str,
    target: &[String],
) -> SetAvailabilityRequest {
    SetAvailabilityRequest {
        user_id: fixture.user_id.clone(),
        space_id: space.to_string(),
        kind,
        id: id.to_string(),
        all_spaces: false,
        space_ids: target.to_vec(),
    }
}

#[tokio::test]
async fn a_reused_pool_connection_keeps_no_settings_after_a_write() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let bypass_key = rls_bypass_key(&database_url);
    let config = config(&database_url);
    let database = Database::new(&config).unwrap();
    let pool = database.pool();
    let fixture = seed(
        &pool,
        &bypass_key,
        "leak",
        &["leak-space-a", "leak-space-b"],
    )
    .await;
    seed_skill(
        &pool,
        &bypass_key,
        &fixture,
        "leak-skill",
        "Leak Skill",
        &fixture.spaces[0],
    )
    .await;

    let before: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool)
        .await
        .unwrap();
    let placement = ItemPlacement::from_pool(pool.clone(), bypass_key.clone());
    let result = placement
        .apply(request(
            &fixture,
            "leak-skill",
            AvailabilityKind::Skill,
            &fixture.spaces[0],
            &fixture.spaces,
        ))
        .await
        .unwrap();
    assert_eq!(result.space_ids, fixture.spaces);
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

    cleanup(&pool, &bypass_key, &fixture).await;
}

async fn seed_install(pool: &PgPool, bypass_key: &str, fixture: &Fixture, id: &str, space: &str) {
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(
        r#"SELECT set_config('app.space_id', '', true),
                  set_config('app.user_id', '', true),
                  set_config('app.rls_bypass', 'on', true),
                  set_config('app.rls_bypass_key', $1, true),
                  set_config('app.vault_access_version', '1', true)"#,
    )
    .bind(bypass_key)
    .execute(&mut *transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "capability_installs"
             ("id", "spaceId", "userId", "kind", "name", "source", "allSpaces", "createdAt")
           VALUES ($1, $2, $3, 'plugin', 'Lock Install', 'synthetic', false, now())"#,
    )
    .bind(id)
    .bind(space)
    .bind(&fixture.user_id)
    .execute(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
}

/// Holds `scope:<user>` on its own connection, then proves the route waits for the same advisory
/// lock before it completes. The holder is released after the timeout.
async fn prove_blocked_on_lock(
    database_url: &str,
    scope: &str,
    placement: &ItemPlacement,
    request: SetAvailabilityRequest,
) {
    let mut holder = sqlx::PgConnection::connect(database_url).await.unwrap();
    let mut holder_transaction = holder.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("{scope}:{}", request.user_id))
        .execute(&mut *holder_transaction)
        .await
        .unwrap();

    let mut pending = Box::pin(placement.apply(request));
    let blocked = tokio::select! {
        result = &mut pending => Some(result),
        _ = tokio::time::sleep(std::time::Duration::from_millis(300)) => None,
    };
    assert!(blocked.is_none(), "{scope} lock was not taken");
    holder_transaction.commit().await.unwrap();
    let result = pending.await;
    assert!(
        result.is_ok(),
        "{scope} lock holder release failed: {result:?}"
    );
}

#[tokio::test]
async fn the_route_takes_node_advisory_locks_for_skills_and_installs() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let bypass_key = rls_bypass_key(&database_url);
    let config = config(&database_url);
    let database = Database::new(&config).unwrap();
    let pool = database.pool();
    let fixture = seed(&pool, &bypass_key, "lock", &["lock-space-a"]).await;
    seed_skill(
        &pool,
        &bypass_key,
        &fixture,
        "lock-skill",
        "Lock Skill",
        &fixture.spaces[0],
    )
    .await;
    seed_install(
        &pool,
        &bypass_key,
        &fixture,
        "lock-install",
        &fixture.spaces[0],
    )
    .await;

    let placement = ItemPlacement::from_pool(pool.clone(), bypass_key.clone());
    prove_blocked_on_lock(
        &database_url,
        "names:skill",
        &placement,
        request(
            &fixture,
            "lock-skill",
            AvailabilityKind::Skill,
            &fixture.spaces[0],
            &fixture.spaces,
        ),
    )
    .await;
    prove_blocked_on_lock(
        &database_url,
        "plugin",
        &placement,
        request(
            &fixture,
            "lock-install",
            AvailabilityKind::Install,
            &fixture.spaces[0],
            &fixture.spaces,
        ),
    )
    .await;

    cleanup(&pool, &bypass_key, &fixture).await;
}
