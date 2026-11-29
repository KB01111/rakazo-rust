//! Real-PostgreSQL proof for the approval-rule store.
//!
//! Runs only when `RAKAZO_API_TEST_DATABASE_URL` points at a disposable migrated database. The
//! cases prove that a reused pool connection keeps no `app.*` setting, that both copies resolve
//! through the explicit scope and the `confirmations` override, that a save replaces the other
//! effect or spelling and reuses the exact row, that a missing membership is the generic error,
//! and that writes wait on Node's membership and per-match locks.

use std::collections::HashMap;
use std::time::Duration;

use rakazo_api_health::approval_rules::{
    ApprovalRuleStore, RemoveRuleRequest, RuleError, SetRuleRequest, SettingsScope,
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
        "rules-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos())
    )
}

/// A synthetic owner with two Spaces, another user with their own Space, and no rules.
struct Fixture {
    stamp: String,
    user_id: String,
    other_user_id: String,
    organization_id: String,
    other_organization_id: String,
    space_id: String,
    second_space_id: String,
    other_space_id: String,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let stamp = stamp(label);
        Self {
            user_id: format!("{stamp}-user"),
            other_user_id: format!("{stamp}-other"),
            organization_id: format!("{stamp}-org"),
            other_organization_id: format!("{stamp}-other-org"),
            space_id: format!("{stamp}-space"),
            second_space_id: format!("{stamp}-space-2"),
            other_space_id: format!("{stamp}-other-space"),
            stamp,
        }
    }

    async fn seed(&self, pool: &PgPool) {
        for (user_id, organization_id) in [
            (&self.user_id, &self.organization_id),
            (&self.other_user_id, &self.other_organization_id),
        ] {
            sqlx::query(
                r#"INSERT INTO "user" ("id", "name", "email", "emailVerified", "createdAt", "updatedAt")
                   VALUES ($1, $1, $1 || '@rakazo.test', true, now(), now())"#,
            )
            .bind(user_id)
            .execute(pool)
            .await
            .unwrap();
            sqlx::query(
                r#"INSERT INTO "organization" ("id", "name", "slug", "createdAt")
                   VALUES ($1, $1, $1, now())"#,
            )
            .bind(organization_id)
            .execute(pool)
            .await
            .unwrap();
            sqlx::query(
                r#"INSERT INTO "member" ("id", "organizationId", "userId", "role", "createdAt")
                   VALUES ($1, $2, $3, 'owner', now())"#,
            )
            .bind(format!("{organization_id}-member"))
            .bind(organization_id)
            .bind(user_id)
            .execute(pool)
            .await
            .unwrap();
        }
        for (index, (space_id, organization_id, user_id)) in [
            (&self.space_id, &self.organization_id, &self.user_id),
            (&self.second_space_id, &self.organization_id, &self.user_id),
            (
                &self.other_space_id,
                &self.other_organization_id,
                &self.other_user_id,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            sqlx::query(
                r#"INSERT INTO "spaces" ("id", "organizationId", "name", "isDefault", "createdByUserId", "createdAt")
                   VALUES ($1, $2, $1, $3, $4, now())"#,
            )
            .bind(space_id)
            .bind(organization_id)
            .bind(index == 0)
            .bind(user_id)
            .execute(pool)
            .await
            .unwrap();
            sqlx::query(
                r#"INSERT INTO "space_members" ("id", "spaceId", "organizationId", "userId", "role", "createdAt")
                   VALUES ($1, $2, $3, $4, 'owner', now())"#,
            )
            .bind(format!("{space_id}-member"))
            .bind(space_id)
            .bind(organization_id)
            .bind(user_id)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    /// Sets the tenant context for one user and Space for the rest of the transaction.
    async fn tenant(transaction: &mut Transaction<'_, Postgres>, space_id: &str, user_id: &str) {
        sqlx::query(
            r#"SELECT set_config('app.space_id', $1, true),
                      set_config('app.user_id', $2, true),
                      set_config('app.rls_bypass', 'off', true),
                      set_config('app.rls_bypass_key', '', true),
                      set_config('app.vault_access_version', '1', true)"#,
        )
        .bind(space_id)
        .bind(user_id)
        .execute(&mut **transaction)
        .await
        .unwrap();
    }

    /// Adds the Space's confirmations override, as Node's `setSpaceSettingOverride` does.
    async fn enable_confirmations_copy(&self, pool: &PgPool) {
        let mut transaction = pool.begin().await.unwrap();
        Self::tenant(&mut transaction, &self.second_space_id, &self.user_id).await;
        sqlx::query(
            r#"INSERT INTO "space_setting_overrides" ("spaceId", "userId", "setting")
               VALUES ($1, $2, 'confirmations')"#,
        )
        .bind(&self.second_space_id)
        .bind(&self.user_id)
        .execute(&mut *transaction)
        .await
        .unwrap();
        transaction.commit().await.unwrap();
    }

    /// Seeds one rule directly so the store's replacement rules can be observed.
    async fn seed_rule(&self, pool: &PgPool, rule: SeedRule<'_>) {
        let mut transaction = pool.begin().await.unwrap();
        Self::tenant(&mut transaction, rule.space_id, rule.user_id).await;
        if rule.account {
            sqlx::query(
                r#"INSERT INTO "user_action_approval_rules"
                       ("id", "userId", "effect", "matchKind", "matchValue", "createdAt")
                   VALUES ($1, $2, $3, $4, $5, '2026-01-01T00:00:00.000Z'::timestamp)"#,
            )
            .bind(rule.id)
            .bind(rule.user_id)
            .bind(rule.effect)
            .bind(rule.match_kind)
            .bind(rule.match_value)
            .execute(&mut *transaction)
            .await
            .unwrap();
        } else {
            sqlx::query(
                r#"INSERT INTO "action_approval_rules"
                       ("id", "spaceId", "createdByUserId", "effect", "matchKind", "matchValue", "createdAt")
                   VALUES ($1, $2, $3, $4, $5, $6, '2026-01-01T00:00:00.000Z'::timestamp)"#,
            )
            .bind(rule.id)
            .bind(rule.space_id)
            .bind(rule.user_id)
            .bind(rule.effect)
            .bind(rule.match_kind)
            .bind(rule.match_value)
            .execute(&mut *transaction)
            .await
            .unwrap();
        }
        transaction.commit().await.unwrap();
    }

    async fn rule_count(&self, pool: &PgPool, space_id: &str, user_id: &str, account: bool) -> i64 {
        let mut transaction = pool.begin().await.unwrap();
        Self::tenant(&mut transaction, space_id, user_id).await;
        let count = if account {
            sqlx::query_scalar(
                r#"SELECT count(*) FROM "user_action_approval_rules" WHERE "userId" = $1"#,
            )
            .bind(user_id)
            .fetch_one(&mut *transaction)
            .await
            .unwrap()
        } else {
            sqlx::query_scalar(
                r#"SELECT count(*) FROM "action_approval_rules"
                   WHERE "spaceId" = $1 AND "createdByUserId" = $2"#,
            )
            .bind(space_id)
            .bind(user_id)
            .fetch_one(&mut *transaction)
            .await
            .unwrap()
        };
        transaction.commit().await.unwrap();
        count
    }

    async fn cleanup(&self, pool: &PgPool) {
        for organization_id in [&self.organization_id, &self.other_organization_id] {
            sqlx::query(r#"DELETE FROM "organization" WHERE "id" = $1"#)
                .bind(organization_id)
                .execute(pool)
                .await
                .unwrap();
        }
        for user_id in [&self.user_id, &self.other_user_id] {
            sqlx::query(r#"DELETE FROM "user" WHERE "id" = $1"#)
                .bind(user_id)
                .execute(pool)
                .await
                .unwrap();
        }
    }
}

/// One seeded rule, with the owner columns the copy needs.
struct SeedRule<'a> {
    id: &'a str,
    space_id: &'a str,
    user_id: &'a str,
    effect: &'a str,
    match_kind: &'a str,
    match_value: &'a str,
    account: bool,
}

fn set_request(
    fixture: &Fixture,
    space_id: &str,
    scope: Option<SettingsScope>,
    effect: &'static str,
    match_kind: &'static str,
    match_value: &str,
) -> SetRuleRequest {
    SetRuleRequest {
        user_id: fixture.user_id.clone(),
        space_id: space_id.to_string(),
        scope,
        effect,
        match_kind,
        match_value: match_value.to_string(),
    }
}

async fn holder(database_url: &str) -> PgPool {
    PgPoolOptions::new()
        .max_connections(1)
        .connect(database_url)
        .await
        .unwrap()
}

#[tokio::test]
async fn both_copies_resolve_and_saves_replace_their_match() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let config = config(&database_url, 2);
    let database = Database::new(&config).unwrap();
    let pool = database.pool();
    let fixture = Fixture::new("copies");
    fixture.seed(&pool).await;
    let store = ApprovalRuleStore::from_pool(pool.clone());

    // No override yet: the account copy. One save is one account row.
    let account = store
        .set(set_request(
            &fixture,
            &fixture.space_id,
            None,
            "deny",
            "tool",
            "Bash",
        ))
        .await
        .unwrap();
    assert_eq!(account.effect, "deny");
    assert_eq!(account.match_kind, "tool");
    assert_eq!(account.match_value, "Bash");
    assert_eq!(account.created_at.len(), 24);
    assert_eq!(
        fixture
            .rule_count(&pool, &fixture.space_id, &fixture.user_id, true)
            .await,
        1
    );
    assert_eq!(
        fixture
            .rule_count(&pool, &fixture.space_id, &fixture.user_id, false)
            .await,
        0
    );

    // The override switches the implicit scope to the Space's copy; an explicit scope still wins.
    fixture.enable_confirmations_copy(&pool).await;
    assert!(
        store
            .list(&fixture.second_space_id, &fixture.user_id, None)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .list(
                &fixture.second_space_id,
                &fixture.user_id,
                Some(SettingsScope::Account)
            )
            .await
            .unwrap()
            .len(),
        1
    );

    let space = store
        .set(set_request(
            &fixture,
            &fixture.second_space_id,
            None,
            "deny",
            "tool",
            "Bash",
        ))
        .await
        .unwrap();
    assert_eq!(
        fixture
            .rule_count(&pool, &fixture.second_space_id, &fixture.user_id, false)
            .await,
        1
    );

    // A different effect on the same match replaces the row, spelling ignored.
    let replaced = store
        .set(set_request(
            &fixture,
            &fixture.second_space_id,
            None,
            "always_allow",
            "tool",
            "BASH",
        ))
        .await
        .unwrap();
    assert_ne!(replaced.id, space.id);
    assert_eq!(replaced.effect, "always_allow");
    assert_eq!(replaced.match_value, "BASH");
    assert_eq!(
        fixture
            .rule_count(&pool, &fixture.second_space_id, &fixture.user_id, false)
            .await,
        1
    );
    let listed = store
        .list(&fixture.second_space_id, &fixture.user_id, None)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, replaced.id);

    // Saving the exact row again returns it with its original `createdAt`.
    let again = store
        .set(set_request(
            &fixture,
            &fixture.second_space_id,
            Some(SettingsScope::Space),
            "always_allow",
            "tool",
            "BASH",
        ))
        .await
        .unwrap();
    assert_eq!(again.id, replaced.id);
    assert_eq!(again.created_at, replaced.created_at);

    // Another user's rule on the same match is never visible or touched.
    fixture
        .seed_rule(
            &pool,
            SeedRule {
                id: &format!("{}-other-rule", fixture.stamp),
                space_id: &fixture.other_space_id,
                user_id: &fixture.other_user_id,
                effect: "always_allow",
                match_kind: "tool",
                match_value: "bash",
                account: true,
            },
        )
        .await;

    // Another creator's rule in the same Space, on the same match, must survive both the
    // replacement above and a remove attempt by the actor. Dropping `createdByUserId` from the
    // load or the remove would remove it.
    let other_creator_rule = format!("{}-other-creator-rule", fixture.stamp);
    fixture
        .seed_rule(
            &pool,
            SeedRule {
                id: &other_creator_rule,
                space_id: &fixture.second_space_id,
                user_id: &fixture.other_user_id,
                effect: "always_allow",
                match_kind: "tool",
                match_value: "BASH",
                account: false,
            },
        )
        .await;
    store
        .set(set_request(
            &fixture,
            &fixture.second_space_id,
            None,
            "deny",
            "tool",
            "bash",
        ))
        .await
        .unwrap();
    let current = store
        .list(&fixture.second_space_id, &fixture.user_id, None)
        .await
        .unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].effect, "deny");
    assert_eq!(current[0].match_value, "bash");
    assert_eq!(
        fixture
            .rule_count(&pool, &fixture.other_space_id, &fixture.other_user_id, true)
            .await,
        1
    );
    assert_eq!(
        fixture
            .rule_count(
                &pool,
                &fixture.second_space_id,
                &fixture.other_user_id,
                false
            )
            .await,
        1,
        "the save removed another creator's Space rule"
    );

    // Removing another creator's rule by id is a no-op for the actor's Space copy.
    store
        .remove(RemoveRuleRequest {
            user_id: fixture.user_id.clone(),
            space_id: fixture.second_space_id.clone(),
            scope: None,
            id: other_creator_rule.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        fixture
            .rule_count(
                &pool,
                &fixture.second_space_id,
                &fixture.other_user_id,
                false
            )
            .await,
        1,
        "the remove deleted another creator's Space rule"
    );
    assert_eq!(
        fixture
            .rule_count(&pool, &fixture.second_space_id, &fixture.user_id, false)
            .await,
        1
    );

    // A missing membership is the generic internal error, not a row-level refusal.
    let missing = store
        .set(set_request(
            &fixture,
            &fixture.other_space_id,
            None,
            "deny",
            "tool",
            "Bash",
        ))
        .await;
    assert!(matches!(missing, Err(RuleError::Internal)));

    // Removing a missing rule is fine; removing the real one clears only this copy.
    store
        .remove(RemoveRuleRequest {
            user_id: fixture.user_id.clone(),
            space_id: fixture.second_space_id.clone(),
            scope: None,
            id: format!("{}-missing", fixture.stamp),
        })
        .await
        .unwrap();
    store
        .remove(RemoveRuleRequest {
            user_id: fixture.user_id.clone(),
            space_id: fixture.second_space_id.clone(),
            scope: None,
            id: current[0].id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        fixture
            .rule_count(&pool, &fixture.second_space_id, &fixture.user_id, false)
            .await,
        0
    );
    assert_eq!(
        fixture
            .rule_count(
                &pool,
                &fixture.second_space_id,
                &fixture.other_user_id,
                false
            )
            .await,
        1,
        "the actor's own removal deleted another creator's Space rule"
    );
    assert_eq!(
        fixture
            .rule_count(&pool, &fixture.space_id, &fixture.user_id, true)
            .await,
        1
    );

    fixture.cleanup(&pool).await;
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
    let store = ApprovalRuleStore::from_pool(pool.clone());
    let rules = store
        .list(&fixture.space_id, &fixture.user_id, None)
        .await
        .unwrap();
    assert!(rules.is_empty());
    // A refused write also opened the transaction and set the context before rolling back.
    let missing = store
        .set(set_request(
            &fixture,
            &fixture.other_space_id,
            None,
            "deny",
            "tool",
            "Bash",
        ))
        .await;
    assert!(matches!(missing, Err(RuleError::Internal)));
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
async fn set_waits_on_the_membership_row_lock() {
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
    let store = ApprovalRuleStore::from_pool(pool.clone());

    let lock = holder(&database_url).await;
    let mut held = lock.begin().await.unwrap();
    sqlx::query(
        r#"SELECT 1 FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2 FOR UPDATE"#,
    )
    .bind(&fixture.space_id)
    .bind(&fixture.user_id)
    .execute(&mut *held)
    .await
    .unwrap();

    let waiting_store = store.clone();
    let request = set_request(&fixture, &fixture.space_id, None, "deny", "tool", "Bash");
    let mut save = tokio::spawn(async move { waiting_store.set(request).await });
    assert!(
        tokio::time::timeout(WAIT, &mut save).await.is_err(),
        "set did not wait on the membership row lock"
    );
    held.rollback().await.unwrap();

    let saved = tokio::time::timeout(DEADLINE, save)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(saved.match_value, "Bash");
    fixture.cleanup(&pool).await;
}

#[tokio::test]
async fn saves_of_different_effects_serialize_on_the_match_lock() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let config = config(&database_url, 3);
    let database = Database::new(&config).unwrap();
    let pool = database.pool();
    let fixture = Fixture::new("match-lock");
    fixture.seed(&pool).await;
    let store = ApprovalRuleStore::from_pool(pool.clone());

    let lock = holder(&database_url).await;
    let mut held = lock.begin().await.unwrap();
    let key = format!("approval-rule:account:{}:tool:bash", fixture.user_id);
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&key)
        .execute(&mut *held)
        .await
        .unwrap();

    let deny_store = store.clone();
    let allow_store = store.clone();
    let deny = set_request(&fixture, &fixture.space_id, None, "deny", "tool", "bash");
    let allow = set_request(
        &fixture,
        &fixture.space_id,
        None,
        "always_allow",
        "tool",
        "bash",
    );
    let mut deny = tokio::spawn(async move { deny_store.set(deny).await });
    assert!(
        tokio::time::timeout(WAIT, &mut deny).await.is_err(),
        "the first save did not wait on the per-match lock"
    );
    let mut allow = tokio::spawn(async move { allow_store.set(allow).await });
    assert!(
        tokio::time::timeout(WAIT, &mut allow).await.is_err(),
        "the second save did not queue behind the per-match lock"
    );
    held.rollback().await.unwrap();

    let first = tokio::time::timeout(DEADLINE, deny)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let second = tokio::time::timeout(DEADLINE, allow)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_ne!(first.id, second.id);

    // Both saves ran; the later one replaced the earlier, so one rule remains for the match.
    assert_eq!(
        fixture
            .rule_count(&pool, &fixture.space_id, &fixture.user_id, true)
            .await,
        1
    );
    let listed = store
        .list(&fixture.space_id, &fixture.user_id, None)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert!(matches!(listed[0].effect.as_str(), "deny" | "always_allow"));

    fixture.cleanup(&pool).await;
}
