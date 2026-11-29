//! Real-PostgreSQL proof for the availability batch write route.
//!
//! Runs only when `RAKAZO_API_TEST_DATABASE_URL` points at a disposable migrated database whose
//! runtime login matches the stored row-level-security bypass key. The pool holds one connection,
//! so the settings read after the route's transaction runs on the same backend. The rollback case
//! places an install and then conflicts a later skill, proving the whole batch is one transaction.

use std::collections::HashMap;
use std::time::Duration;

use rakazo_api_health::availability::AvailabilityKind;
use rakazo_api_health::availability_choose::{ChoicePlacement, ChooseRequest, ChosenItem};
use rakazo_api_health::availability_place::SetError;
use rakazo_api_health::config::{Config, DATABASE_URL_ENV, INTERNAL_URL_ENV};
use rakazo_api_health::db::Database;
use rakazo_api_health::rls::rls_bypass_key;
use serde_json::{Map, Value, json};
use sqlx::{Connection, PgConnection, PgPool, Row};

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

const SET_SYSTEM: &str = r#"SELECT set_config('app.space_id', '', true),
       set_config('app.user_id', '', true),
       set_config('app.rls_bypass', 'on', true),
       set_config('app.rls_bypass_key', $1, true),
       set_config('app.vault_access_version', '1', true)"#;

struct Fixture {
    user_id: String,
    organization_id: String,
    spaces: Vec<String>,
}

async fn seed(pool: &PgPool, bypass_key: &str, tag: &str, spaces: &[&str]) -> Fixture {
    let user_id = format!("choose-test-{tag}-user");
    let organization_id = format!("choose-test-{tag}-org");
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(SET_SYSTEM)
        .bind(bypass_key)
        .execute(&mut *transaction)
        .await
        .unwrap();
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

async fn system_transaction<'a>(
    pool: &'a PgPool,
    bypass_key: &str,
) -> sqlx::Transaction<'a, sqlx::Postgres> {
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(SET_SYSTEM)
        .bind(bypass_key)
        .execute(&mut *transaction)
        .await
        .unwrap();
    transaction
}

async fn seed_skill(
    pool: &PgPool,
    bypass_key: &str,
    fixture: &Fixture,
    id: &str,
    name: &str,
    space: &str,
) {
    let mut transaction = system_transaction(pool, bypass_key).await;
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

async fn seed_install(
    pool: &PgPool,
    bypass_key: &str,
    fixture: &Fixture,
    id: &str,
    space: &str,
    secret_id: &str,
) {
    let mut transaction = system_transaction(pool, bypass_key).await;
    sqlx::query(
        r#"INSERT INTO "secrets" ("id", "userId", "spaceId", "kind", "ciphertext", "createdAt")
           VALUES ($1, $2, $3, 'mcp', 'synthetic-ciphertext', now())"#,
    )
    .bind(secret_id)
    .bind(&fixture.user_id)
    .bind(space)
    .execute(&mut *transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "capability_installs"
             ("id", "spaceId", "userId", "kind", "name", "source", "secretId", "allSpaces", "createdAt")
           VALUES ($1, $2, $3, 'plugin', 'Synthetic Plugin', 'synthetic', $4, false, now())"#,
    )
    .bind(id)
    .bind(space)
    .bind(&fixture.user_id)
    .bind(secret_id)
    .execute(&mut *transaction)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "agent_skills"
             ("id", "spaceId", "userId", "name", "description", "content", "source", "installId", "allSpaces", "createdAt", "updatedAt")
           VALUES ($1, $2, $3, 'Synthetic Child', 'Synthetic', 'Synthetic', 'plugin', $4, false, now(), now())"#,
    )
    .bind(format!("{id}-child"))
    .bind(space)
    .bind(&fixture.user_id)
    .bind(id)
    .execute(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
}

fn text_rows(rows: Vec<sqlx::postgres::PgRow>, columns: &[&str]) -> Value {
    Value::Array(
        rows.iter()
            .map(|row| {
                let mut object = Map::new();
                for column in columns {
                    let value: Option<String> = row.try_get(*column).unwrap();
                    object.insert((*column).to_string(), json!(value));
                }
                Value::Object(object)
            })
            .collect(),
    )
}

async fn snapshot(pool: &PgPool, bypass_key: &str, user_id: &str) -> Value {
    let mut transaction = system_transaction(pool, bypass_key).await;
    let skills = sqlx::query(
        r#"SELECT "id", "spaceId", "allSpaces"::text AS all_spaces,
                  "installId"::text AS install_id,
                  to_char("updatedAt", 'YYYY-MM-DD HH24:MI:SS.US') AS updated
           FROM "agent_skills" WHERE "userId" = $1 ORDER BY "id""#,
    )
    .bind(user_id)
    .fetch_all(&mut *transaction)
    .await
    .unwrap();
    let installs = sqlx::query(
        r#"SELECT "id", "spaceId", "allSpaces"::text AS all_spaces,
                  "secretId"::text AS secret_id
           FROM "capability_installs" WHERE "userId" = $1 ORDER BY "id""#,
    )
    .bind(user_id)
    .fetch_all(&mut *transaction)
    .await
    .unwrap();
    let skill_spaces = sqlx::query(
        r#"SELECT "skillId", "spaceId" FROM "agent_skill_spaces"
           WHERE "userId" = $1 ORDER BY "skillId", "spaceId""#,
    )
    .bind(user_id)
    .fetch_all(&mut *transaction)
    .await
    .unwrap();
    let install_spaces = sqlx::query(
        r#"SELECT "installId", "spaceId" FROM "capability_install_spaces"
           WHERE "userId" = $1 ORDER BY "installId", "spaceId""#,
    )
    .bind(user_id)
    .fetch_all(&mut *transaction)
    .await
    .unwrap();
    let secrets = sqlx::query(
        r#"SELECT "id", "spaceId"::text AS space_id FROM "secrets"
           WHERE "userId" = $1 ORDER BY "id""#,
    )
    .bind(user_id)
    .fetch_all(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    json!({
        "skills": text_rows(skills, &["id", "spaceId", "all_spaces", "install_id", "updated"]),
        "installs": text_rows(installs, &["id", "spaceId", "all_spaces", "secret_id"]),
        "skillSpaces": text_rows(skill_spaces, &["skillId", "spaceId"]),
        "installSpaces": text_rows(install_spaces, &["installId", "spaceId"]),
        "secrets": text_rows(secrets, &["id", "space_id"]),
    })
}

async fn cleanup(pool: &PgPool, bypass_key: &str, fixture: &Fixture) {
    let mut transaction = system_transaction(pool, bypass_key).await;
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

fn choose(fixture: &Fixture, target: &str, items: &[(&str, AvailabilityKind)]) -> ChooseRequest {
    ChooseRequest {
        user_id: fixture.user_id.clone(),
        space_id: target.to_string(),
        actor_space_id: fixture.spaces[0].clone(),
        items: items
            .iter()
            .map(|(id, kind)| ChosenItem {
                kind: *kind,
                id: id.to_string(),
            })
            .collect(),
    }
}

#[tokio::test]
async fn a_reused_pool_connection_keeps_no_settings_after_a_batch_write() {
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
    let fixture = seed(&pool, &bypass_key, "leak", &["leak-a", "leak-b"]).await;
    seed_skill(
        &pool,
        &bypass_key,
        &fixture,
        "leak-skill",
        "Leak Skill",
        "leak-a",
    )
    .await;

    let before: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool)
        .await
        .unwrap();
    let choice = ChoicePlacement::from_pool(pool.clone(), bypass_key.clone());
    choice
        .apply(choose(
            &fixture,
            "leak-b",
            &[("leak-skill", AvailabilityKind::Skill)],
        ))
        .await
        .unwrap();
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
    for column in ["bypass", "key", "space_id", "user_id", "version"] {
        let value: Option<String> = row.try_get(column).unwrap();
        let value = value.unwrap_or_default();
        assert!(
            value.is_empty(),
            "{column} leaked past the transaction: {value:?}"
        );
    }

    let state = snapshot(&pool, &bypass_key, &fixture.user_id).await;
    assert_eq!(state["skills"][0]["spaceId"], json!("leak-a"));
    assert_eq!(state["skills"][0]["all_spaces"], json!("false"));
    assert_eq!(state["skillSpaces"][0]["spaceId"], json!("leak-b"));
    cleanup(&pool, &bypass_key, &fixture).await;
}

#[tokio::test]
async fn a_later_conflict_rolls_back_every_placed_item() {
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
        "rollback",
        &["rollback-a", "rollback-b", "rollback-c"],
    )
    .await;
    seed_install(
        &pool,
        &bypass_key,
        &fixture,
        "rollback-install",
        "rollback-a",
        "rollback-secret",
    )
    .await;
    seed_skill(
        &pool,
        &bypass_key,
        &fixture,
        "rollback-skill-a",
        "Rollback Duo",
        "rollback-a",
    )
    .await;
    seed_skill(
        &pool,
        &bypass_key,
        &fixture,
        "rollback-skill-b",
        "Rollback Duo",
        "rollback-b",
    )
    .await;

    let before = snapshot(&pool, &bypass_key, &fixture.user_id).await;
    let choice = ChoicePlacement::from_pool(pool.clone(), bypass_key.clone());
    let result = choice
        .apply(choose(
            &fixture,
            "rollback-c",
            &[
                ("rollback-install", AvailabilityKind::Install),
                ("rollback-skill-a", AvailabilityKind::Skill),
                ("rollback-skill-b", AvailabilityKind::Skill),
            ],
        ))
        .await;
    assert!(
        matches!(result, Err(SetError::SkillNameTaken)),
        "expected the name conflict, got {result:?}"
    );
    let after = snapshot(&pool, &bypass_key, &fixture.user_id).await;
    assert_eq!(after, before, "the failed batch changed a row");

    // The same batch without the conflicting duplicate places the install and skill in both
    // spaces and moves the install's secret to the account scope.
    choice
        .apply(choose(
            &fixture,
            "rollback-c",
            &[
                ("rollback-install", AvailabilityKind::Install),
                ("rollback-skill-a", AvailabilityKind::Skill),
            ],
        ))
        .await
        .unwrap();
    let placed = snapshot(&pool, &bypass_key, &fixture.user_id).await;
    let install = &placed["installs"][0];
    assert_eq!(install["spaceId"], json!("rollback-a"));
    assert_eq!(install["all_spaces"], json!("false"));
    assert!(
        placed["installSpaces"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["spaceId"] == json!("rollback-c")),
        "the install did not gain the target space: {placed}"
    );
    let moved = placed["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!("rollback-skill-a"))
        .unwrap();
    assert_eq!(moved["spaceId"], json!("rollback-a"));
    assert!(
        placed["skillSpaces"].as_array().unwrap().iter().any(|row| {
            row["skillId"] == json!("rollback-skill-a") && row["spaceId"] == json!("rollback-c")
        }),
        "the skill did not gain the target space: {placed}"
    );
    assert_eq!(
        placed["secrets"][0]["space_id"],
        Value::Null,
        "a multi-space install's secret must be account-scoped"
    );

    cleanup(&pool, &bypass_key, &fixture).await;
}

#[tokio::test]
async fn choose_takes_the_plugin_lock_before_placing_items() {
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
    let fixture = seed(&pool, &bypass_key, "lock", &["lock-a", "lock-b"]).await;
    seed_skill(
        &pool,
        &bypass_key,
        &fixture,
        "lock-skill",
        "Lock Skill",
        "lock-a",
    )
    .await;

    // A plugin-parts writer holds the owner's plugin lock. The batch must wait on it before it
    // reads or places anything, exactly as Node's chooseForSpace now does.
    let mut holder = PgConnection::connect(&database_url).await.unwrap();
    let mut holder_transaction = holder.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("plugin:{}", fixture.user_id))
        .execute(&mut *holder_transaction)
        .await
        .unwrap();

    let choice = ChoicePlacement::from_pool(pool.clone(), bypass_key.clone());
    let request = choose(
        &fixture,
        "lock-b",
        &[("lock-skill", AvailabilityKind::Skill)],
    );
    let mut choosing = Box::pin(choice.apply(request));

    // The only external lock this transaction can wait on is the plugin lock the holder owns.
    let blocked = tokio::time::timeout(Duration::from_millis(500), &mut choosing).await;
    assert!(
        blocked.is_err(),
        "chooseForSpace completed while the plugin lock was held"
    );

    holder_transaction.rollback().await.unwrap();
    choosing.await.unwrap();

    let placed = snapshot(&pool, &bypass_key, &fixture.user_id).await;
    assert!(
        placed["skillSpaces"].as_array().unwrap().iter().any(|row| {
            row["skillId"] == json!("lock-skill") && row["spaceId"] == json!("lock-b")
        }),
        "the skill did not gain the target space after the lock was released: {placed}"
    );
    cleanup(&pool, &bypass_key, &fixture).await;
}
