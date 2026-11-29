//! `POST /rpc/availability/items`, behind Node's auth sidecar.
//!
//! The route answers the caller's own skills, MCP servers, and plugin/tool-source installs across
//! every space, with each item's availability. Node remains authoritative: the sidecar resolves
//! the session, and Rust parses only the actor's `userId` from it. The database read runs in one
//! transaction on the shared pool under the app's row-level-security system context; every query
//! still filters by that `userId`, so the bypass widens visibility, not the result.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use serde::Serialize;
use sqlx::{PgPool, Postgres, QueryBuilder};

use crate::auth::{AuthClient, SessionOutcome};
use crate::config::{Config, ConfigError, WebOrigin};
use crate::db::is_database_outage;
use crate::rpc;

pub const AVAILABILITY_ITEMS_PATH: &str = "/rpc/availability/items";

const SKILLS: &str = r#"SELECT "id", "name", ''::text AS slug, NULL::text AS secret_id,
       "spaceId" AS space_id, "allSpaces" AS all_spaces
FROM "agent_skills"
WHERE "userId" = $1 AND "source" = 'user'
ORDER BY "name" ASC"#;

const MCP_SERVERS: &str = r#"SELECT "id", "name", "slug", "secretId" AS secret_id,
       "spaceId" AS space_id, "allSpaces" AS all_spaces
FROM "mcp_servers"
WHERE "userId" = $1 AND "installId" IS NULL
ORDER BY "name" ASC"#;

const INSTALLS: &str = r#"SELECT "id", "name", ''::text AS slug, "secretId" AS secret_id,
       "spaceId" AS space_id, "allSpaces" AS all_spaces
FROM "capability_installs"
WHERE "userId" = $1 AND "kind" IN ('plugin', 'mcp', 'api', 'graphql')
ORDER BY "name" ASC"#;

/// The three item kinds, in the contract's order.
pub const AVAILABILITY_KINDS: [&str; 3] = ["skill", "mcpServer", "install"];

/// One of the three item kinds the availability routes handle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AvailabilityKind {
    Skill,
    McpServer,
    Install,
}

impl AvailabilityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::McpServer => "mcpServer",
            Self::Install => "install",
        }
    }
}

/// One item's availability, in Node's field order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SpaceAvailability {
    #[serde(rename = "allSpaces")]
    pub all_spaces: bool,
    #[serde(rename = "spaceIds")]
    pub space_ids: Vec<String>,
}

/// One of the actor's items. Field order is Node's `AccountItemSchema` order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AccountItem {
    pub kind: &'static str,
    pub id: String,
    pub name: String,
    pub availability: SpaceAvailability,
}

/// The actor's own item with the row data placement needs, read by owner across every space.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnedItem {
    pub kind: AvailabilityKind,
    pub id: String,
    /// The name Node lists: a skill's name, a server's display name, or an install's name.
    pub name: String,
    /// An MCP server's slug, which is its unique name; empty for the other kinds.
    pub slug: String,
    /// The space the item was added in, which stays its home unless placement moves it.
    pub space_id: String,
    pub all_spaces: bool,
    pub secret_id: Option<String>,
    pub availability: SpaceAvailability,
}

impl OwnedItem {
    pub fn account_item(&self) -> AccountItem {
        AccountItem {
            kind: self.kind.as_str(),
            id: self.id.clone(),
            name: self.name.clone(),
            availability: self.availability.clone(),
        }
    }
}

#[derive(Serialize)]
struct AvailabilityBody {
    json: Vec<AccountItem>,
}

/// The exact success body Node's oRPC handler writes for this procedure.
pub fn availability_body(items: Vec<AccountItem>) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&AvailabilityBody { json: items })
}

type LoadFuture =
    Pin<Box<dyn Future<Output = Result<Vec<AccountItem>, sqlx::Error>> + Send + 'static>>;
type Load = dyn Fn(String) -> LoadFuture + Send + Sync;

/// A deferred read of the actor's items. The loader seam keeps route tests independent of
/// PostgreSQL.
#[derive(Clone)]
pub struct OwnedItems {
    load: Arc<Load>,
}

impl OwnedItems {
    pub fn new<F, Fut>(load: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<AccountItem>, sqlx::Error>> + Send + 'static,
    {
        Self {
            load: Arc::new(move |user_id| Box::pin(load(user_id))),
        }
    }

    /// Reads on the shared pool under the bypass key derived from the runtime login's password.
    pub fn from_pool(pool: PgPool, bypass_key: String) -> Self {
        Self::new(move |user_id| {
            let pool = pool.clone();
            let bypass_key = bypass_key.clone();
            async move { fetch(&pool, &bypass_key, &user_id).await }
        })
    }

    pub async fn rows(&self, user_id: &str) -> Result<Vec<AccountItem>, sqlx::Error> {
        (self.load)(user_id.to_string()).await
    }
}

#[derive(Clone)]
pub struct AvailabilityState {
    auth: Arc<AuthClient>,
    web_origin: WebOrigin,
    body_limit: u64,
    too_large_body: Arc<[u8]>,
    items: OwnedItems,
}

impl AvailabilityState {
    pub fn new(auth: AuthClient, config: &Config, items: OwnedItems) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            config.web_origin.clone(),
            config.rpc_body_limit(),
            config.max_upload_size_mib(),
            items,
        )
    }

    pub fn with_limits(
        auth: AuthClient,
        web_origin: &str,
        body_limit: u64,
        upload_mib: u64,
        items: OwnedItems,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            WebOrigin::parse(web_origin)?,
            body_limit,
            upload_mib,
            items,
        )
    }

    fn with_web_origin(
        auth: AuthClient,
        web_origin: WebOrigin,
        body_limit: u64,
        upload_mib: u64,
        items: OwnedItems,
    ) -> Result<Self, ConfigError> {
        Ok(Self {
            auth: Arc::new(auth),
            web_origin,
            body_limit,
            too_large_body: Arc::from(rpc::too_large_body(upload_mib)),
            items,
        })
    }
}

pub fn router(state: AvailabilityState) -> Router {
    Router::new()
        .route(AVAILABILITY_ITEMS_PATH, post(availability_items))
        .method_not_allowed_fallback(not_found)
        .with_state(state)
}

async fn availability_items(State(state): State<AvailabilityState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match &reply.outcome {
        SessionOutcome::Actor { user_id, .. } => {
            if rpc::request_too_large(request, state.body_limit).await {
                rpc::json_response(StatusCode::PAYLOAD_TOO_LARGE, &state.too_large_body)
            } else {
                match state.items.rows(user_id).await {
                    Ok(items) => match availability_body(items) {
                        Ok(body) => rpc::json_response(StatusCode::OK, &body),
                        // The body is strings and booleans, so a serialization failure has no
                        // reachable cause; a sanitized 500 still never exposes database detail.
                        Err(_) => rpc::json_response(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            rpc::INTERNAL_SERVER_ERROR_BODY.as_bytes(),
                        ),
                    },
                    Err(error) if is_database_outage(&error) => {
                        rpc::database_unavailable_response()
                    }
                    // Never include SQL, the connection string, or a driver message in the answer.
                    Err(_) => rpc::json_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        rpc::INTERNAL_SERVER_ERROR_BODY.as_bytes(),
                    ),
                }
            }
        }
        outcome => rpc::refusal(outcome, &reply),
    };
    rpc::decorate(&mut response, &state.web_origin, &incoming, &reply);
    response
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

async fn fetch(
    pool: &PgPool,
    bypass_key: &str,
    user_id: &str,
) -> Result<Vec<AccountItem>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let result = load(&mut transaction, bypass_key, user_id).await;
    match result {
        Ok(items) => {
            transaction.commit().await?;
            Ok(items)
        }
        Err(error) => {
            let _ = transaction.rollback().await;
            Err(error)
        }
    }
}

async fn load(
    transaction: &mut sqlx::Transaction<'_, Postgres>,
    bypass_key: &str,
    user_id: &str,
) -> Result<Vec<AccountItem>, sqlx::Error> {
    crate::availability_place::set_system_context(transaction, bypass_key).await?;
    let owned = load_owned(transaction, user_id).await?;
    Ok(owned.iter().map(OwnedItem::account_item).collect())
}

/// Node's `ownItems`: the actor's items read as system, because most live outside this space.
/// The caller has already set the system context.
pub(crate) async fn load_owned(
    transaction: &mut sqlx::Transaction<'_, Postgres>,
    user_id: &str,
) -> Result<Vec<OwnedItem>, sqlx::Error> {
    let installs = sqlx::query_as::<_, ParentRow>(INSTALLS)
        .bind(user_id)
        .fetch_all(&mut **transaction)
        .await?;
    let servers = sqlx::query_as::<_, ParentRow>(MCP_SERVERS)
        .bind(user_id)
        .fetch_all(&mut **transaction)
        .await?;
    let skills = sqlx::query_as::<_, ParentRow>(SKILLS)
        .bind(user_id)
        .fetch_all(&mut **transaction)
        .await?;

    let install_ids = ids(&installs);
    let server_ids = ids(&servers);
    let skill_ids = ids(&skills);
    let install_spaces = availability(
        transaction,
        "capability_install_spaces",
        "installId",
        &install_ids,
    )
    .await?;
    let server_spaces =
        availability(transaction, "mcp_server_spaces", "serverId", &server_ids).await?;
    let skill_spaces =
        availability(transaction, "agent_skill_spaces", "skillId", &skill_ids).await?;

    let mut items = Vec::with_capacity(installs.len() + servers.len() + skills.len());
    items.extend(
        installs
            .iter()
            .map(|row| owned_item(AvailabilityKind::Install, row, &install_spaces)),
    );
    items.extend(
        servers
            .iter()
            .map(|row| owned_item(AvailabilityKind::McpServer, row, &server_spaces)),
    );
    items.extend(
        skills
            .iter()
            .map(|row| owned_item(AvailabilityKind::Skill, row, &skill_spaces)),
    );
    Ok(items)
}

/// One parent row. Column aliases keep SQLx independent of the camel-case names.
struct ParentRow {
    id: String,
    name: String,
    slug: String,
    secret_id: Option<String>,
    space_id: String,
    all_spaces: bool,
}

impl sqlx::FromRow<'_, sqlx::postgres::PgRow> for ParentRow {
    fn from_row(row: &sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row;
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            slug: row.try_get("slug")?,
            secret_id: row.try_get("secret_id")?,
            space_id: row.try_get("space_id")?,
            all_spaces: row.try_get("all_spaces")?,
        })
    }
}

struct AvailabilityRow {
    parent_id: String,
    space_id: String,
}

impl sqlx::FromRow<'_, sqlx::postgres::PgRow> for AvailabilityRow {
    fn from_row(row: &sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row;
        Ok(Self {
            parent_id: row.try_get("parent_id")?,
            space_id: row.try_get("space_id")?,
        })
    }
}

fn ids(rows: &[ParentRow]) -> Vec<String> {
    rows.iter().map(|row| row.id.clone()).collect()
}

/// One availability query per table, in the same shape Prisma emits, so the database keeps the
/// rows' own order. Node returns that order rather than sorting it. `table` and `column` are
/// fixed internal identifiers, never user input.
async fn availability(
    transaction: &mut sqlx::Transaction<'_, Postgres>,
    table: &str,
    column: &str,
    ids: &[String],
) -> Result<HashMap<String, Vec<String>>, sqlx::Error> {
    let mut grouped: HashMap<String, Vec<String>> = HashMap::new();
    if ids.is_empty() {
        return Ok(grouped);
    }
    let mut builder = QueryBuilder::<Postgres>::new(format!(
        "SELECT \"{column}\" AS parent_id, \"spaceId\" AS space_id FROM \"{table}\" WHERE \"{column}\" IN ("
    ));
    let mut separated = builder.separated(", ");
    for id in ids {
        separated.push_bind(id.as_str());
    }
    separated.push_unseparated(")");
    let rows: Vec<AvailabilityRow> = builder
        .build_query_as()
        .fetch_all(&mut **transaction)
        .await?;
    for row in rows {
        grouped.entry(row.parent_id).or_default().push(row.space_id);
    }
    Ok(grouped)
}

/// Node's `spaceAvailability`: the home space first, then every further available space in the
/// order the rows came back, with any entry equal to the home space left out.
fn owned_item(
    kind: AvailabilityKind,
    row: &ParentRow,
    available: &HashMap<String, Vec<String>>,
) -> OwnedItem {
    let mut space_ids = Vec::with_capacity(1);
    space_ids.push(row.space_id.clone());
    if let Some(spaces) = available.get(&row.id) {
        for space_id in spaces {
            if space_id != &row.space_id {
                space_ids.push(space_id.clone());
            }
        }
    }
    OwnedItem {
        kind,
        id: row.id.clone(),
        name: row.name.clone(),
        slug: row.slug.clone(),
        space_id: row.space_id.clone(),
        all_spaces: row.all_spaces,
        secret_id: row.secret_id.clone(),
        availability: SpaceAvailability {
            all_spaces: row.all_spaces,
            space_ids,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{AccountItem, AvailabilityKind, ParentRow, availability_body, owned_item};

    fn row(id: &str, name: &str, space_id: &str, all_spaces: bool) -> ParentRow {
        ParentRow {
            id: id.to_string(),
            name: name.to_string(),
            slug: String::new(),
            secret_id: None,
            space_id: space_id.to_string(),
            all_spaces,
        }
    }

    #[test]
    fn serializes_node_field_order_and_drops_a_duplicate_home_space() {
        let mut available = HashMap::new();
        available.insert(
            "skill-1".to_string(),
            vec![
                "space-b".to_string(),
                "space-a".to_string(),
                "space-c".to_string(),
            ],
        );
        let items = vec![
            owned_item(
                AvailabilityKind::Install,
                &row("install-1", "Plugin", "space-a", false),
                &HashMap::new(),
            )
            .account_item(),
            owned_item(
                AvailabilityKind::Skill,
                &row("skill-1", "Skill", "space-a", true),
                &available,
            )
            .account_item(),
        ];
        let body = String::from_utf8(availability_body(items).unwrap()).unwrap();
        assert_eq!(
            body,
            r#"{"json":[{"kind":"install","id":"install-1","name":"Plugin","availability":{"allSpaces":false,"spaceIds":["space-a"]}},{"kind":"skill","id":"skill-1","name":"Skill","availability":{"allSpaces":true,"spaceIds":["space-a","space-b","space-c"]}}]}"#
        );
    }

    #[test]
    fn an_empty_list_is_the_empty_json_array() {
        assert_eq!(
            availability_body(Vec::<AccountItem>::new()).unwrap(),
            br#"{"json":[]}"#
        );
    }
}
