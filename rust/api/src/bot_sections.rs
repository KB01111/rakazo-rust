//! `POST /rpc/botSections/{list,create,update,remove}`, behind Node's auth sidecar.
//!
//! The routes list, create, rename, and delete one Space's bot sections. Node stays authoritative:
//! the sidecar resolves the session, and Rust parses only the actor's `userId` and `spaceId`.
//!
//! Every operation runs in one transaction with transaction-local tenant settings for the actor's
//! Space, exactly as Node's repositories run inside `runAsTenant`. `create` and a real rename take
//! Node's `lockSpaceForContentCreation` advisory lock, re-read the membership, and refuse a Space
//! that is being deleted. `create` reuses an existing section with the same name and otherwise adds
//! one at `max(position) + 1`; both then file the target bot or chat group into the section.
//! `remove` locks the section row, counts its bots and groups, deletes it, and lets the foreign keys
//! release the rows.
//!
//! The input rules are Node's exactly. `create` must name exactly one of `botId`/`groupId`;
//! `name` is trimmed with JavaScript's whitespace set (including a leading BOM and excluding NEL),
//! then measured in Unicode code points as Zod 4 measures strings, 1 to 60. A stored name also
//! passes Node's write sanitization: NUL becomes U+FFFD and the bidirectional controls that
//! `stripDirectionalControls` drops are removed. Dates are Prisma/JS ISO strings truncated to
//! milliseconds, never rounded.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};

use crate::auth::{AuthClient, SessionOutcome};
use crate::config::{Config, ConfigError, WebOrigin};
use crate::db::is_database_outage;
use crate::roster::RosterSignal;
use crate::rpc;

pub const BOT_SECTIONS_LIST_PATH: &str = "/rpc/botSections/list";
pub const BOT_SECTIONS_CREATE_PATH: &str = "/rpc/botSections/create";
pub const BOT_SECTIONS_UPDATE_PATH: &str = "/rpc/botSections/update";
pub const BOT_SECTIONS_REMOVE_PATH: &str = "/rpc/botSections/remove";

/// `IsolationError`'s default message, which Node's handler puts on the `NOT_FOUND` error.
pub const RESOURCE_NOT_FOUND_BODY: &str =
    r#"{"json":{"defined":false,"code":"NOT_FOUND","status":404,"message":"Resource not found"}}"#;
/// `BotSectionNameConflictError`.
pub const SECTION_NAME_CONFLICT_BODY: &str = r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"Section name already used"}}"#;
/// `SpaceDeletionInProgressError`.
pub const SPACE_DELETING_BODY: &str = r#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"Space deletion is already in progress"}}"#;

pub const BOT_SECTION_NAME_MAX_LENGTH: usize = 60;

/// One bot section in Node's `BotSectionSchema` field order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BotSection {
    pub id: String,
    pub name: String,
    pub position: i32,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

/// The validated `botSections.create` input for one actor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateSectionRequest {
    pub user_id: String,
    pub space_id: String,
    pub bot_id: Option<String>,
    pub group_id: Option<String>,
    /// Trimmed with JavaScript's whitespace set, before Node's write sanitization.
    pub name: String,
}

/// The validated `botSections.update` input for one actor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateSectionRequest {
    pub user_id: String,
    pub space_id: String,
    pub section_id: String,
    pub name: String,
    /// The raw input name had an unpaired surrogate, so Node's `existing.name === input.name`
    /// no-op comparison cannot match the repaired value.
    pub name_repaired: bool,
}

/// The validated `botSections.remove` input for one actor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoveSectionRequest {
    pub user_id: String,
    pub space_id: String,
    pub section_id: String,
}

/// What `botSections.remove` released.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RemovedSection {
    pub id: String,
    #[serde(rename = "releasedBots")]
    pub released_bots: i64,
    #[serde(rename = "releasedGroups")]
    pub released_groups: i64,
}

/// Why a section operation did not change anything.
#[derive(Debug)]
pub enum SectionError {
    /// The target or section is missing, invisible here, or belongs to another Space.
    NotFound,
    /// Another section in this Space already uses the new name.
    NameConflict,
    /// The Space is being deleted.
    SpaceDeleting,
    /// A row Node's update requires vanished between the read and the write.
    Internal,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for SectionError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

type ListFuture =
    Pin<Box<dyn Future<Output = Result<Vec<BotSection>, SectionError>> + Send + 'static>>;
type SectionFuture =
    Pin<Box<dyn Future<Output = Result<BotSection, SectionError>> + Send + 'static>>;
type RemoveFuture =
    Pin<Box<dyn Future<Output = Result<RemovedSection, SectionError>> + Send + 'static>>;

type ListSections = dyn Fn(String, String) -> ListFuture + Send + Sync;
type CreateSection = dyn Fn(CreateSectionRequest) -> SectionFuture + Send + Sync;
type UpdateSection = dyn Fn(UpdateSectionRequest) -> SectionFuture + Send + Sync;
type RemoveSection = dyn Fn(RemoveSectionRequest) -> RemoveFuture + Send + Sync;

/// The four deferred section operations. The seam keeps route tests independent of PostgreSQL.
#[derive(Clone)]
pub struct SectionStore {
    list: Arc<ListSections>,
    create: Arc<CreateSection>,
    update: Arc<UpdateSection>,
    remove: Arc<RemoveSection>,
}

impl SectionStore {
    pub fn new<L, LF, C, CF, U, UF, R, RF>(list: L, create: C, update: U, remove: R) -> Self
    where
        L: Fn(String, String) -> LF + Send + Sync + 'static,
        LF: Future<Output = Result<Vec<BotSection>, SectionError>> + Send + 'static,
        C: Fn(CreateSectionRequest) -> CF + Send + Sync + 'static,
        CF: Future<Output = Result<BotSection, SectionError>> + Send + 'static,
        U: Fn(UpdateSectionRequest) -> UF + Send + Sync + 'static,
        UF: Future<Output = Result<BotSection, SectionError>> + Send + 'static,
        R: Fn(RemoveSectionRequest) -> RF + Send + Sync + 'static,
        RF: Future<Output = Result<RemovedSection, SectionError>> + Send + 'static,
    {
        Self {
            list: Arc::new(move |space_id, user_id| Box::pin(list(space_id, user_id))),
            create: Arc::new(move |request| Box::pin(create(request))),
            update: Arc::new(move |request| Box::pin(update(request))),
            remove: Arc::new(move |request| Box::pin(remove(request))),
        }
    }

    /// Runs against the shared pool. Every operation is tenant-scoped, so no bypass key is used.
    pub fn from_pool(pool: PgPool) -> Self {
        Self::new(
            {
                let pool = pool.clone();
                move |space_id, user_id| {
                    let pool = pool.clone();
                    async move { list_on_pool(&pool, &space_id, &user_id).await }
                }
            },
            {
                let pool = pool.clone();
                move |request| {
                    let pool = pool.clone();
                    async move { create_on_pool(&pool, request).await }
                }
            },
            {
                let pool = pool.clone();
                move |request| {
                    let pool = pool.clone();
                    async move { update_on_pool(&pool, request).await }
                }
            },
            move |request| {
                let pool = pool.clone();
                async move { remove_on_pool(&pool, request).await }
            },
        )
    }

    pub async fn list(
        &self,
        space_id: &str,
        user_id: &str,
    ) -> Result<Vec<BotSection>, SectionError> {
        (self.list)(space_id.to_string(), user_id.to_string()).await
    }

    pub async fn create(&self, request: CreateSectionRequest) -> Result<BotSection, SectionError> {
        (self.create)(request).await
    }

    pub async fn update(&self, request: UpdateSectionRequest) -> Result<BotSection, SectionError> {
        (self.update)(request).await
    }

    pub async fn remove_section(
        &self,
        request: RemoveSectionRequest,
    ) -> Result<RemovedSection, SectionError> {
        (self.remove)(request).await
    }
}

#[derive(Clone)]
pub struct BotSectionsState {
    auth: Arc<AuthClient>,
    web_origin: WebOrigin,
    body_limit: u64,
    too_large_body: Arc<[u8]>,
    sections: SectionStore,
    roster: Option<RosterSignal>,
}

impl BotSectionsState {
    pub fn new(
        auth: AuthClient,
        config: &Config,
        sections: SectionStore,
        roster: Option<RosterSignal>,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            config.web_origin.clone(),
            config.rpc_body_limit(),
            config.max_upload_size_mib(),
            sections,
            roster,
        )
    }

    pub fn with_limits(
        auth: AuthClient,
        web_origin: &str,
        body_limit: u64,
        upload_mib: u64,
        sections: SectionStore,
        roster: Option<RosterSignal>,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            WebOrigin::parse(web_origin)?,
            body_limit,
            upload_mib,
            sections,
            roster,
        )
    }

    fn with_web_origin(
        auth: AuthClient,
        web_origin: WebOrigin,
        body_limit: u64,
        upload_mib: u64,
        sections: SectionStore,
        roster: Option<RosterSignal>,
    ) -> Result<Self, ConfigError> {
        Ok(Self {
            auth: Arc::new(auth),
            web_origin,
            body_limit,
            too_large_body: Arc::from(rpc::too_large_body(upload_mib)),
            sections,
            roster,
        })
    }
}

pub fn router(state: BotSectionsState) -> Router {
    Router::new()
        .route(BOT_SECTIONS_LIST_PATH, post(list_route))
        .route(BOT_SECTIONS_CREATE_PATH, post(create_route))
        .route(BOT_SECTIONS_UPDATE_PATH, post(update_route))
        .route(BOT_SECTIONS_REMOVE_PATH, post(remove_route))
        .method_not_allowed_fallback(not_found)
        .with_state(state)
}

/// These routes publish Node's roster signal, so they mount only when the deployment configured
/// both the session verifier and the roster bridge. A self-host with only the auth token keeps
/// every other auth route and leaves these four off rather than restoring the stale-sidebar bug.
pub fn routes_configured(config: &Config) -> bool {
    config.auth_sidecar_token.is_some() && config.notifications_token.is_some()
}

async fn list_route(State(state): State<BotSectionsState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match &reply.outcome {
        SessionOutcome::Actor {
            user_id, space_id, ..
        } => match read_body(&state, request, &incoming).await {
            Ok(body) => match body.decoded {
                rpc::Decoded::Malformed => malformed_response(),
                _ => match state.sections.list(space_id, user_id).await {
                    Ok(sections) => match sections_body(&sections) {
                        Ok(body) => rpc::json_response(StatusCode::OK, &body),
                        Err(_) => internal_error_response(),
                    },
                    Err(error) => section_error_response(error),
                },
            },
            Err(response) => *response,
        },
        outcome => rpc::refusal(outcome, &reply),
    };
    rpc::decorate(&mut response, &state.web_origin, &incoming, &reply);
    response
}

async fn create_route(State(state): State<BotSectionsState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match &reply.outcome {
        SessionOutcome::Actor {
            user_id, space_id, ..
        } => match read_body(&state, request, &incoming).await {
            Ok(body) => match body.decoded {
                rpc::Decoded::Malformed => malformed_response(),
                decoded => match parse_create(decoded.value()) {
                    Ok(input) => {
                        let request = CreateSectionRequest {
                            user_id: user_id.clone(),
                            space_id: space_id.clone(),
                            bot_id: input.bot_id,
                            group_id: input.group_id,
                            name: input.name,
                        };
                        match state.sections.create(request).await {
                            Ok(section) => {
                                publish_roster(&state, space_id).await;
                                section_body_response(&section)
                            }
                            Err(error) => section_error_response(error),
                        }
                    }
                    Err(body) => rpc::json_response(StatusCode::BAD_REQUEST, &body),
                },
            },
            Err(response) => *response,
        },
        outcome => rpc::refusal(outcome, &reply),
    };
    rpc::decorate(&mut response, &state.web_origin, &incoming, &reply);
    response
}

async fn update_route(State(state): State<BotSectionsState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match &reply.outcome {
        SessionOutcome::Actor {
            user_id, space_id, ..
        } => match read_body(&state, request, &incoming).await {
            Ok(body) => {
                let rpc::DecodedBody { decoded, repaired } = body;
                match decoded {
                    rpc::Decoded::Malformed => malformed_response(),
                    decoded => match parse_update(decoded.value(), &repaired) {
                        Ok(input) => {
                            let request = UpdateSectionRequest {
                                user_id: user_id.clone(),
                                space_id: space_id.clone(),
                                section_id: input.section_id,
                                name: input.name,
                                name_repaired: input.name_repaired,
                            };
                            match state.sections.update(request).await {
                                Ok(section) => {
                                    publish_roster(&state, space_id).await;
                                    section_body_response(&section)
                                }
                                Err(error) => section_error_response(error),
                            }
                        }
                        Err(body) => rpc::json_response(StatusCode::BAD_REQUEST, &body),
                    },
                }
            }
            Err(response) => *response,
        },
        outcome => rpc::refusal(outcome, &reply),
    };
    rpc::decorate(&mut response, &state.web_origin, &incoming, &reply);
    response
}

async fn remove_route(State(state): State<BotSectionsState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match &reply.outcome {
        SessionOutcome::Actor {
            user_id, space_id, ..
        } => match read_body(&state, request, &incoming).await {
            Ok(body) => match body.decoded {
                rpc::Decoded::Malformed => malformed_response(),
                decoded => match parse_remove(decoded.value()) {
                    Ok(input) => {
                        let request = RemoveSectionRequest {
                            user_id: user_id.clone(),
                            space_id: space_id.clone(),
                            section_id: input.section_id,
                        };
                        match state.sections.remove_section(request).await {
                            Ok(removed) => {
                                publish_roster(&state, space_id).await;
                                match removed_body(&removed) {
                                    Ok(body) => rpc::json_response(StatusCode::OK, &body),
                                    Err(_) => internal_error_response(),
                                }
                            }
                            Err(error) => section_error_response(error),
                        }
                    }
                    Err(body) => rpc::json_response(StatusCode::BAD_REQUEST, &body),
                },
            },
            Err(response) => *response,
        },
        outcome => rpc::refusal(outcome, &reply),
    };
    rpc::decorate(&mut response, &state.web_origin, &incoming, &reply);
    response
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// Publishes the roster change Node's middleware publishes for the same RPC. The write has already
/// committed; a failed or slow publish never changes the response.
async fn publish_roster(state: &BotSectionsState, space_id: &str) {
    if let Some(roster) = &state.roster {
        roster.publish(space_id).await;
    }
}

/// Reads Node's signed-in body ceiling, then decodes the oRPC envelope.
async fn read_body(
    state: &BotSectionsState,
    request: Request,
    incoming: &axum::http::HeaderMap,
) -> Result<rpc::DecodedBody, Box<Response>> {
    match rpc::read_limited_body(request, state.body_limit).await {
        Ok(body) => Ok(rpc::decode_body_with_repairs(
            incoming.get(header::CONTENT_TYPE),
            &body,
        )),
        Err(_) => Err(Box::new(rpc::json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            &state.too_large_body,
        ))),
    }
}

fn malformed_response() -> Response {
    rpc::json_response(StatusCode::BAD_REQUEST, rpc::MALFORMED_BODY.as_bytes())
}

fn internal_error_response() -> Response {
    rpc::json_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        rpc::INTERNAL_SERVER_ERROR_BODY.as_bytes(),
    )
}

fn section_error_response(error: SectionError) -> Response {
    match error {
        SectionError::NotFound => {
            rpc::json_response(StatusCode::NOT_FOUND, RESOURCE_NOT_FOUND_BODY.as_bytes())
        }
        SectionError::NameConflict => {
            rpc::json_response(StatusCode::CONFLICT, SECTION_NAME_CONFLICT_BODY.as_bytes())
        }
        SectionError::SpaceDeleting => {
            rpc::json_response(StatusCode::CONFLICT, SPACE_DELETING_BODY.as_bytes())
        }
        SectionError::Internal => internal_error_response(),
        SectionError::Database(error) if is_database_outage(&error) => {
            rpc::database_unavailable_response()
        }
        SectionError::Database(_) => internal_error_response(),
    }
}

fn section_body_response(section: &BotSection) -> Response {
    match section_body(section) {
        Ok(body) => rpc::json_response(StatusCode::OK, &body),
        Err(_) => internal_error_response(),
    }
}

/// The exact success body Node's oRPC handler writes for the list procedure.
pub fn sections_body(sections: &[BotSection]) -> Result<Vec<u8>, serde_json::Error> {
    #[derive(Serialize)]
    struct Body<'a> {
        json: &'a [BotSection],
    }
    serde_json::to_vec(&Body { json: sections })
}

/// The exact success body for one created or renamed section.
pub fn section_body(section: &BotSection) -> Result<Vec<u8>, serde_json::Error> {
    #[derive(Serialize)]
    struct Body<'a> {
        json: &'a BotSection,
    }
    serde_json::to_vec(&Body { json: section })
}

/// The exact success body for a removed section.
pub fn removed_body(removed: &RemovedSection) -> Result<Vec<u8>, serde_json::Error> {
    #[derive(Serialize)]
    struct Body<'a> {
        json: &'a RemovedSection,
    }
    serde_json::to_vec(&Body { json: removed })
}

struct ParsedCreate {
    bot_id: Option<String>,
    group_id: Option<String>,
    name: String,
}

struct ParsedUpdate {
    section_id: String,
    name: String,
    name_repaired: bool,
}

struct ParsedRemove {
    section_id: String,
}

/// Node's `threadTarget.safeExtend({ name: BotSectionName })` validation. The object shape runs
/// first; the exactly-one-target refinement only runs when every provided field had the right
/// type, which is why a non-string id reports its type issue alone.
fn parse_create(input: Option<&Value>) -> Result<ParsedCreate, Vec<u8>> {
    let Some(object) = input.and_then(Value::as_object) else {
        return Err(rpc::validation_body(&[rpc::expected_object(
            rpc::json_type(input),
        )]));
    };
    let mut issues = Vec::new();
    let mut type_failed = false;
    let bot_id = parse_optional_id(object.get("botId"), "botId", &mut issues, &mut type_failed);
    let group_id = parse_optional_id(
        object.get("groupId"),
        "groupId",
        &mut issues,
        &mut type_failed,
    );
    let name = parse_name(object.get("name"), &mut issues, &mut type_failed);
    if !type_failed && bot_id.is_some() == group_id.is_some() {
        issues.push(target_count_issue());
    }
    match (bot_id, group_id, name) {
        (Some(bot_id), None, Some(name)) if issues.is_empty() => Ok(ParsedCreate {
            bot_id: Some(bot_id),
            group_id: None,
            name,
        }),
        (None, Some(group_id), Some(name)) if issues.is_empty() => Ok(ParsedCreate {
            bot_id: None,
            group_id: Some(group_id),
            name,
        }),
        _ => Err(rpc::validation_body(&issues)),
    }
}

/// Node's `z.object({ sectionId: Id, name: BotSectionName })` validation, in key order.
fn parse_update(
    input: Option<&Value>,
    repaired: &[rpc::RepairedString],
) -> Result<ParsedUpdate, Vec<u8>> {
    let Some(object) = input.and_then(Value::as_object) else {
        return Err(rpc::validation_body(&[rpc::expected_object(
            rpc::json_type(input),
        )]));
    };
    let mut issues = Vec::new();
    let mut type_failed = false;
    let section_id = parse_id(
        object.get("sectionId"),
        "sectionId",
        &mut issues,
        &mut type_failed,
    );
    let name = parse_name(object.get("name"), &mut issues, &mut type_failed);
    let name_repaired = name
        .as_deref()
        .is_some_and(|name| repaired_name(repaired, name));
    match (section_id, name) {
        (Some(section_id), Some(name)) if issues.is_empty() => Ok(ParsedUpdate {
            section_id,
            name,
            name_repaired,
        }),
        _ => Err(rpc::validation_body(&issues)),
    }
}

/// Only a repaired `json.name` changes Node's same-name comparison. A repaired id, key, or ignored
/// unknown value is not part of that comparison, so it must not take the lock path.
fn repaired_name(repaired: &[rpc::RepairedString], name: &str) -> bool {
    repaired.iter().any(|entry| {
        matches!(
            entry.path.as_slice(),
            [rpc::JsonPathSegment::Key(json), rpc::JsonPathSegment::Key(field)]
                if json == "json" && field == "name"
        ) && js_trim(&entry.value) == name
    })
}

/// Node's `z.object({ sectionId: Id })` validation.
fn parse_remove(input: Option<&Value>) -> Result<ParsedRemove, Vec<u8>> {
    let Some(object) = input.and_then(Value::as_object) else {
        return Err(rpc::validation_body(&[rpc::expected_object(
            rpc::json_type(input),
        )]));
    };
    let mut issues = Vec::new();
    let mut type_failed = false;
    let section_id = parse_id(
        object.get("sectionId"),
        "sectionId",
        &mut issues,
        &mut type_failed,
    );
    match section_id {
        Some(section_id) if issues.is_empty() => Ok(ParsedRemove { section_id }),
        _ => Err(rpc::validation_body(&issues)),
    }
}

/// One optional target `Id`: absent is fine, a non-empty string is accepted, and everything else
/// is a type issue. A type issue stops Node's refinement from running.
fn parse_optional_id(
    value: Option<&Value>,
    key: &'static str,
    issues: &mut Vec<rpc::Issue>,
    type_failed: &mut bool,
) -> Option<String> {
    match value {
        None => None,
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::String(_)) => {
            issues.push(rpc::too_small(
                "string",
                1,
                vec![rpc::PathSegment::Key(key)],
                "characters",
            ));
            None
        }
        Some(other) => {
            *type_failed = true;
            issues.push(rpc::invalid_type(
                "string",
                rpc::json_type(Some(other)),
                vec![rpc::PathSegment::Key(key)],
            ));
            None
        }
    }
}

/// One `Id` field: a non-empty string. A type mismatch is remembered because it stops Node's
/// refinement from running.
fn parse_id(
    value: Option<&Value>,
    key: &'static str,
    issues: &mut Vec<rpc::Issue>,
    type_failed: &mut bool,
) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::String(_)) => {
            issues.push(rpc::too_small(
                "string",
                1,
                vec![rpc::PathSegment::Key(key)],
                "characters",
            ));
            None
        }
        other => {
            *type_failed = true;
            issues.push(rpc::invalid_type(
                "string",
                rpc::json_type(other),
                vec![rpc::PathSegment::Key(key)],
            ));
            None
        }
    }
}

/// Node's `z.string().trim().min(1).max(60)`: JavaScript trim, then a code-point count.
fn parse_name(
    value: Option<&Value>,
    issues: &mut Vec<rpc::Issue>,
    type_failed: &mut bool,
) -> Option<String> {
    let Some(Value::String(text)) = value else {
        *type_failed = true;
        issues.push(rpc::invalid_type(
            "string",
            rpc::json_type(value),
            vec![rpc::PathSegment::Key("name")],
        ));
        return None;
    };
    let trimmed = js_trim(text);
    let length = trimmed.chars().count();
    if length == 0 {
        issues.push(rpc::too_small(
            "string",
            1,
            vec![rpc::PathSegment::Key("name")],
            "characters",
        ));
        return None;
    }
    if length > BOT_SECTION_NAME_MAX_LENGTH {
        issues.push(rpc::too_big(
            "string",
            BOT_SECTION_NAME_MAX_LENGTH as u64,
            vec![rpc::PathSegment::Key("name")],
            "characters",
        ));
        return None;
    }
    Some(trimmed.to_string())
}

fn target_count_issue() -> rpc::Issue {
    rpc::custom(
        vec![rpc::PathSegment::Key("botId")],
        "Provide exactly one of botId or groupId".to_string(),
    )
}

/// JavaScript's `String.prototype.trim()` whitespace and line terminals. NEL (U+0085) is not
/// included, which is why a name wrapped in it keeps the character.
fn js_trim(value: &str) -> &str {
    value.trim_matches(is_js_whitespace)
}

fn is_js_whitespace(ch: char) -> bool {
    matches!(ch, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

/// Node's write sanitization for a name-like field: NUL and unpaired surrogates become U+FFFD,
/// then the bidirectional controls `stripDirectionalControls` names are removed. Rust strings
/// cannot hold an unpaired surrogate, so only NUL and the controls can appear here.
fn sanitize_name(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch == '\0' {
            out.push('\u{fffd}');
        } else if !is_directional_control(ch) {
            out.push(ch);
        }
    }
    out
}

fn is_directional_control(ch: char) -> bool {
    matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

const TENANT_CONTEXT: &str = r#"SELECT set_config('app.space_id', $1, true),
       set_config('app.user_id', $2, true),
       set_config('app.rls_bypass', 'off', true),
       set_config('app.rls_bypass_key', '', true),
       set_config('app.vault_access_version', '1', true)"#;

const FIND_BOT: &str = r#"SELECT "id" FROM "bots" WHERE "id" = $1 AND "spaceId" = $2 AND "archivedAt" IS NULL LIMIT 1"#;
const FIND_GROUP: &str = r#"SELECT "id" FROM "chat_groups"
WHERE "id" = $1 AND "spaceId" = $2 AND "archivedAt" IS NULL LIMIT 1"#;

/// Node's `lockSpaceForContentCreation`: the same advisory transaction lock Node takes.
const LOCK_SPACE: &str = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";

const MEMBERSHIP_DELETING: &str = r#"SELECT (s."deletingAt" IS NOT NULL) AS deleting
FROM "space_members" m
JOIN "spaces" s ON s."id" = m."spaceId"
WHERE m."spaceId" = $1 AND m."userId" = $2
LIMIT 1"#;

const LIST_SECTIONS: &str = r#"SELECT "id", "name", "position",
       to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at,
       to_char("updatedAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS updated_at
FROM "bot_sections"
WHERE "spaceId" = $1
ORDER BY "position" ASC, "createdAt" ASC"#;

const SECTION_BY_NAME: &str = r#"SELECT "id", "name", "position",
       to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at,
       to_char("updatedAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS updated_at
FROM "bot_sections"
WHERE "spaceId" = $1 AND "name" = $2
ORDER BY "position" ASC, "createdAt" ASC
LIMIT 1"#;

const SECTION_BY_ID: &str = r#"SELECT "id", "name", "position",
       to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at,
       to_char("updatedAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS updated_at
FROM "bot_sections"
WHERE "id" = $1 AND "spaceId" = $2
LIMIT 1"#;

const MAX_POSITION: &str =
    r#"SELECT MAX("position") AS "max" FROM "bot_sections" WHERE "spaceId" = $1"#;

/// Prisma binds the same client-side `Date` for both timestamps; one `clock_timestamp()` value
/// does the same. It is truncated, not rounded, so the stored value matches a JS millisecond.
const INSERT_SECTION: &str = r#"WITH ts AS (SELECT date_trunc('milliseconds', clock_timestamp()) AS at)
INSERT INTO "bot_sections" ("id", "spaceId", "userId", "name", "position", "createdAt", "updatedAt")
SELECT $1, $2, $3, $4, $5, ts.at, ts.at FROM ts
RETURNING "id", "name", "position",
          to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at,
          to_char("updatedAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS updated_at"#;

const SET_BOT_SECTION: &str = r#"UPDATE "bots"
SET "sectionId" = $1, "updatedAt" = date_trunc('milliseconds', clock_timestamp())
WHERE "id" = $2"#;
const SET_GROUP_SECTION: &str = r#"UPDATE "chat_groups"
SET "sectionId" = $1, "updatedAt" = date_trunc('milliseconds', clock_timestamp())
WHERE "id" = $2"#;

const NAME_TAKEN: &str = r#"SELECT "id" FROM "bot_sections"
WHERE "spaceId" = $1 AND "name" = $2 AND "id" <> $3
LIMIT 1"#;

const UPDATE_SECTION: &str = r#"UPDATE "bot_sections"
SET "name" = $1, "updatedAt" = date_trunc('milliseconds', clock_timestamp())
WHERE "id" = $2
RETURNING "id", "name", "position",
          to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at,
          to_char("updatedAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS updated_at"#;

/// The row lock Node takes before counting, so a concurrent move into the section waits.
const LOCK_SECTION: &str =
    r#"SELECT "id" FROM "bot_sections" WHERE "id" = $1 AND "spaceId" = $2 FOR UPDATE"#;
const COUNT_BOTS: &str = r#"SELECT COUNT(*)::int8 AS "count" FROM "bots" WHERE "sectionId" = $1"#;
const COUNT_GROUPS: &str =
    r#"SELECT COUNT(*)::int8 AS "count" FROM "chat_groups" WHERE "sectionId" = $1"#;
const DELETE_SECTION: &str = r#"DELETE FROM "bot_sections" WHERE "id" = $1"#;

struct SectionRow {
    id: String,
    name: String,
    position: i32,
    created_at: String,
    updated_at: String,
}

impl sqlx::FromRow<'_, sqlx::postgres::PgRow> for SectionRow {
    fn from_row(row: &sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row;
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            position: row.try_get("position")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
}

impl From<SectionRow> for BotSection {
    fn from(row: SectionRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            position: row.position,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

async fn list_on_pool(
    pool: &PgPool,
    space_id: &str,
    user_id: &str,
) -> Result<Vec<BotSection>, SectionError> {
    let mut transaction = begin(pool, space_id, user_id).await?;
    let result = list_rows(&mut transaction, space_id).await;
    finish(transaction, result).await
}

async fn create_on_pool(
    pool: &PgPool,
    request: CreateSectionRequest,
) -> Result<BotSection, SectionError> {
    let mut transaction = begin(pool, &request.space_id, &request.user_id).await?;
    let result = create_in(&mut transaction, &request).await;
    finish(transaction, result).await
}

async fn update_on_pool(
    pool: &PgPool,
    request: UpdateSectionRequest,
) -> Result<BotSection, SectionError> {
    let mut transaction = begin(pool, &request.space_id, &request.user_id).await?;
    let result = update_in(&mut transaction, &request).await;
    finish(transaction, result).await
}

async fn remove_on_pool(
    pool: &PgPool,
    request: RemoveSectionRequest,
) -> Result<RemovedSection, SectionError> {
    let mut transaction = begin(pool, &request.space_id, &request.user_id).await?;
    let result = remove_in(&mut transaction, &request).await;
    finish(transaction, result).await
}

/// Opens the transaction and sets the actor's tenant context transaction-locally.
async fn begin(
    pool: &PgPool,
    space_id: &str,
    user_id: &str,
) -> Result<Transaction<'static, Postgres>, SectionError> {
    let mut transaction = pool.begin().await?;
    sqlx::query(TENANT_CONTEXT)
        .bind(space_id)
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
    Ok(transaction)
}

async fn finish<T>(
    transaction: Transaction<'static, Postgres>,
    result: Result<T, SectionError>,
) -> Result<T, SectionError> {
    match result {
        Ok(value) => {
            transaction.commit().await?;
            Ok(value)
        }
        Err(error) => {
            let _ = transaction.rollback().await;
            Err(error)
        }
    }
}

async fn list_rows(
    transaction: &mut Transaction<'_, Postgres>,
    space_id: &str,
) -> Result<Vec<BotSection>, SectionError> {
    let rows = sqlx::query_as::<_, SectionRow>(LIST_SECTIONS)
        .bind(space_id)
        .fetch_all(&mut **transaction)
        .await?;
    Ok(rows.into_iter().map(BotSection::from).collect())
}

async fn create_in(
    transaction: &mut Transaction<'_, Postgres>,
    request: &CreateSectionRequest,
) -> Result<BotSection, SectionError> {
    let target = target_exists(transaction, request).await?;
    if !target {
        return Err(SectionError::NotFound);
    }

    lock_space(transaction, &request.space_id, &request.user_id).await?;

    // Node looks the name up as sent; sanitization happens only on the write.
    if let Some(section) = section_by_name(transaction, &request.space_id, &request.name).await? {
        file_target(transaction, request, &section.id).await?;
        return Ok(section);
    }

    let max: Option<i32> = sqlx::query_scalar(MAX_POSITION)
        .bind(&request.space_id)
        .fetch_one(&mut **transaction)
        .await?;
    let row = SectionRow {
        id: new_section_id(now_millis()),
        name: sanitize_name(&request.name),
        position: max.map_or(0, |value| value.saturating_add(1)),
        created_at: String::new(),
        updated_at: String::new(),
    };
    let created = sqlx::query_as::<_, SectionRow>(INSERT_SECTION)
        .bind(&row.id)
        .bind(&request.space_id)
        .bind(&request.user_id)
        .bind(&row.name)
        .bind(row.position)
        .fetch_one(&mut **transaction)
        .await?;
    let section = BotSection::from(created);
    file_target(transaction, request, &section.id).await?;
    Ok(section)
}

async fn target_exists(
    transaction: &mut Transaction<'_, Postgres>,
    request: &CreateSectionRequest,
) -> Result<bool, SectionError> {
    let found = match (&request.bot_id, &request.group_id) {
        (Some(bot_id), None) => {
            sqlx::query_scalar::<_, String>(FIND_BOT)
                .bind(bot_id)
                .bind(&request.space_id)
                .fetch_optional(&mut **transaction)
                .await?
        }
        (None, Some(group_id)) => {
            sqlx::query_scalar::<_, String>(FIND_GROUP)
                .bind(group_id)
                .bind(&request.space_id)
                .fetch_optional(&mut **transaction)
                .await?
        }
        // The route's validation makes this unreachable; treat it as no target rather than guess.
        _ => None,
    };
    Ok(found.is_some())
}

async fn file_target(
    transaction: &mut Transaction<'_, Postgres>,
    request: &CreateSectionRequest,
    section_id: &str,
) -> Result<(), SectionError> {
    let updated = match (&request.bot_id, &request.group_id) {
        (Some(bot_id), None) => sqlx::query(SET_BOT_SECTION)
            .bind(section_id)
            .bind(bot_id)
            .execute(&mut **transaction)
            .await?
            .rows_affected(),
        (None, Some(group_id)) => sqlx::query(SET_GROUP_SECTION)
            .bind(section_id)
            .bind(group_id)
            .execute(&mut **transaction)
            .await?
            .rows_affected(),
        _ => 0,
    };
    // Prisma's update throws when the row vanished between the read and the write.
    if updated == 0 {
        return Err(SectionError::Internal);
    }
    Ok(())
}

async fn update_in(
    transaction: &mut Transaction<'_, Postgres>,
    request: &UpdateSectionRequest,
) -> Result<BotSection, SectionError> {
    let Some(existing) = section_by_id(transaction, &request.space_id, &request.section_id).await?
    else {
        return Err(SectionError::NotFound);
    };
    // Node compares the raw in-memory input name; a repaired lone surrogate can never equal a
    // stored U+FFFD, so it must take the lock and the conflict lookup like Node does.
    if !request.name_repaired && existing.name == request.name {
        return Ok(existing);
    }

    lock_space(transaction, &request.space_id, &request.user_id).await?;

    // Node's filter uses the raw trimmed name; only the write is sanitized.
    let taken = sqlx::query_scalar::<_, String>(NAME_TAKEN)
        .bind(&request.space_id)
        .bind(&request.name)
        .bind(&existing.id)
        .fetch_optional(&mut **transaction)
        .await?;
    if taken.is_some() {
        return Err(SectionError::NameConflict);
    }

    let row = sqlx::query_as::<_, SectionRow>(UPDATE_SECTION)
        .bind(sanitize_name(&request.name))
        .bind(&existing.id)
        .fetch_optional(&mut **transaction)
        .await?;
    // Prisma's update throws when the row vanished between the read and the write.
    row.map(BotSection::from).ok_or(SectionError::Internal)
}

async fn remove_in(
    transaction: &mut Transaction<'_, Postgres>,
    request: &RemoveSectionRequest,
) -> Result<RemovedSection, SectionError> {
    let locked = sqlx::query_scalar::<_, String>(LOCK_SECTION)
        .bind(&request.section_id)
        .bind(&request.space_id)
        .fetch_optional(&mut **transaction)
        .await?;
    if locked.is_none() {
        return Err(SectionError::NotFound);
    }

    let released_bots: i64 = sqlx::query_scalar(COUNT_BOTS)
        .bind(&request.section_id)
        .fetch_one(&mut **transaction)
        .await?;
    let released_groups: i64 = sqlx::query_scalar(COUNT_GROUPS)
        .bind(&request.section_id)
        .fetch_one(&mut **transaction)
        .await?;
    sqlx::query(DELETE_SECTION)
        .bind(&request.section_id)
        .execute(&mut **transaction)
        .await?;
    Ok(RemovedSection {
        id: request.section_id.clone(),
        released_bots,
        released_groups,
    })
}

/// Node's `lockSpaceForContentCreation`: the Space advisory lock, then the membership and
/// deletion check. It runs after the target or section lookup, as Node's does.
async fn lock_space(
    transaction: &mut Transaction<'_, Postgres>,
    space_id: &str,
    user_id: &str,
) -> Result<(), SectionError> {
    sqlx::query(LOCK_SPACE)
        .bind(space_id)
        .execute(&mut **transaction)
        .await?;
    let deleting = sqlx::query_scalar::<_, bool>(MEMBERSHIP_DELETING)
        .bind(space_id)
        .bind(user_id)
        .fetch_optional(&mut **transaction)
        .await?;
    match deleting {
        None => Err(SectionError::NotFound),
        Some(true) => Err(SectionError::SpaceDeleting),
        Some(false) => Ok(()),
    }
}

async fn section_by_name(
    transaction: &mut Transaction<'_, Postgres>,
    space_id: &str,
    name: &str,
) -> Result<Option<BotSection>, SectionError> {
    let row = sqlx::query_as::<_, SectionRow>(SECTION_BY_NAME)
        .bind(space_id)
        .bind(name)
        .fetch_optional(&mut **transaction)
        .await?;
    Ok(row.map(BotSection::from))
}

async fn section_by_id(
    transaction: &mut Transaction<'_, Postgres>,
    space_id: &str,
    section_id: &str,
) -> Result<Option<BotSection>, SectionError> {
    let row = sqlx::query_as::<_, SectionRow>(SECTION_BY_ID)
        .bind(section_id)
        .bind(space_id)
        .fetch_optional(&mut **transaction)
        .await?;
    Ok(row.map(BotSection::from))
}

// The id shape Prisma's `cuid()` default produces: `c`, 8 base36 time digits, 4 counter digits, 4
// process-fingerprint digits, and 8 random digits. Only the shape is contractual; ids are
// normalized in comparisons.
const ID_BLOCK: u32 = 36 * 36 * 36 * 36;
const ID_RANDOM: u64 = 36 * 36 * 36 * 36 * 36 * 36 * 36 * 36;

static COUNTER: AtomicU32 = AtomicU32::new(0);
static ID_SEED: OnceLock<(u32, u32)> = OnceLock::new();

fn new_section_id(now_ms: u64) -> String {
    let (counter_start, fingerprint) = *ID_SEED.get_or_init(|| {
        (
            rand::random::<u32>() % ID_BLOCK,
            rand::random::<u32>() % ID_BLOCK,
        )
    });
    let counter = counter_start.wrapping_add(COUNTER.fetch_add(1, Ordering::Relaxed)) % ID_BLOCK;
    let random = rand::random::<u64>() % ID_RANDOM;
    format!(
        "c{}{}{}{}",
        base36(now_ms, 8),
        base36(u64::from(counter), 4),
        base36(u64::from(fingerprint), 4),
        base36(random, 8)
    )
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// Lowercase base36, zero-padded to `width`; a wider value keeps its last `width` digits, as
/// Node's `padStart(8, "0").slice(-8)` time prefix does.
fn base36(mut value: u64, width: usize) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut buffer = [b'0'; 16];
    let mut start = buffer.len();
    while value > 0 && start > 0 {
        start -= 1;
        buffer[start] = DIGITS[(value % 36) as usize];
        value /= 36;
    }
    let text = std::str::from_utf8(&buffer[start..]).unwrap_or("0");
    let digits = if text.len() > width {
        &text[text.len() - width..]
    } else {
        text
    };
    let mut out = String::with_capacity(width);
    for _ in digits.len()..width {
        out.push('0');
    }
    out.push_str(digits);
    out
}

#[cfg(test)]
mod tests {
    use super::{
        BOT_SECTION_NAME_MAX_LENGTH, BotSection, RemovedSection, SectionError, base36, js_trim,
        new_section_id, parse_create, parse_remove, parse_update, removed_body, sanitize_name,
        section_body, sections_body,
    };
    use crate::rpc;
    use serde_json::json;

    const NOT_FOUND: &[u8] = br#"{"json":{"defined":false,"code":"NOT_FOUND","status":404,"message":"Resource not found"}}"#;
    const CONFLICT: &[u8] = br#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"Section name already used"}}"#;
    const OBJECT_UNDEFINED: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received undefined"}]}}}"#;
    const CUSTOM_TARGET: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"custom","message":"Provide exactly one of botId or groupId","path":["botId"]}]}}}"#;
    const EMPTY_NAME: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["name"],"message":"Too small: expected string to have >=1 characters"}]}}}"#;
    const LONG_NAME: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_big","maximum":60,"inclusive":true,"path":["name"],"message":"Too big: expected string to have <=60 characters"}]}}}"#;
    const EMPTY_TARGET_AND_CUSTOM: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["botId"],"message":"Too small: expected string to have >=1 characters"},{"code":"custom","message":"Provide exactly one of botId or groupId","path":["botId"]}]}}}"#;
    const NUM_TARGET: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["botId"],"message":"Invalid input: expected string, received number"}]}}}"#;

    fn section() -> BotSection {
        BotSection {
            id: "section-1".to_string(),
            name: "Work".to_string(),
            position: 2,
            created_at: "2026-01-01T00:00:00.123Z".to_string(),
            updated_at: "2026-01-02T03:04:05.678Z".to_string(),
        }
    }

    #[test]
    fn success_bodies_keep_node_field_order() {
        assert_eq!(
            sections_body(&[section()]).unwrap(),
            br#"{"json":[{"id":"section-1","name":"Work","position":2,"createdAt":"2026-01-01T00:00:00.123Z","updatedAt":"2026-01-02T03:04:05.678Z"}]}"#
        );
        assert_eq!(
            section_body(&section()).unwrap(),
            br#"{"json":{"id":"section-1","name":"Work","position":2,"createdAt":"2026-01-01T00:00:00.123Z","updatedAt":"2026-01-02T03:04:05.678Z"}}"#
        );
        assert_eq!(
            removed_body(&RemovedSection {
                id: "section-1".to_string(),
                released_bots: 2,
                released_groups: 1,
            })
            .unwrap(),
            br#"{"json":{"id":"section-1","releasedBots":2,"releasedGroups":1}}"#
        );
    }

    #[test]
    fn an_empty_list_is_the_empty_json_array() {
        assert_eq!(sections_body(&[]).unwrap(), br#"{"json":[]}"#);
    }

    #[test]
    fn error_bodies_are_node_envelopes() {
        assert_eq!(super::RESOURCE_NOT_FOUND_BODY.as_bytes(), NOT_FOUND);
        assert_eq!(super::SECTION_NAME_CONFLICT_BODY.as_bytes(), CONFLICT);
        assert_eq!(
            super::SPACE_DELETING_BODY.as_bytes(),
            br#"{"json":{"defined":false,"code":"CONFLICT","status":409,"message":"Space deletion is already in progress"}}"#
        );
        assert!(matches!(SectionError::NotFound, SectionError::NotFound));
    }

    #[test]
    fn create_validation_matches_node() {
        let cases: [(&str, Option<serde_json::Value>, &[u8]); 8] = [
            (
                "both targets",
                Some(json!({"botId":"b","groupId":"g","name":"ok"})),
                CUSTOM_TARGET,
            ),
            ("no target", Some(json!({"name":"ok"})), CUSTOM_TARGET),
            (
                "empty name",
                Some(json!({"botId":"b","name":""})),
                EMPTY_NAME,
            ),
            (
                "whitespace name",
                Some(json!({"botId":"b","name":" \t\u{feff}"})),
                EMPTY_NAME,
            ),
            (
                "long name",
                Some(json!({"botId":"b","name":"a".repeat(61)})),
                LONG_NAME,
            ),
            ("no envelope", None, OBJECT_UNDEFINED),
            (
                "empty bot id",
                Some(json!({"botId":"","name":"ok"})),
                EMPTY_TARGET_AND_CUSTOM,
            ),
            (
                "number bot id",
                Some(json!({"botId":5,"name":"ok"})),
                NUM_TARGET,
            ),
        ];
        for (label, value, expected) in cases {
            let body = parse_create(value.as_ref()).err().unwrap();
            assert_eq!(body, expected, "{label}");
        }
    }

    #[test]
    fn create_accepts_trimmed_names_and_astral_code_points() {
        let value = json!({"botId":"b","name":"\u{feff}  Work  "});
        let parsed = parse_create(Some(&value)).unwrap();
        assert_eq!(parsed.name, "Work");
        assert_eq!(parsed.bot_id.as_deref(), Some("b"));
        assert!(parsed.group_id.is_none());

        // Zod 4 measures code points, so 60 astral characters are exactly at the limit.
        let value = json!({"groupId":"g","name":"😀".repeat(60)});
        assert_eq!(parse_create(Some(&value)).unwrap().name.chars().count(), 60);
        let value = json!({"groupId":"g","name":"😀".repeat(61)});
        assert_eq!(parse_create(Some(&value)).err().unwrap(), LONG_NAME);
    }

    #[test]
    fn create_ignores_unknown_keys() {
        let value = json!({"botId":"b","name":"ok","extra":true,"name2":"other"});
        let parsed = parse_create(Some(&value)).unwrap();
        assert_eq!(parsed.name, "ok");
    }

    #[test]
    fn update_and_remove_validation_matches_node() {
        let values = [
            (
                "update empty section",
                json!({"sectionId":"","name":"ok"}),
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["sectionId"],"message":"Too small: expected string to have >=1 characters"}]}}}"#.as_slice(),
            ),
            (
                "update empty name",
                json!({"sectionId":"s","name":" "}),
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["name"],"message":"Too small: expected string to have >=1 characters"}]}}}"#.as_slice(),
            ),
            (
                "update both bad",
                json!({"sectionId":"","name":""}),
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["sectionId"],"message":"Too small: expected string to have >=1 characters"},{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["name"],"message":"Too small: expected string to have >=1 characters"}]}}}"#.as_slice(),
            ),
        ];
        for (label, value, expected) in values {
            assert_eq!(
                parse_update(Some(&value), &[]).err().unwrap(),
                expected,
                "{label}"
            );
        }
        assert_eq!(parse_update(None, &[]).err().unwrap(), OBJECT_UNDEFINED);
        assert_eq!(parse_remove(None).err().unwrap(), OBJECT_UNDEFINED);
        assert_eq!(
            parse_remove(Some(&json!({"sectionId":5}))).err().unwrap(),
            br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["sectionId"],"message":"Invalid input: expected string, received number"}]}}}"#
        );
        assert_eq!(
            parse_remove(Some(&json!({"sectionId":"s"})))
                .unwrap()
                .section_id,
            "s"
        );
    }

    #[test]
    fn only_a_repaired_json_name_sets_the_no_op_flag() {
        let name_path = vec![
            rpc::JsonPathSegment::Key("json".to_string()),
            rpc::JsonPathSegment::Key("name".to_string()),
        ];
        let extra_path = vec![
            rpc::JsonPathSegment::Key("json".to_string()),
            rpc::JsonPathSegment::Key("extra".to_string()),
        ];
        let repaired = |path: Vec<rpc::JsonPathSegment>, value: &str| rpc::RepairedString {
            path,
            value: value.to_string(),
        };

        let value = json!({"sectionId":"s","name":"\u{fffd}"});
        assert!(!parse_update(Some(&value), &[]).unwrap().name_repaired);
        assert!(
            parse_update(Some(&value), &[repaired(name_path.clone(), "\u{fffd}")])
                .unwrap()
                .name_repaired
        );
        // A repaired id or unknown-key value is not Node's same-name comparison.
        assert!(
            !parse_update(Some(&value), &[repaired(extra_path, "\u{fffd}")])
                .unwrap()
                .name_repaired
        );
        // The comparison is against the trimmed name, as Node's Zod transform delivers it.
        let value = json!({"sectionId":"s","name":" x "});
        assert!(
            parse_update(Some(&value), &[repaired(name_path, "\u{feff}x\u{feff}")])
                .unwrap()
                .name_repaired
        );
    }

    #[test]
    fn js_trim_uses_the_ecmascript_whitespace_set() {
        for (input, expected) in [
            ("\u{feff} x \u{feff}", "x"),
            ("\u{00a0}x\u{3000}", "x"),
            ("\u{0085}x\u{0085}", "\u{0085}x\u{0085}"),
            ("\u{2028}x\u{2029}", "x"),
            ("\u{180e}x\u{180e}", "\u{180e}x\u{180e}"),
        ] {
            assert_eq!(js_trim(input), expected, "{input:?}");
        }
        assert_eq!(BOT_SECTION_NAME_MAX_LENGTH, 60);
    }

    #[test]
    fn stored_names_drop_nul_and_directional_controls() {
        assert_eq!(sanitize_name("a\0b"), "a\u{fffd}b");
        assert_eq!(
            sanitize_name("a\u{061c}\u{200e}\u{200f}\u{202e}\u{2069}b"),
            "ab"
        );
        assert_eq!(sanitize_name("a\u{200d}b"), "a\u{200d}b");
    }

    #[test]
    fn generated_ids_keep_the_cuid_shape() {
        for _ in 0..100 {
            let id = new_section_id(1_792_000_000_000);
            assert_eq!(id.len(), 25, "{id}");
            assert!(id.starts_with('c'), "{id}");
            assert!(
                id.bytes()
                    .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase()),
                "{id}"
            );
        }
        assert_eq!(base36(1_792_000_000_000, 8), "mv8ej5ds");
        assert_eq!(base36(0, 4), "0000");
        assert_eq!(base36(u64::from(u32::MAX), 4).len(), 4);
    }

    #[test]
    fn decode_body_matches_orpc() {
        let json = axum::http::HeaderValue::from_static("application/json");
        assert!(matches!(
            rpc::decode_body(Some(&json), br#"{"json":{"botId":"b","name":"ok"}}"#),
            rpc::Decoded::Input(_)
        ));
        assert!(matches!(
            rpc::decode_body(Some(&json), b""),
            rpc::Decoded::Missing
        ));
        assert!(matches!(
            rpc::decode_body(Some(&json), b"null"),
            rpc::Decoded::Malformed
        ));
    }
}
