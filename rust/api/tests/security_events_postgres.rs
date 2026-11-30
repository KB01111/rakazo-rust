//! Real-PostgreSQL proof that a failed audit sidecar never undoes an approval-rule write.
//!
//! Runs only when `RAKAZO_API_TEST_DATABASE_URL` points at a disposable migrated database. The
//! route saves through the real store, the security-event client points at a closed port, and the
//! request must still answer Node's success with the rule committed and no audit rows. The positive
//! row shape is proven against Node's own recorder in `apps/api/scripts/approval-rules-parity`, and
//! end to end in the edge topology.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::response::Response;
use rakazo_api_health::approval_rules::{
    APPROVAL_RULES_SET_PATH, ApprovalRuleStore, ApprovalRulesState, router,
};
use rakazo_api_health::auth::AuthClient;
use rakazo_api_health::config::{
    AUTH_SIDECAR_TOKEN_ENV, Config, DATABASE_URL_ENV, INTERNAL_URL_ENV, SECURITY_EVENTS_TOKEN_ENV,
    WEB_ORIGIN_ENV,
};
use rakazo_api_health::security_events::{SecurityEventLog, SecurityEventsClient};
use sqlx::PgPool;
use tokio::sync::Mutex;
use url::Url;

const TOKEN: &str = "synthetic-auth-sidecar-token-0123456789";
const SECURITY_TOKEN: &str = "synthetic-security-events-token-0123456789";
const WEB_ORIGIN: &str = "https://app.example.test";

fn real_database_url() -> Option<String> {
    std::env::var("RAKAZO_API_TEST_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn stamp() -> String {
    format!(
        "security-events-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos())
    )
}

#[derive(Clone)]
struct StubState {
    actor: String,
    seen: Arc<Mutex<usize>>,
}

async fn stub(State(state): State<StubState>) -> Response {
    *state.seen.lock().await += 1;
    Response::new(Body::from(state.actor.clone()))
}

async fn start_stub(user_id: &str, space_id: &str) -> (String, Arc<Mutex<usize>>) {
    let seen = Arc::new(Mutex::new(0));
    let actor = format!(
        r#"{{"actor":{{"userId":"{user_id}","spaceId":"{space_id}","email":"owner@example.test","isDeploymentOwner":false}},"sessionId":"session-1"}}"#
    );
    let app = Router::new().fallback(stub).with_state(StubState {
        actor,
        seen: Arc::clone(&seen),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{address}"), seen)
}

async fn seed(pool: &PgPool, stamp: &str) -> (String, String, String) {
    let user_id = format!("{stamp}-user");
    let organization_id = format!("{stamp}-org");
    let space_id = format!("{stamp}-space");
    sqlx::query(
        r#"INSERT INTO "user" ("id", "name", "email", "emailVerified", "createdAt", "updatedAt")
           VALUES ($1, $1, $2, true, now(), now())"#,
    )
    .bind(&user_id)
    .bind(format!("{user_id}@rakazo.test"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "organization" ("id", "name", "slug", "createdAt")
           VALUES ($1, $1, $1, now())"#,
    )
    .bind(&organization_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "member" ("id", "organizationId", "userId", "role", "createdAt")
           VALUES ($1, $2, $3, 'owner', now())"#,
    )
    .bind(format!("{organization_id}-member"))
    .bind(&organization_id)
    .bind(&user_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "spaces" ("id", "organizationId", "name", "isDefault", "createdByUserId", "createdAt")
           VALUES ($1, $2, $1, true, $3, now())"#,
    )
    .bind(&space_id)
    .bind(&organization_id)
    .bind(&user_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "space_members" ("id", "spaceId", "organizationId", "userId", "role", "createdAt")
           VALUES ($1, $2, $3, $4, 'owner', now())"#,
    )
    .bind(format!("{space_id}-member"))
    .bind(&space_id)
    .bind(&organization_id)
    .bind(&user_id)
    .execute(pool)
    .await
    .unwrap();
    (user_id, organization_id, space_id)
}

async fn count_as_system(pool: &PgPool, query: &'static str, user_id: &str) -> i64 {
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(
        r#"SELECT set_config('app.space_id', '', true),
                  set_config('app.user_id', '', true),
                  set_config('app.rls_bypass', 'on', true),
                  set_config('app.rls_bypass_key', '', true),
                  set_config('app.rls_version', '2', true)"#,
    )
    .execute(&mut *transaction)
    .await
    .unwrap();
    let count = sqlx::query_scalar::<_, i64>(query)
        .bind(user_id)
        .fetch_one(&mut *transaction)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    count
}

#[tokio::test]
async fn a_failed_audit_sidecar_leaves_the_rule_committed() {
    let Some(database_url) = real_database_url() else {
        eprintln!(
            "skipping: set RAKAZO_API_TEST_DATABASE_URL to a disposable migrated PostgreSQL database"
        );
        return;
    };
    let config = Config::from_values(&HashMap::from([
        (DATABASE_URL_ENV.to_string(), database_url.clone()),
        (
            INTERNAL_URL_ENV.to_string(),
            "http://127.0.0.1:1".to_string(),
        ),
        (AUTH_SIDECAR_TOKEN_ENV.to_string(), TOKEN.to_string()),
        (
            SECURITY_EVENTS_TOKEN_ENV.to_string(),
            SECURITY_TOKEN.to_string(),
        ),
        (WEB_ORIGIN_ENV.to_string(), WEB_ORIGIN.to_string()),
    ]))
    .unwrap();
    let pool = PgPool::connect(&database_url).await.unwrap();
    let fixture = stamp();
    let (user_id, organization_id, space_id) = seed(&pool, &fixture).await;
    let (auth_base, auth_calls) = start_stub(&user_id, &space_id).await;

    let auth_token = config.auth_sidecar_token.clone().unwrap();
    let auth = AuthClient::with_timeout(
        Url::parse(&format!("{auth_base}/internal/auth/session")).unwrap(),
        auth_token,
        Duration::from_secs(2),
    )
    .unwrap();
    // The real client points at a closed port: the audit call fails, the write must not.
    let client = SecurityEventsClient::with_timeout(
        Url::parse("http://127.0.0.1:1/internal/security-events").unwrap(),
        config.security_events_token.clone().unwrap(),
        Duration::from_millis(100),
    )
    .unwrap();
    let log = SecurityEventLog::new(move |event| {
        let client = client.clone();
        async move { client.send(&event).await }
    });
    let state = ApprovalRulesState::with_limits(
        auth,
        WEB_ORIGIN,
        16 * 1024 * 1024,
        10,
        ApprovalRuleStore::from_pool(pool.clone()),
        Some(log),
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });

    let response = reqwest::Client::new()
        .post(format!("http://{address}{APPROVAL_RULES_SET_PATH}"))
        .header("origin", WEB_ORIGIN)
        .header("cookie", "session_token=opaque")
        .header("x-rakazo-space-id", &space_id)
        .header("content-type", "application/json")
        .body(r#"{"json":{"effect":"deny","matchKind":"tool","matchValue":"Audit Outage"}}"#)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    let body = response.text().await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(r#""matchValue":"Audit Outage""#), "{body}");
    assert_eq!(*auth_calls.lock().await, 1);

    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(
        r#"SELECT set_config('app.space_id', $1, true),
                  set_config('app.user_id', $2, true),
                  set_config('app.rls_bypass', 'on', true),
                  set_config('app.rls_bypass_key', '', true),
                  set_config('app.rls_version', '2', true)"#,
    )
    .bind(&space_id)
    .bind(&user_id)
    .execute(&mut *transaction)
    .await
    .unwrap();
    let committed = sqlx::query_scalar::<_, i64>(
        r#"SELECT count(*) FROM "user_action_approval_rules"
           WHERE "userId" = $1 AND "matchValue" = 'Audit Outage'"#,
    )
    .bind(&user_id)
    .fetch_one(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    assert_eq!(
        committed, 1,
        "the failed audit call rolled the rule write back"
    );
    assert_eq!(
        count_as_system(
            &pool,
            r#"SELECT count(*) FROM "security_events" WHERE "userId" = $1"#,
            &user_id,
        )
        .await,
        0
    );
    assert_eq!(
        count_as_system(
            &pool,
            r#"SELECT count(*) FROM "audit_events" WHERE "actorId" = $1"#,
            &user_id,
        )
        .await,
        0
    );

    sqlx::query(r#"DELETE FROM "organization" WHERE "id" = $1"#)
        .bind(&organization_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(r#"DELETE FROM "user" WHERE "id" = $1"#)
        .bind(&user_id)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}
