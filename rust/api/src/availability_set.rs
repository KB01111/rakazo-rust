//! `POST /rpc/availability/set`, behind Node's auth sidecar.
//!
//! The route makes one of the caller's skills, MCP servers, or installs available in every space
//! or exactly the chosen ones, and answers Node's exact `{"json":{"allSpaces","spaceIds"}}`.
//! Node remains authoritative: the sidecar resolves the session, and Rust parses only the actor's
//! `userId` and `spaceId`.
//!
//! One transaction runs the reads a tenant may see (the caller's memberships and one visible item)
//! with tenant settings, then switches transaction-locally to the row-level-security system context
//! for the owner's name checks, writes, secret moves, and plugin cascade. No setting is
//! session-level, so a pooled connection keeps none of them after commit or rollback.
//!
//! Behavior mirrors `setAvailability` and `place` in `apps/api/src/spaces/name-claims.ts`:
//! requested spaces are deduplicated, the home space is chosen by Node's rule, the result lists the
//! home first, availability rows are replaced, a secret moves to the account scope when the item
//! reaches several spaces, and a plugin's skills and servers follow its install. Skill names are
//! unique case-insensitively and MCP slugs exactly, but only where availability overlaps.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};

use crate::auth::{AuthClient, SessionOutcome};
use crate::availability::SpaceAvailability;
use crate::config::{Config, ConfigError, WebOrigin};
use crate::db::is_database_outage;
use crate::rpc;

pub const AVAILABILITY_SET_PATH: &str = "/rpc/availability/set";

const NOT_FOUND_BODY: &str =
    r#"{"json":{"defined":false,"code":"NOT_FOUND","status":404,"message":"Not Found"}}"#;
const SKILL_CONFLICT_BODY: &str = r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"A skill with that name already exists in one of these spaces."}}"#;
const SERVER_CONFLICT_BODY: &str = r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"An MCP server with that name already exists in one of these spaces."}}"#;
const MALFORMED_BODY: &str = r#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Malformed request. Ensure the request body is properly formatted and the 'Content-Type' header is set correctly."}}"#;
const KINDS: [&str; 3] = ["skill", "mcpServer", "install"];

/// Every setting is transaction-local; a pooled connection keeps none of them after commit.
const SET_TENANT_CONTEXT: &str = r#"SELECT set_config('app.space_id', $1, true),
       set_config('app.user_id', $2, true),
       set_config('app.rls_bypass', 'off', true),
       set_config('app.rls_bypass_key', '', true),
       set_config('app.vault_access_version', '1', true)"#;

const SET_SYSTEM_CONTEXT: &str = r#"SELECT set_config('app.space_id', '', true),
       set_config('app.user_id', '', true),
       set_config('app.rls_bypass', 'on', true),
       set_config('app.rls_bypass_key', $1, true),
       set_config('app.vault_access_version', '1', true)"#;

/// Node's `lockOwner`: one advisory transaction lock per owner and scope, named exactly as Node
/// names it. `hashtextextended` is PostgreSQL's own 64-bit hash, so both languages lock the same
/// key.
const LOCK_OWNER: &str = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";

const OWN_SPACES: &str = r#"SELECT count(DISTINCT m."spaceId")::int8 AS members
FROM "space_members" m
JOIN "spaces" s ON s."id" = m."spaceId"
WHERE m."userId" = $1 AND m."spaceId" = ANY($2) AND s."deletingAt" IS NULL"#;

/// `availableInSpace(actor)` with the source and plugin filters of the caller's kind.
const VISIBLE_SKILL: &str = r#"SELECT "id", "name", "spaceId" AS space_id, "allSpaces" AS all_spaces
FROM "agent_skills"
WHERE "id" = $1 AND "userId" = $2 AND "source" = 'user'
  AND ("spaceId" = $3 OR "allSpaces"
       OR EXISTS (SELECT 1 FROM "agent_skill_spaces" a
                  WHERE a."skillId" = "agent_skills"."id" AND a."spaceId" = $3))
LIMIT 1"#;

const VISIBLE_SERVER: &str = r#"SELECT "id", "slug", "spaceId" AS space_id, "allSpaces" AS all_spaces,
       "secretId" AS secret_id
FROM "mcp_servers"
WHERE "id" = $1 AND "userId" = $2 AND "installId" IS NULL
  AND ("spaceId" = $3 OR "allSpaces"
       OR EXISTS (SELECT 1 FROM "mcp_server_spaces" a
                  WHERE a."serverId" = "mcp_servers"."id" AND a."spaceId" = $3))
LIMIT 1"#;

const VISIBLE_INSTALL: &str = r#"SELECT "id", "spaceId" AS space_id, "allSpaces" AS all_spaces,
       "secretId" AS secret_id
FROM "capability_installs"
WHERE "id" = $1 AND "userId" = $2
  AND ("spaceId" = $3 OR "allSpaces"
       OR EXISTS (SELECT 1 FROM "capability_install_spaces" a
                  WHERE a."installId" = "capability_installs"."id" AND a."spaceId" = $3))
LIMIT 1"#;

/// A same-named skill conflicts only where the new availability overlaps. The candidate's own
/// availability is its home plus its `agent_skill_spaces` rows. `ILIKE` with the raw name is
/// Prisma's `mode: "insensitive"`, so `_`, `%`, and `\` stay pattern characters exactly as Node
/// sends them.
const SKILL_NAME_TAKEN: &str = r#"SELECT EXISTS (
  SELECT 1 FROM "agent_skills" c
  WHERE c."userId" = $1 AND c."name" ILIKE $2 AND c."id" <> $3
    AND (c."allSpaces" OR $4 OR c."spaceId" = ANY($5)
         OR EXISTS (SELECT 1 FROM "agent_skill_spaces" a
                    WHERE a."skillId" = c."id" AND a."spaceId" = ANY($5)))
)"#;

const SERVER_NAME_TAKEN: &str = r#"SELECT EXISTS (
  SELECT 1 FROM "mcp_servers" c
  WHERE c."userId" = $1 AND c."slug" = $2 AND c."id" <> $3
    AND (c."allSpaces" OR $4 OR c."spaceId" = ANY($5)
         OR EXISTS (SELECT 1 FROM "mcp_server_spaces" a
                    WHERE a."serverId" = c."id" AND a."spaceId" = ANY($5)))
)"#;

const INSTALL_SKILLS: &str =
    r#"SELECT "id", "name" FROM "agent_skills" WHERE "installId" = $1 AND "userId" = $2"#;
const INSTALL_SERVERS: &str = r#"SELECT "id", "slug", "secretId" AS secret_id
FROM "mcp_servers" WHERE "installId" = $1 AND "userId" = $2"#;

const UPDATE_SKILL: &str = r#"UPDATE "agent_skills"
SET "spaceId" = $1, "allSpaces" = $2, "updatedAt" = now() WHERE "id" = $3"#;
const UPDATE_SERVER: &str = r#"UPDATE "mcp_servers"
SET "spaceId" = $1, "allSpaces" = $2, "updatedAt" = now() WHERE "id" = $3"#;
const UPDATE_INSTALL: &str =
    r#"UPDATE "capability_installs" SET "spaceId" = $1, "allSpaces" = $2 WHERE "id" = $3"#;

const DELETE_SKILL_SPACES: &str = r#"DELETE FROM "agent_skill_spaces" WHERE "skillId" = $1"#;
const DELETE_SERVER_SPACES: &str = r#"DELETE FROM "mcp_server_spaces" WHERE "serverId" = $1"#;
const DELETE_INSTALL_SPACES: &str =
    r#"DELETE FROM "capability_install_spaces" WHERE "installId" = $1"#;

const INSERT_SKILL_SPACES: &str = r#"INSERT INTO "agent_skill_spaces" ("skillId", "spaceId", "userId")
SELECT $1, space_id, $2 FROM unnest($3::text[]) AS space_id"#;
const INSERT_SERVER_SPACES: &str = r#"INSERT INTO "mcp_server_spaces" ("serverId", "spaceId", "userId")
SELECT $1, space_id, $2 FROM unnest($3::text[]) AS space_id"#;
const INSERT_INSTALL_SPACES: &str = r#"INSERT INTO "capability_install_spaces" ("installId", "spaceId", "userId")
SELECT $1, space_id, $2 FROM unnest($3::text[]) AS space_id"#;

const MOVE_SECRET: &str =
    r#"UPDATE "secrets" SET "spaceId" = $1 WHERE "id" = $2 AND "userId" = $3"#;

/// One of the three item kinds the route places.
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

/// The validated input plus the actor the sidecar resolved.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetAvailabilityRequest {
    pub user_id: String,
    pub space_id: String,
    pub kind: AvailabilityKind,
    pub id: String,
    pub all_spaces: bool,
    pub space_ids: Vec<String>,
}

/// Why the placement did not change anything.
#[derive(Debug)]
pub enum SetError {
    /// The caller is not a live member of a requested space, or the item is not visible here.
    NotFound,
    /// A skill with the same name is visible in an overlapping space.
    SkillNameTaken,
    /// An MCP server with the same slug is visible in an overlapping space.
    ServerNameTaken,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for SetError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

type PlaceFuture =
    Pin<Box<dyn Future<Output = Result<SpaceAvailability, SetError>> + Send + 'static>>;
type Place = dyn Fn(SetAvailabilityRequest) -> PlaceFuture + Send + Sync;

/// A deferred placement. The loader seam keeps route tests independent of PostgreSQL.
#[derive(Clone)]
pub struct ItemPlacement {
    place: Arc<Place>,
}

impl ItemPlacement {
    pub fn new<F, Fut>(place: F) -> Self
    where
        F: Fn(SetAvailabilityRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<SpaceAvailability, SetError>> + Send + 'static,
    {
        Self {
            place: Arc::new(move |request| Box::pin(place(request))),
        }
    }

    /// Writes on the shared pool under the bypass key derived from the runtime login's password.
    pub fn from_pool(pool: PgPool, bypass_key: String) -> Self {
        Self::new(move |request| {
            let pool = pool.clone();
            let bypass_key = bypass_key.clone();
            async move { place_on_pool(&pool, &bypass_key, request).await }
        })
    }

    pub async fn apply(
        &self,
        request: SetAvailabilityRequest,
    ) -> Result<SpaceAvailability, SetError> {
        (self.place)(request).await
    }
}

#[derive(Clone)]
pub struct AvailabilitySetState {
    auth: Arc<AuthClient>,
    web_origin: WebOrigin,
    body_limit: u64,
    too_large_body: Arc<[u8]>,
    placement: ItemPlacement,
}

impl AvailabilitySetState {
    pub fn new(
        auth: AuthClient,
        config: &Config,
        placement: ItemPlacement,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            config.web_origin.clone(),
            config.rpc_body_limit(),
            config.max_upload_size_mib(),
            placement,
        )
    }

    pub fn with_limits(
        auth: AuthClient,
        web_origin: &str,
        body_limit: u64,
        upload_mib: u64,
        placement: ItemPlacement,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            WebOrigin::parse(web_origin)?,
            body_limit,
            upload_mib,
            placement,
        )
    }

    fn with_web_origin(
        auth: AuthClient,
        web_origin: WebOrigin,
        body_limit: u64,
        upload_mib: u64,
        placement: ItemPlacement,
    ) -> Result<Self, ConfigError> {
        Ok(Self {
            auth: Arc::new(auth),
            web_origin,
            body_limit,
            too_large_body: Arc::from(rpc::too_large_body(upload_mib)),
            placement,
        })
    }
}

pub fn router(state: AvailabilitySetState) -> Router {
    Router::new()
        .route(AVAILABILITY_SET_PATH, post(availability_set))
        .method_not_allowed_fallback(not_found)
        .with_state(state)
}

async fn availability_set(State(state): State<AvailabilitySetState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match &reply.outcome {
        SessionOutcome::Actor {
            user_id, space_id, ..
        } => match rpc::read_limited_body(request, state.body_limit).await {
            Err(_) => rpc::json_response(StatusCode::PAYLOAD_TOO_LARGE, &state.too_large_body),
            Ok(body) => {
                let decoded = decode_body(incoming.get(axum::http::header::CONTENT_TYPE), &body);
                match decoded {
                    Decoded::Malformed => {
                        rpc::json_response(StatusCode::BAD_REQUEST, MALFORMED_BODY.as_bytes())
                    }
                    decoded => match parse_input(decoded.value()) {
                        Ok(input) => {
                            let request = SetAvailabilityRequest {
                                user_id: user_id.clone(),
                                space_id: space_id.clone(),
                                kind: input.kind,
                                id: input.id,
                                all_spaces: input.all_spaces,
                                space_ids: input.space_ids,
                            };
                            place_response(&state, request).await
                        }
                        Err(body) => rpc::json_response(StatusCode::BAD_REQUEST, &body),
                    },
                }
            }
        },
        outcome => rpc::refusal(outcome, &reply),
    };
    rpc::decorate(&mut response, &state.web_origin, &incoming, &reply);
    response
}

async fn place_response(state: &AvailabilitySetState, request: SetAvailabilityRequest) -> Response {
    match state.placement.apply(request).await {
        Ok(availability) => match availability_body(&availability) {
            Ok(body) => rpc::json_response(StatusCode::OK, &body),
            // The body is strings and booleans, so a serialization failure has no reachable
            // cause; a sanitized 500 still hides any detail.
            Err(_) => rpc::json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                rpc::INTERNAL_SERVER_ERROR_BODY.as_bytes(),
            ),
        },
        Err(SetError::NotFound) => {
            rpc::json_response(StatusCode::NOT_FOUND, NOT_FOUND_BODY.as_bytes())
        }
        Err(SetError::SkillNameTaken) => {
            rpc::json_response(StatusCode::CONFLICT, SKILL_CONFLICT_BODY.as_bytes())
        }
        Err(SetError::ServerNameTaken) => {
            rpc::json_response(StatusCode::CONFLICT, SERVER_CONFLICT_BODY.as_bytes())
        }
        Err(SetError::Database(error)) if is_database_outage(&error) => {
            rpc::database_unavailable_response()
        }
        // Never include SQL, the connection string, or a driver message.
        Err(SetError::Database(_)) => rpc::json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            rpc::INTERNAL_SERVER_ERROR_BODY.as_bytes(),
        ),
    }
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// Node's oRPC body decoding: a missing `Content-Type` is JSON, a value starting with
/// `application/json` is JSON (including `application/json-patch+json`), an empty body is no
/// input, a non-object document is no input, and a JSON `null` or unparseable body is malformed.
enum Decoded {
    Missing,
    Malformed,
    Input(Value),
}

impl Decoded {
    fn value(&self) -> Option<&Value> {
        match self {
            Self::Input(value) => Some(value),
            _ => None,
        }
    }
}

fn decode_body(content_type: Option<&axum::http::HeaderValue>, body: &[u8]) -> Decoded {
    // oRPC treats a missing or empty Content-Type as JSON (`!contentType`) and checks the prefix
    // case-sensitively. Other media types become a string, FormData, or a File; this route accepts
    // only the JSON envelope, and multipart is a documented difference.
    let json = content_type.is_none_or(|value| {
        value
            .to_str()
            .is_ok_and(|value| value.is_empty() || value.starts_with("application/json"))
    });
    if !json || body.is_empty() {
        return Decoded::Missing;
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(object)) => match object.get("json") {
            Some(value) => Decoded::Input(value.clone()),
            None => Decoded::Missing,
        },
        Ok(Value::Null) | Err(_) => Decoded::Malformed,
        // A bare array, string, number, or boolean is not an oRPC envelope, so oRPC reads no input.
        Ok(_) => Decoded::Missing,
    }
}

#[derive(Debug)]
struct ParsedInput {
    kind: AvailabilityKind,
    id: String,
    all_spaces: bool,
    space_ids: Vec<String>,
}

/// Node's oRPC validation envelope for `availability.set`. `z.object({kind,id}).and(SpaceAvailability)`
/// validates both sides, so a non-object input reports the same issue twice.
fn parse_input(input: Option<&Value>) -> Result<ParsedInput, Vec<u8>> {
    let mut issues = Vec::new();
    let Some(object) = input.and_then(Value::as_object) else {
        let received = json_type(input);
        issues.push(expected_object(received));
        issues.push(expected_object(received));
        return Err(validation_body(&issues));
    };

    let kind = match object.get("kind") {
        Some(Value::String(value)) if KINDS.contains(&value.as_str()) => match value.as_str() {
            "skill" => Some(AvailabilityKind::Skill),
            "mcpServer" => Some(AvailabilityKind::McpServer),
            _ => Some(AvailabilityKind::Install),
        },
        _ => {
            issues.push(invalid_kind());
            None
        }
    };

    let id = match object.get("id") {
        Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
        Some(Value::String(_)) => {
            issues.push(too_small("string", 1, &["id"], "characters"));
            None
        }
        other => {
            issues.push(invalid_type(
                "string",
                json_type(other),
                vec![PathSegment::Key("id")],
            ));
            None
        }
    };

    let all_spaces = match object.get("allSpaces") {
        Some(Value::Bool(value)) => Some(*value),
        other => {
            issues.push(invalid_type(
                "boolean",
                json_type(other),
                vec![PathSegment::Key("allSpaces")],
            ));
            None
        }
    };

    let mut space_ids = Vec::new();
    match object.get("spaceIds") {
        Some(Value::Array(items)) if items.is_empty() => {
            issues.push(too_small("array", 1, &["spaceIds"], "items"));
        }
        Some(Value::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                match item {
                    Value::String(value) if !value.is_empty() => space_ids.push(value.clone()),
                    Value::String(_) => issues.push(too_small_segment(index)),
                    other => issues.push(invalid_type(
                        "string",
                        json_type(Some(other)),
                        vec![PathSegment::Key("spaceIds"), PathSegment::Index(index)],
                    )),
                }
            }
        }
        other => {
            issues.push(invalid_type(
                "array",
                json_type(other),
                vec![PathSegment::Key("spaceIds")],
            ));
        }
    }

    match (kind, id, all_spaces) {
        (Some(kind), Some(id), Some(all_spaces)) if issues.is_empty() => Ok(ParsedInput {
            kind,
            id,
            all_spaces,
            space_ids,
        }),
        _ => Err(validation_body(&issues)),
    }
}

fn json_type(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

/// One validation issue in Node's key order: `origin`/`expected`, `code`, `minimum`/`inclusive`/
/// `values`, `path`, then `message`.
#[derive(Clone, Serialize)]
struct Issue {
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected: Option<&'static str>,
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    minimum: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inclusive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    values: Option<&'static [&'static str]>,
    path: Vec<PathSegment>,
    message: String,
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
enum PathSegment {
    Key(&'static str),
    Index(usize),
}

#[derive(Serialize)]
struct ValidationBody {
    json: ValidationEnvelope,
}

#[derive(Serialize)]
struct ValidationEnvelope {
    defined: bool,
    code: &'static str,
    status: u16,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<ValidationData>,
}

#[derive(Serialize)]
struct ValidationData {
    issues: Vec<Issue>,
}

fn validation_body(issues: &[Issue]) -> Vec<u8> {
    let body = ValidationBody {
        json: ValidationEnvelope {
            defined: false,
            code: "BAD_REQUEST",
            status: 400,
            message: "Input validation failed",
            data: Some(ValidationData {
                issues: issues.to_vec(),
            }),
        },
    };
    // Every field is a string, number, or boolean, so serialization has no reachable failure.
    serde_json::to_vec(&body).unwrap_or_default()
}

fn expected_object(received: &str) -> Issue {
    Issue {
        origin: None,
        expected: Some("object"),
        code: "invalid_type",
        minimum: None,
        inclusive: None,
        values: None,
        path: Vec::new(),
        message: format!("Invalid input: expected object, received {received}"),
    }
}

fn invalid_type(expected: &'static str, received: &str, path: Vec<PathSegment>) -> Issue {
    Issue {
        origin: None,
        expected: Some(expected),
        code: "invalid_type",
        minimum: None,
        inclusive: None,
        values: None,
        path,
        message: format!("Invalid input: expected {expected}, received {received}"),
    }
}

fn invalid_kind() -> Issue {
    Issue {
        origin: None,
        expected: None,
        code: "invalid_value",
        minimum: None,
        inclusive: None,
        values: Some(&KINDS),
        path: vec![PathSegment::Key("kind")],
        message: "Invalid option: expected one of \"skill\"|\"mcpServer\"|\"install\"".to_string(),
    }
}

fn too_small(origin: &'static str, minimum: u64, path: &[&'static str], unit: &str) -> Issue {
    Issue {
        origin: Some(origin),
        expected: None,
        code: "too_small",
        minimum: Some(minimum),
        inclusive: Some(true),
        values: None,
        path: path.iter().map(|key| PathSegment::Key(key)).collect(),
        message: format!("Too small: expected {origin} to have >={minimum} {unit}"),
    }
}

fn too_small_segment(index: usize) -> Issue {
    let mut issue = too_small("string", 1, &["spaceIds"], "characters");
    issue.path.push(PathSegment::Index(index));
    issue
}

/// The exact success body Node's oRPC handler writes for this procedure.
pub fn availability_body(availability: &SpaceAvailability) -> Result<Vec<u8>, serde_json::Error> {
    #[derive(Serialize)]
    struct Body<'a> {
        json: &'a SpaceAvailability,
    }
    serde_json::to_vec(&Body { json: availability })
}

async fn place_on_pool(
    pool: &PgPool,
    bypass_key: &str,
    request: SetAvailabilityRequest,
) -> Result<SpaceAvailability, SetError> {
    let mut transaction = pool.begin().await?;
    let result = place_in_transaction(&mut transaction, bypass_key, &request).await;
    match result {
        Ok(availability) => {
            transaction.commit().await?;
            Ok(availability)
        }
        Err(error) => {
            let _ = transaction.rollback().await;
            Err(error)
        }
    }
}

async fn place_in_transaction(
    transaction: &mut Transaction<'_, Postgres>,
    bypass_key: &str,
    request: &SetAvailabilityRequest,
) -> Result<SpaceAvailability, SetError> {
    sqlx::query(SET_TENANT_CONTEXT)
        .bind(&request.space_id)
        .bind(&request.user_id)
        .execute(&mut **transaction)
        .await?;

    // Plugin parts changes hold this lock while adding parts where the install is placed.
    if request.kind == AvailabilityKind::Install {
        lock_owner(transaction, &request.user_id, "plugin").await?;
    }
    assert_own_spaces(transaction, &request.user_id, &request.space_ids).await?;

    let item = match request.kind {
        AvailabilityKind::Skill => visible_skill(transaction, request).await?,
        AvailabilityKind::McpServer => visible_server(transaction, request).await?,
        AvailabilityKind::Install => visible_install(transaction, request).await?,
    };
    let Some(item) = item else {
        return Err(SetError::NotFound);
    };

    sqlx::query(SET_SYSTEM_CONTEXT)
        .bind(bypass_key)
        .execute(&mut **transaction)
        .await?;

    // `place`: requested spaces in the caller's order, then the home space rule.
    let requested = dedupe(&request.space_ids);
    let home = if request.all_spaces || requested.contains(&item.space_id) {
        item.space_id.clone()
    } else if requested.contains(&request.space_id) {
        request.space_id.clone()
    } else {
        requested
            .first()
            .cloned()
            .unwrap_or_else(|| item.space_id.clone())
    };
    let availability = SpaceAvailability {
        all_spaces: request.all_spaces,
        space_ids: std::iter::once(home.clone())
            .chain(requested.into_iter().filter(|space_id| space_id != &home))
            .collect(),
    };

    match item.kind {
        AvailabilityKind::Skill => {
            assert_name_free(
                transaction,
                AvailabilityKind::Skill,
                &request.user_id,
                &item.name,
                &availability,
                &item.id,
            )
            .await?;
            apply_skill(
                transaction,
                &request.user_id,
                &item.id,
                &home,
                &availability,
            )
            .await?;
        }
        AvailabilityKind::McpServer => {
            assert_name_free(
                transaction,
                AvailabilityKind::McpServer,
                &request.user_id,
                &item.name,
                &availability,
                &item.id,
            )
            .await?;
            apply_server(
                transaction,
                &request.user_id,
                &item.id,
                item.secret_id.as_deref(),
                &home,
                &availability,
            )
            .await?;
        }
        AvailabilityKind::Install => {
            let skills = sqlx::query(INSTALL_SKILLS)
                .bind(&item.id)
                .bind(&request.user_id)
                .fetch_all(&mut **transaction)
                .await?;
            let servers = sqlx::query(INSTALL_SERVERS)
                .bind(&item.id)
                .bind(&request.user_id)
                .fetch_all(&mut **transaction)
                .await?;
            use sqlx::Row;
            let mut child_skills = Vec::with_capacity(skills.len());
            for row in &skills {
                let id: String = row.try_get("id")?;
                let name: String = row.try_get("name")?;
                assert_name_free(
                    transaction,
                    AvailabilityKind::Skill,
                    &request.user_id,
                    &name,
                    &availability,
                    &id,
                )
                .await?;
                child_skills.push(id);
            }
            let mut child_servers = Vec::with_capacity(servers.len());
            for row in &servers {
                let id: String = row.try_get("id")?;
                let slug: String = row.try_get("slug")?;
                let secret_id: Option<String> = row.try_get("secret_id")?;
                assert_name_free(
                    transaction,
                    AvailabilityKind::McpServer,
                    &request.user_id,
                    &slug,
                    &availability,
                    &id,
                )
                .await?;
                child_servers.push((id, secret_id));
            }
            sqlx::query(UPDATE_INSTALL)
                .bind(&home)
                .bind(availability.all_spaces)
                .bind(&item.id)
                .execute(&mut **transaction)
                .await?;
            replace_install_spaces(
                transaction,
                &request.user_id,
                &item.id,
                &home,
                &availability,
            )
            .await?;
            settle_secret(
                transaction,
                &request.user_id,
                item.secret_id.as_deref(),
                &home,
                &availability,
            )
            .await?;
            for id in &child_skills {
                apply_skill(transaction, &request.user_id, id, &home, &availability).await?;
            }
            for (id, secret_id) in &child_servers {
                apply_server(
                    transaction,
                    &request.user_id,
                    id,
                    secret_id.as_deref(),
                    &home,
                    &availability,
                )
                .await?;
            }
        }
    }

    Ok(availability)
}

struct VisibleItem {
    id: String,
    kind: AvailabilityKind,
    /// A skill's name or a server's slug; unused for an install.
    name: String,
    space_id: String,
    secret_id: Option<String>,
}

async fn visible_skill(
    transaction: &mut Transaction<'_, Postgres>,
    request: &SetAvailabilityRequest,
) -> Result<Option<VisibleItem>, SetError> {
    use sqlx::Row;
    let row = sqlx::query(VISIBLE_SKILL)
        .bind(&request.id)
        .bind(&request.user_id)
        .bind(&request.space_id)
        .fetch_optional(&mut **transaction)
        .await?;
    row.map(|row| {
        Ok(VisibleItem {
            id: row.try_get("id")?,
            kind: AvailabilityKind::Skill,
            name: row.try_get("name")?,
            space_id: row.try_get("space_id")?,
            secret_id: None,
        })
    })
    .transpose()
}

async fn visible_server(
    transaction: &mut Transaction<'_, Postgres>,
    request: &SetAvailabilityRequest,
) -> Result<Option<VisibleItem>, SetError> {
    use sqlx::Row;
    let row = sqlx::query(VISIBLE_SERVER)
        .bind(&request.id)
        .bind(&request.user_id)
        .bind(&request.space_id)
        .fetch_optional(&mut **transaction)
        .await?;
    row.map(|row| {
        Ok(VisibleItem {
            id: row.try_get("id")?,
            kind: AvailabilityKind::McpServer,
            name: row.try_get("slug")?,
            space_id: row.try_get("space_id")?,
            secret_id: row.try_get("secret_id")?,
        })
    })
    .transpose()
}

async fn visible_install(
    transaction: &mut Transaction<'_, Postgres>,
    request: &SetAvailabilityRequest,
) -> Result<Option<VisibleItem>, SetError> {
    use sqlx::Row;
    let row = sqlx::query(VISIBLE_INSTALL)
        .bind(&request.id)
        .bind(&request.user_id)
        .bind(&request.space_id)
        .fetch_optional(&mut **transaction)
        .await?;
    row.map(|row| {
        Ok(VisibleItem {
            id: row.try_get("id")?,
            kind: AvailabilityKind::Install,
            name: String::new(),
            space_id: row.try_get("space_id")?,
            secret_id: row.try_get("secret_id")?,
        })
    })
    .transpose()
}

async fn lock_owner(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    scope: &str,
) -> Result<(), SetError> {
    let key = format!("{scope}:{user_id}");
    sqlx::query(LOCK_OWNER)
        .bind(key)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

async fn assert_own_spaces(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    space_ids: &[String],
) -> Result<(), SetError> {
    let requested = dedupe(space_ids);
    let members: i64 = sqlx::query_scalar(OWN_SPACES)
        .bind(user_id)
        .bind(&requested)
        .fetch_one(&mut **transaction)
        .await?;
    if usize::try_from(members).ok() != Some(requested.len()) {
        return Err(SetError::NotFound);
    }
    Ok(())
}

async fn assert_name_free(
    transaction: &mut Transaction<'_, Postgres>,
    kind: AvailabilityKind,
    user_id: &str,
    name: &str,
    availability: &SpaceAvailability,
    exclude_id: &str,
) -> Result<(), SetError> {
    lock_owner(transaction, user_id, &format!("names:{}", kind.as_str())).await?;
    let query = if kind == AvailabilityKind::Skill {
        SKILL_NAME_TAKEN
    } else {
        SERVER_NAME_TAKEN
    };
    let taken: bool = sqlx::query_scalar(query)
        .bind(user_id)
        .bind(name)
        .bind(exclude_id)
        .bind(availability.all_spaces)
        .bind(&availability.space_ids)
        .fetch_one(&mut **transaction)
        .await?;
    if !taken {
        return Ok(());
    }
    Err(match kind {
        AvailabilityKind::Skill => SetError::SkillNameTaken,
        _ => SetError::ServerNameTaken,
    })
}

async fn apply_skill(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    id: &str,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    sqlx::query(UPDATE_SKILL)
        .bind(home)
        .bind(availability.all_spaces)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    sqlx::query(DELETE_SKILL_SPACES)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    insert_spaces(
        transaction,
        INSERT_SKILL_SPACES,
        id,
        user_id,
        home,
        availability,
    )
    .await
}

async fn apply_server(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    id: &str,
    secret_id: Option<&str>,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    sqlx::query(UPDATE_SERVER)
        .bind(home)
        .bind(availability.all_spaces)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    sqlx::query(DELETE_SERVER_SPACES)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    insert_spaces(
        transaction,
        INSERT_SERVER_SPACES,
        id,
        user_id,
        home,
        availability,
    )
    .await?;
    settle_secret(transaction, user_id, secret_id, home, availability).await
}

async fn replace_install_spaces(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    id: &str,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    sqlx::query(DELETE_INSTALL_SPACES)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    insert_spaces(
        transaction,
        INSERT_INSTALL_SPACES,
        id,
        user_id,
        home,
        availability,
    )
    .await
}

async fn insert_spaces(
    transaction: &mut Transaction<'_, Postgres>,
    query: &str,
    parent_id: &str,
    user_id: &str,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    let spaces: Vec<&str> = availability
        .space_ids
        .iter()
        .map(String::as_str)
        .filter(|space_id| *space_id != home)
        .collect();
    if spaces.is_empty() {
        return Ok(());
    }
    sqlx::query(query)
        .bind(parent_id)
        .bind(user_id)
        .bind(spaces)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

/// Secrets of an item available beyond one space are the account's, so every such space reads
/// them; otherwise the secret belongs to the home space.
async fn settle_secret(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    secret_id: Option<&str>,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    let Some(secret_id) = secret_id else {
        return Ok(());
    };
    let space: Option<&str> = if availability.all_spaces || availability.space_ids.len() > 1 {
        None
    } else {
        Some(home)
    };
    sqlx::query(MOVE_SECRET)
        .bind(space)
        .bind(secret_id)
        .bind(user_id)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

fn dedupe(space_ids: &[String]) -> Vec<String> {
    let mut unique = Vec::with_capacity(space_ids.len());
    for space_id in space_ids {
        if !unique.contains(space_id) {
            unique.push(space_id.clone());
        }
    }
    unique
}

#[cfg(test)]
mod tests {
    use super::{
        AvailabilityKind, Decoded, Issue, availability_body, decode_body, invalid_kind,
        invalid_type, json_type, parse_input, too_small, validation_body,
    };
    use crate::availability::SpaceAvailability;
    use axum::http::HeaderValue;
    use serde_json::json;

    #[test]
    fn success_body_keeps_node_field_order() {
        let body = availability_body(&SpaceAvailability {
            all_spaces: false,
            space_ids: vec!["space-a".to_string(), "space-b".to_string()],
        })
        .unwrap();
        assert_eq!(
            body,
            br#"{"json":{"allSpaces":false,"spaceIds":["space-a","space-b"]}}"#
        );
    }

    #[test]
    fn parses_node_input_and_ignores_extra_keys() {
        let value = json!({
            "kind": "mcpServer",
            "id": "server-1",
            "allSpaces": true,
            "spaceIds": ["space-a", "space-b", "space-a"],
            "extra": 1
        });
        let parsed = parse_input(Some(&value)).unwrap();
        assert_eq!(parsed.kind, AvailabilityKind::McpServer);
        assert_eq!(parsed.id, "server-1");
        assert!(parsed.all_spaces);
        assert_eq!(parsed.space_ids, ["space-a", "space-b", "space-a"]);
    }

    #[test]
    fn validation_bytes_match_node_for_every_captured_case() {
        let cases: [(&str, &[u8]); 6] = [
            (
                "missing spaceIds",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"array","code":"invalid_type","path":["spaceIds"],"message":"Invalid input: expected array, received undefined"}]}}}"#,
            ),
            (
                "bad kind",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["skill","mcpServer","install"],"path":["kind"],"message":"Invalid option: expected one of \"skill\"|\"mcpServer\"|\"install\""}]}}}"#,
            ),
            (
                "empty array",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"array","code":"too_small","minimum":1,"inclusive":true,"path":["spaceIds"],"message":"Too small: expected array to have >=1 items"}]}}}"#,
            ),
            (
                "non-string id",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["id"],"message":"Invalid input: expected string, received number"}]}}}"#,
            ),
            (
                "missing envelope",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received undefined"},{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received undefined"}]}}}"#,
            ),
            (
                "all issues",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["skill","mcpServer","install"],"path":["kind"],"message":"Invalid option: expected one of \"skill\"|\"mcpServer\"|\"install\""},{"expected":"string","code":"invalid_type","path":["id"],"message":"Invalid input: expected string, received number"},{"expected":"boolean","code":"invalid_type","path":["allSpaces"],"message":"Invalid input: expected boolean, received string"},{"origin":"array","code":"too_small","minimum":1,"inclusive":true,"path":["spaceIds"],"message":"Too small: expected array to have >=1 items"}]}}}"#,
            ),
        ];
        for (label, expected) in cases {
            let value = match label {
                "missing spaceIds" => Some(json!({"kind":"skill","id":"id","allSpaces":false})),
                "bad kind" => {
                    Some(json!({"kind":"nope","id":"id","allSpaces":false,"spaceIds":["s"]}))
                }
                "empty array" => {
                    Some(json!({"kind":"skill","id":"id","allSpaces":false,"spaceIds":[]}))
                }
                "non-string id" => {
                    Some(json!({"kind":"skill","id":5,"allSpaces":false,"spaceIds":["s"]}))
                }
                "missing envelope" => None,
                _ => Some(json!({"kind":"nope","id":5,"allSpaces":"no","spaceIds":[]})),
            };
            let body = parse_input(value.as_ref()).unwrap_err();
            assert_eq!(body, expected, "{label}");
        }
    }

    #[test]
    fn decode_body_matches_orpc() {
        let json = HeaderValue::from_static("application/json");
        assert!(matches!(decode_body(Some(&json), b""), Decoded::Missing));
        assert!(matches!(
            decode_body(Some(&json), br#"{"kind":"skill"}"#),
            Decoded::Missing
        ));
        assert!(matches!(
            decode_body(Some(&json), b"null"),
            Decoded::Malformed
        ));
        assert!(matches!(
            decode_body(Some(&json), br#"{"json":null}"#),
            Decoded::Input(_)
        ));
        let text = HeaderValue::from_static("text/plain");
        assert!(matches!(
            decode_body(Some(&text), br#"{"json":{}}"#),
            Decoded::Missing
        ));
        let with_charset = HeaderValue::from_static("application/json; charset=utf-8");
        assert!(matches!(
            decode_body(Some(&with_charset), br#"{"json":{}}"#),
            Decoded::Input(_)
        ));
        // oRPC parses a missing Content-Type and any `application/json` prefix, and its prefix
        // check is case-sensitive.
        assert!(matches!(
            decode_body(None, br#"{"json":{}}"#),
            Decoded::Input(_)
        ));
        let patch = HeaderValue::from_static("application/json-patch+json");
        assert!(matches!(
            decode_body(Some(&patch), br#"{"json":{}}"#),
            Decoded::Input(_)
        ));
        let mixed = HeaderValue::from_static("Application/JSON");
        assert!(matches!(
            decode_body(Some(&mixed), br#"{"json":{}}"#),
            Decoded::Missing
        ));
        let empty = HeaderValue::from_static("");
        assert!(matches!(
            decode_body(Some(&empty), br#"{"json":{}}"#),
            Decoded::Input(_)
        ));
    }

    #[test]
    fn helpers_keep_node_issue_shapes() {
        assert_eq!(json_type(None), "undefined");
        assert_eq!(
            validation_body(&[invalid_kind()]),
            br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["skill","mcpServer","install"],"path":["kind"],"message":"Invalid option: expected one of \"skill\"|\"mcpServer\"|\"install\""}]}}}"#
        );
        assert_eq!(
            validation_body(&[too_small("string", 1, &["id"], "characters")]),
            br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["id"],"message":"Too small: expected string to have >=1 characters"}]}}}"#
        );
        let issue: Issue = invalid_type("string", "boolean", Vec::new());
        assert_eq!(
            issue.message,
            "Invalid input: expected string, received boolean"
        );
    }
}
