//! `POST /rpc/availability/chooseForSpace`, behind Node's auth sidecar.
//!
//! A new space's first step: exactly the listed items become available in it, and every other
//! item keeps its other spaces. Node remains authoritative: the sidecar resolves the session, and
//! Rust parses only the actor's `userId` and `spaceId`.
//!
//! One transaction runs the reads a tenant may see (the target membership and the caller's live
//! memberships), then switches transaction-locally to the row-level-security system context for
//! the owner's items and their placement. The whole batch shares the transaction, so any conflict
//! or failure rolls back every item. No setting is session-level, so a pooled connection keeps
//! none of them after commit or rollback.
//!
//! Behavior mirrors `chooseForSpace` in `apps/api/src/spaces/name-claims.ts`. Each owned item,
//! in Node's order (installs, MCP servers, skills, each by name), is compared with the requested
//! set: an item already here that is not chosen is placed elsewhere, and a chosen item that is not
//! here gains this space. An item available everywhere that is left out moves to the actor's other
//! spaces; an item only here is skipped rather than removed.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};

use crate::auth::{AuthClient, SessionOutcome};
use crate::availability::{AVAILABILITY_KINDS, AvailabilityKind, SpaceAvailability, load_owned};
use crate::availability_place::{self as placement, PlaceItem, SetError};
use crate::config::{Config, ConfigError, WebOrigin};
use crate::rpc;

pub const AVAILABILITY_CHOOSE_PATH: &str = "/rpc/availability/chooseForSpace";

const OK_BODY: &str = r#"{"json":{"ok":true}}"#;
const MAX_ITEMS: usize = 500;

/// Node's live memberships: every space the user belongs to that is not being deleted, in the
/// database's own order (Prisma's `findMany` has no `orderBy` here).
const MEMBERSHIPS: &str = r#"SELECT m."spaceId" AS space_id
FROM "space_members" m
JOIN "spaces" s ON s."id" = m."spaceId"
WHERE m."userId" = $1 AND s."deletingAt" IS NULL"#;

/// One requested item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChosenItem {
    pub kind: AvailabilityKind,
    pub id: String,
}

/// The validated input plus the actor the sidecar resolved. `space_id` is the target space;
/// `actor_space_id` is the space the session has selected, which `place` may use as a home.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChooseRequest {
    pub user_id: String,
    pub space_id: String,
    pub actor_space_id: String,
    pub items: Vec<ChosenItem>,
}

type ChooseFuture = Pin<Box<dyn Future<Output = Result<(), SetError>> + Send + 'static>>;
type Choose = dyn Fn(ChooseRequest) -> ChooseFuture + Send + Sync;

/// A deferred batch. The loader seam keeps route tests independent of PostgreSQL.
#[derive(Clone)]
pub struct ChoicePlacement {
    choose: Arc<Choose>,
}

impl ChoicePlacement {
    pub fn new<F, Fut>(choose: F) -> Self
    where
        F: Fn(ChooseRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), SetError>> + Send + 'static,
    {
        Self {
            choose: Arc::new(move |request| Box::pin(choose(request))),
        }
    }

    /// Writes on the shared pool under the bypass key derived from the runtime login's password.
    pub fn from_pool(pool: PgPool, bypass_key: String) -> Self {
        Self::new(move |request| {
            let pool = pool.clone();
            let bypass_key = bypass_key.clone();
            async move { choose_on_pool(&pool, &bypass_key, request).await }
        })
    }

    pub async fn apply(&self, request: ChooseRequest) -> Result<(), SetError> {
        (self.choose)(request).await
    }
}

#[derive(Clone)]
pub struct AvailabilityChooseState {
    auth: Arc<AuthClient>,
    web_origin: WebOrigin,
    body_limit: u64,
    too_large_body: Arc<[u8]>,
    choice: ChoicePlacement,
}

impl AvailabilityChooseState {
    pub fn new(
        auth: AuthClient,
        config: &Config,
        choice: ChoicePlacement,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            config.web_origin.clone(),
            config.rpc_body_limit(),
            config.max_upload_size_mib(),
            choice,
        )
    }

    pub fn with_limits(
        auth: AuthClient,
        web_origin: &str,
        body_limit: u64,
        upload_mib: u64,
        choice: ChoicePlacement,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            WebOrigin::parse(web_origin)?,
            body_limit,
            upload_mib,
            choice,
        )
    }

    fn with_web_origin(
        auth: AuthClient,
        web_origin: WebOrigin,
        body_limit: u64,
        upload_mib: u64,
        choice: ChoicePlacement,
    ) -> Result<Self, ConfigError> {
        Ok(Self {
            auth: Arc::new(auth),
            web_origin,
            body_limit,
            too_large_body: Arc::from(rpc::too_large_body(upload_mib)),
            choice,
        })
    }
}

pub fn router(state: AvailabilityChooseState) -> Router {
    Router::new()
        .route(AVAILABILITY_CHOOSE_PATH, post(availability_choose))
        .method_not_allowed_fallback(not_found)
        .with_state(state)
}

async fn availability_choose(
    State(state): State<AvailabilityChooseState>,
    request: Request,
) -> Response {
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
                            let request = ChooseRequest {
                                user_id: user_id.clone(),
                                space_id: input.space_id,
                                actor_space_id: space_id.clone(),
                                items: input.items,
                            };
                            choose_response(&state, request).await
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

async fn choose_response(state: &AvailabilityChooseState, request: ChooseRequest) -> Response {
    match state.choice.apply(request).await {
        Ok(()) => rpc::json_response(StatusCode::OK, OK_BODY.as_bytes()),
        Err(SetError::NotFound) => {
            rpc::json_response(StatusCode::NOT_FOUND, rpc::NOT_FOUND_BODY.as_bytes())
        }
        Err(SetError::SkillNameTaken) => {
            rpc::json_response(StatusCode::CONFLICT, rpc::SKILL_CONFLICT_BODY.as_bytes())
        }
        Err(SetError::ServerNameTaken) => {
            rpc::json_response(StatusCode::CONFLICT, rpc::SERVER_CONFLICT_BODY.as_bytes())
        }
        Err(SetError::Database(error)) if crate::db::is_database_outage(&error) => {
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
    space_id: String,
    items: Vec<ChosenItem>,
}

/// Node's oRPC validation envelope for `availability.chooseForSpace`. The schema is one plain
/// object, so a non-object input reports one issue, not the intersection's two. Zod checks the
/// array's maximum before parsing its entries, so an oversized list reports only `too_big`.
fn parse_input(input: Option<&Value>) -> Result<ParsedInput, Vec<u8>> {
    let Some(object) = input.and_then(Value::as_object) else {
        return Err(rpc::validation_body(&[rpc::expected_object(
            rpc::json_type(input),
        )]));
    };

    let mut issues = Vec::new();
    let space_id = match object.get("spaceId") {
        Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
        Some(Value::String(_)) => {
            issues.push(rpc::too_small(
                "string",
                1,
                vec![rpc::PathSegment::Key("spaceId")],
                "characters",
            ));
            None
        }
        other => {
            issues.push(rpc::invalid_type(
                "string",
                rpc::json_type(other),
                vec![rpc::PathSegment::Key("spaceId")],
            ));
            None
        }
    };

    let mut items = Vec::new();
    match object.get("items") {
        Some(Value::Array(values)) if values.len() > MAX_ITEMS => {
            issues.push(rpc::too_big(
                "array",
                MAX_ITEMS as u64,
                vec![rpc::PathSegment::Key("items")],
                "items",
            ));
        }
        Some(Value::Array(values)) => {
            for (index, value) in values.iter().enumerate() {
                let path = [
                    rpc::PathSegment::Key("items"),
                    rpc::PathSegment::Index(index),
                ];
                let Some(entry) = value.as_object() else {
                    issues.push(rpc::invalid_type(
                        "object",
                        rpc::json_type(Some(value)),
                        path.to_vec(),
                    ));
                    continue;
                };
                let kind = match entry.get("kind") {
                    Some(Value::String(value)) if AVAILABILITY_KINDS.contains(&value.as_str()) => {
                        match value.as_str() {
                            "skill" => Some(AvailabilityKind::Skill),
                            "mcpServer" => Some(AvailabilityKind::McpServer),
                            _ => Some(AvailabilityKind::Install),
                        }
                    }
                    _ => {
                        issues.push(invalid_kind(path.to_vec()));
                        None
                    }
                };
                let id = match entry.get("id") {
                    Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
                    Some(Value::String(_)) => {
                        let mut id_path = path.to_vec();
                        id_path.push(rpc::PathSegment::Key("id"));
                        issues.push(rpc::too_small("string", 1, id_path, "characters"));
                        None
                    }
                    other => {
                        let mut id_path = path.to_vec();
                        id_path.push(rpc::PathSegment::Key("id"));
                        issues.push(rpc::invalid_type("string", rpc::json_type(other), id_path));
                        None
                    }
                };
                if let (Some(kind), Some(id)) = (kind, id) {
                    items.push(ChosenItem { kind, id });
                }
            }
        }
        other => {
            issues.push(rpc::invalid_type(
                "array",
                rpc::json_type(other),
                vec![rpc::PathSegment::Key("items")],
            ));
        }
    }

    match space_id {
        Some(space_id) if issues.is_empty() => Ok(ParsedInput { space_id, items }),
        _ => Err(rpc::validation_body(&issues)),
    }
}

fn invalid_kind(mut path: Vec<rpc::PathSegment>) -> rpc::Issue {
    path.push(rpc::PathSegment::Key("kind"));
    rpc::invalid_value(
        &AVAILABILITY_KINDS,
        path,
        "Invalid option: expected one of \"skill\"|\"mcpServer\"|\"install\"".to_string(),
    )
}

async fn choose_on_pool(
    pool: &PgPool,
    bypass_key: &str,
    request: ChooseRequest,
) -> Result<(), SetError> {
    let mut transaction = pool.begin().await?;
    let result = choose_in_transaction(&mut transaction, bypass_key, &request).await;
    match result {
        Ok(()) => {
            transaction.commit().await?;
            Ok(())
        }
        Err(error) => {
            let _ = transaction.rollback().await;
            Err(error)
        }
    }
}

async fn choose_in_transaction(
    transaction: &mut Transaction<'_, Postgres>,
    bypass_key: &str,
    request: &ChooseRequest,
) -> Result<(), SetError> {
    // Node's interactive transaction is opened inside the request's tenant context, so the
    // membership reads run with the actor's selected space even though the target is the new one.
    placement::set_tenant_context(transaction, &request.actor_space_id, &request.user_id).await?;
    // Plugin parts changes hold this lock while adding parts where the install is placed.
    placement::lock_owner(transaction, &request.user_id, "plugin").await?;
    placement::assert_own_spaces(
        transaction,
        &request.user_id,
        std::slice::from_ref(&request.space_id),
    )
    .await?;
    let others = memberships(transaction, &request.user_id, &request.space_id).await?;

    placement::set_system_context(transaction, bypass_key).await?;
    let owned = load_owned(transaction, &request.user_id).await?;
    let chosen: HashSet<String> = request
        .items
        .iter()
        .map(|item| format!("{}:{}", item.kind.as_str(), item.id))
        .collect();

    for item in owned {
        let here = item.availability.all_spaces
            || item
                .availability
                .space_ids
                .iter()
                .any(|space_id| space_id == &request.space_id);
        let want = chosen.contains(&format!("{}:{}", item.kind.as_str(), item.id));
        if want == here {
            continue;
        }
        let next = if want {
            let mut space_ids = item.availability.space_ids.clone();
            space_ids.push(request.space_id.clone());
            SpaceAvailability {
                all_spaces: false,
                space_ids,
            }
        } else if item.availability.all_spaces {
            SpaceAvailability {
                all_spaces: false,
                space_ids: others.clone(),
            }
        } else {
            SpaceAvailability {
                all_spaces: false,
                space_ids: item
                    .availability
                    .space_ids
                    .iter()
                    .filter(|space_id| *space_id != &request.space_id)
                    .cloned()
                    .collect(),
            }
        };
        // An item only in this space has nowhere else to stay; leaving it out is not a removal.
        if next.space_ids.is_empty() {
            continue;
        }
        let place_item = PlaceItem {
            id: item.id,
            kind: item.kind,
            name: if item.kind == AvailabilityKind::McpServer {
                item.slug
            } else {
                item.name
            },
            space_id: item.space_id,
            secret_id: item.secret_id,
        };
        placement::place(
            transaction,
            &request.user_id,
            &place_item,
            &next,
            &request.actor_space_id,
        )
        .await?;
    }
    Ok(())
}

/// The actor's live memberships except the target, in the database's order.
async fn memberships(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    target_space_id: &str,
) -> Result<Vec<String>, SetError> {
    use sqlx::Row;
    let rows = sqlx::query(MEMBERSHIPS)
        .bind(user_id)
        .fetch_all(&mut **transaction)
        .await?;
    let mut space_ids = Vec::with_capacity(rows.len());
    for row in rows {
        let space_id: String = row.try_get("space_id")?;
        if space_id != target_space_id {
            space_ids.push(space_id);
        }
    }
    Ok(space_ids)
}

#[cfg(test)]
mod tests {
    use super::{ChosenItem, MAX_ITEMS, parse_input};
    use crate::availability::AvailabilityKind;
    use serde_json::json;

    fn issues(body: &[u8]) -> String {
        String::from_utf8(body.to_vec()).unwrap()
    }

    #[test]
    fn parses_node_input_and_keeps_every_entry() {
        let value = json!({
            "spaceId": "space-1",
            "items": [
                {"kind": "skill", "id": "skill-1"},
                {"kind": "mcpServer", "id": "server-1", "extra": true},
                {"kind": "install", "id": "install-1"}
            ]
        });
        let parsed = parse_input(Some(&value)).unwrap();
        assert_eq!(parsed.space_id, "space-1");
        assert_eq!(
            parsed.items,
            [
                ChosenItem {
                    kind: AvailabilityKind::Skill,
                    id: "skill-1".to_string()
                },
                ChosenItem {
                    kind: AvailabilityKind::McpServer,
                    id: "server-1".to_string()
                },
                ChosenItem {
                    kind: AvailabilityKind::Install,
                    id: "install-1".to_string()
                }
            ]
        );
    }

    #[test]
    fn validation_bytes_match_node_for_the_captured_cases() {
        let cases: [(&str, Vec<u8>); 7] = [
            (
                "missing envelope",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received undefined"}]}}}"#.to_vec(),
            ),
            (
                "missing spaceId",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["spaceId"],"message":"Invalid input: expected string, received undefined"}]}}}"#.to_vec(),
            ),
            (
                "empty spaceId",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["spaceId"],"message":"Too small: expected string to have >=1 characters"}]}}}"#.to_vec(),
            ),
            (
                "missing items",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"array","code":"invalid_type","path":["items"],"message":"Invalid input: expected array, received undefined"}]}}}"#.to_vec(),
            ),
            (
                "entry number",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":["items",0],"message":"Invalid input: expected object, received number"}]}}}"#.to_vec(),
            ),
            (
                "bad kind and empty id",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["skill","mcpServer","install"],"path":["items",0,"kind"],"message":"Invalid option: expected one of \"skill\"|\"mcpServer\"|\"install\""},{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["items",0,"id"],"message":"Too small: expected string to have >=1 characters"}]}}}"#.to_vec(),
            ),
            (
                "too many",
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"array","code":"too_big","maximum":500,"inclusive":true,"path":["items"],"message":"Too big: expected array to have <=500 items"}]}}}"#.to_vec(),
            ),
        ];
        for (label, expected) in cases {
            let value = match label {
                "missing envelope" => None,
                "missing spaceId" => Some(json!({"items": []})),
                "empty spaceId" => Some(json!({"spaceId": "", "items": []})),
                "missing items" => Some(json!({"spaceId": "space-1"})),
                "entry number" => Some(json!({"spaceId": "space-1", "items": [5]})),
                "bad kind and empty id" => Some(json!({
                    "spaceId": "space-1",
                    "items": [{"kind": "nope", "id": ""}]
                })),
                _ => Some(json!({
                    "spaceId": "space-1",
                    "items": (0..=MAX_ITEMS)
                        .map(|index| json!({"kind": "skill", "id": format!("id-{index}")}))
                        .collect::<Vec<_>>()
                })),
            };
            let body = parse_input(value.as_ref()).unwrap_err();
            assert_eq!(body, expected, "{label}");
            assert!(issues(&body).contains(r#""status":400"#), "{label}");
        }
    }

    #[test]
    fn an_oversized_list_reports_only_the_length() {
        let value = json!({
            "spaceId": "space-1",
            "items": (0..=MAX_ITEMS)
                .map(|index| {
                    if index == MAX_ITEMS {
                        json!({"kind": "nope", "id": 5})
                    } else {
                        json!({"kind": "skill", "id": format!("id-{index}")})
                    }
                })
                .collect::<Vec<_>>()
        });
        let body = parse_input(Some(&value)).unwrap_err();
        assert_eq!(
            body,
            br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"array","code":"too_big","maximum":500,"inclusive":true,"path":["items"],"message":"Too big: expected array to have <=500 items"}]}}}"#
        );
    }

    #[test]
    fn five_hundred_entries_are_accepted() {
        let value = json!({
            "spaceId": "space-1",
            "items": (0..MAX_ITEMS)
                .map(|index| json!({"kind": "skill", "id": format!("id-{index}")}))
                .collect::<Vec<_>>()
        });
        let parsed = parse_input(Some(&value)).unwrap();
        assert_eq!(parsed.items.len(), MAX_ITEMS);
    }
}
