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
use crate::availability_place::{self as placement, PlaceItem};
use crate::config::{Config, ConfigError, WebOrigin};
use crate::db::is_database_outage;
use crate::rpc;

pub use crate::availability::AvailabilityKind;
pub use crate::availability_place::SetError;

pub const AVAILABILITY_SET_PATH: &str = "/rpc/availability/set";

const KINDS: [&str; 3] = crate::availability::AVAILABILITY_KINDS;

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
                let decoded =
                    rpc::decode_body(incoming.get(axum::http::header::CONTENT_TYPE), &body);
                match decoded {
                    rpc::Decoded::Malformed => {
                        rpc::json_response(StatusCode::BAD_REQUEST, rpc::MALFORMED_BODY.as_bytes())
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
            rpc::json_response(StatusCode::NOT_FOUND, rpc::NOT_FOUND_BODY.as_bytes())
        }
        Err(SetError::SkillNameTaken) => {
            rpc::json_response(StatusCode::CONFLICT, rpc::SKILL_CONFLICT_BODY.as_bytes())
        }
        Err(SetError::ServerNameTaken) => {
            rpc::json_response(StatusCode::CONFLICT, rpc::SERVER_CONFLICT_BODY.as_bytes())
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
        let received = rpc::json_type(input);
        issues.push(rpc::expected_object(received));
        issues.push(rpc::expected_object(received));
        return Err(rpc::validation_body(&issues));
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
            issues.push(rpc::invalid_type(
                "string",
                rpc::json_type(other),
                vec![rpc::PathSegment::Key("id")],
            ));
            None
        }
    };

    let all_spaces = match object.get("allSpaces") {
        Some(Value::Bool(value)) => Some(*value),
        other => {
            issues.push(rpc::invalid_type(
                "boolean",
                rpc::json_type(other),
                vec![rpc::PathSegment::Key("allSpaces")],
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
                    other => issues.push(rpc::invalid_type(
                        "string",
                        rpc::json_type(Some(other)),
                        vec![
                            rpc::PathSegment::Key("spaceIds"),
                            rpc::PathSegment::Index(index),
                        ],
                    )),
                }
            }
        }
        other => {
            issues.push(rpc::invalid_type(
                "array",
                rpc::json_type(other),
                vec![rpc::PathSegment::Key("spaceIds")],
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
        _ => Err(rpc::validation_body(&issues)),
    }
}

fn invalid_kind() -> rpc::Issue {
    rpc::invalid_value(
        &KINDS,
        vec![rpc::PathSegment::Key("kind")],
        "Invalid option: expected one of \"skill\"|\"mcpServer\"|\"install\"".to_string(),
    )
}

fn too_small(origin: &'static str, minimum: u64, path: &[&'static str], unit: &str) -> rpc::Issue {
    rpc::too_small(
        origin,
        minimum,
        path.iter().map(|key| rpc::PathSegment::Key(key)).collect(),
        unit,
    )
}

fn too_small_segment(index: usize) -> rpc::Issue {
    rpc::too_small(
        "string",
        1,
        vec![
            rpc::PathSegment::Key("spaceIds"),
            rpc::PathSegment::Index(index),
        ],
        "characters",
    )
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
    placement::set_tenant_context(transaction, &request.space_id, &request.user_id).await?;

    // Plugin parts changes hold this lock while adding parts where the install is placed.
    if request.kind == AvailabilityKind::Install {
        placement::lock_owner(transaction, &request.user_id, "plugin").await?;
    }
    placement::assert_own_spaces(transaction, &request.user_id, &request.space_ids).await?;

    let item = match request.kind {
        AvailabilityKind::Skill => visible_skill(transaction, request).await?,
        AvailabilityKind::McpServer => visible_server(transaction, request).await?,
        AvailabilityKind::Install => visible_install(transaction, request).await?,
    };
    let Some(item) = item else {
        return Err(SetError::NotFound);
    };

    placement::set_system_context(transaction, bypass_key).await?;
    let place_item = PlaceItem {
        id: item.id,
        kind: item.kind,
        name: item.name,
        space_id: item.space_id,
        secret_id: item.secret_id,
    };
    let requested = SpaceAvailability {
        all_spaces: request.all_spaces,
        space_ids: request.space_ids.clone(),
    };
    placement::place(
        transaction,
        &request.user_id,
        &place_item,
        &requested,
        &request.space_id,
    )
    .await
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

#[cfg(test)]
mod tests {
    use super::{AvailabilityKind, availability_body, invalid_kind, parse_input, too_small};
    use crate::availability::SpaceAvailability;
    use crate::rpc;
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
        assert!(matches!(
            rpc::decode_body(Some(&json), b""),
            rpc::Decoded::Missing
        ));
        assert!(matches!(
            rpc::decode_body(Some(&json), br#"{"kind":"skill"}"#),
            rpc::Decoded::Missing
        ));
        assert!(matches!(
            rpc::decode_body(Some(&json), b"null"),
            rpc::Decoded::Malformed
        ));
        assert!(matches!(
            rpc::decode_body(Some(&json), br#"{"json":null}"#),
            rpc::Decoded::Input(_)
        ));
        let text = HeaderValue::from_static("text/plain");
        assert!(matches!(
            rpc::decode_body(Some(&text), br#"{"json":{}}"#),
            rpc::Decoded::Missing
        ));
        let with_charset = HeaderValue::from_static("application/json; charset=utf-8");
        assert!(matches!(
            rpc::decode_body(Some(&with_charset), br#"{"json":{}}"#),
            rpc::Decoded::Input(_)
        ));
        // oRPC parses a missing Content-Type and any `application/json` prefix, and its prefix
        // check is case-sensitive.
        assert!(matches!(
            rpc::decode_body(None, br#"{"json":{}}"#),
            rpc::Decoded::Input(_)
        ));
        let patch = HeaderValue::from_static("application/json-patch+json");
        assert!(matches!(
            rpc::decode_body(Some(&patch), br#"{"json":{}}"#),
            rpc::Decoded::Input(_)
        ));
        let mixed = HeaderValue::from_static("Application/JSON");
        assert!(matches!(
            rpc::decode_body(Some(&mixed), br#"{"json":{}}"#),
            rpc::Decoded::Missing
        ));
        let empty = HeaderValue::from_static("");
        assert!(matches!(
            rpc::decode_body(Some(&empty), br#"{"json":{}}"#),
            rpc::Decoded::Input(_)
        ));
    }

    #[test]
    fn helpers_keep_node_issue_shapes() {
        assert_eq!(rpc::json_type(None), "undefined");
        assert_eq!(
            rpc::validation_body(&[invalid_kind()]),
            br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["skill","mcpServer","install"],"path":["kind"],"message":"Invalid option: expected one of \"skill\"|\"mcpServer\"|\"install\""}]}}}"#
        );
        assert_eq!(
            rpc::validation_body(&[too_small("string", 1, &["id"], "characters")]),
            br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["id"],"message":"Too small: expected string to have >=1 characters"}]}}}"#
        );
        let issue = rpc::invalid_type("string", "boolean", Vec::new());
        assert_eq!(
            rpc::validation_body(&[issue]),
            br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":[],"message":"Invalid input: expected string, received boolean"}]}}}"#
        );
    }
}
