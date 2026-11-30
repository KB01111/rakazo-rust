//! `POST /rpc/approvalRules/{list,set,remove}`, behind Node's auth sidecar.
//!
//! The routes read and write the member's confirmation rules. Node stays authoritative: the
//! sidecar resolves the session, and Rust parses only the actor's `userId` and `spaceId`.
//!
//! A rule lives in one of two copies. An explicit `scope` wins; otherwise the
//! `space_setting_overrides` row for `setting = 'confirmations'` means the Space's copy and its
//! absence means the account's. Account rules are `user_action_approval_rules` rows owned by the
//! user; Space rules are `action_approval_rules` rows owned by the Space and created by the user.
//!
//! Every operation runs in one transaction with transaction-local tenant settings, exactly as
//! Node's repositories run inside `runAsTenant`. `set` and `remove` first lock the actor's
//! `space_members` row with `FOR UPDATE`, as Node's `lockSpaceSettings` does; no row is Node's
//! generic 500. `set` then takes the per-match advisory lock
//! `approval-rule:{owner}:{matchKind}:{lowercased matchValue}`, deletes any other rule on the same
//! match (case-insensitively) whose effect or exact spelling differs, and inserts the exact rule or
//! returns the row already there without changing its `createdAt`. `remove` deletes by id and owner
//! and answers ok even when nothing matched.
//!
//! This port keeps the settings rows and the response contract, and records Node's audit event
//! after a committed `set` or `remove` (never `list`) through the guarded private
//! `/internal/security-events` sidecar. Node's `authed` RPC middleware records the same event after
//! the handler returns:
//!
//! - `security_events` with `type = "approval.policy.changed"`, the actor's `userId` and `spaceId`,
//!   the request `ip` and `userAgent`, and metadata `{procedure:"approvalRules.set",effect,
//!   matchKind}` or `{procedure:"approvalRules.remove",id}`, plus the matching `security.event` log
//!   line.
//! - `audit_events` with `action = "approval.policy.changed"`, `actorType` user, `actorId`,
//!   `actorLabel` (the user's email), `spaceId`, `spaceName`, `organizationId`, a null target,
//!   `outcome` success, the request `ip` and `userAgent`, and the same metadata.
//!
//! Sanitization, key limits, content-key removal, bounded fields, and every actor/Space/organization
//! lookup stay in Node's existing `recordSecurityEvent`. The call happens after commit and a failure
//! never fails or rolls back the write. The routes mount only when both the auth and security-event
//! tokens are configured.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};

use crate::auth::{AuthClient, SessionOutcome};
use crate::config::{Config, ConfigError, WebOrigin};
use crate::db::is_database_outage;
use crate::ids::{new_cuid, now_millis};
use crate::js;
use crate::rpc;
use crate::security_events::{SecurityEvent, SecurityEventLog, request_ip, request_user_agent};

pub const APPROVAL_RULES_LIST_PATH: &str = "/rpc/approvalRules/list";
pub const APPROVAL_RULES_SET_PATH: &str = "/rpc/approvalRules/set";
pub const APPROVAL_RULES_REMOVE_PATH: &str = "/rpc/approvalRules/remove";

const EFFECTS: [&str; 3] = ["always_allow", "require_approval", "deny"];
const MATCH_KINDS: [&str; 3] = ["tool", "connector", "site"];
const SCOPES: [&str; 2] = ["account", "space"];

/// One approval rule in Node's `ActionApprovalRuleSchema` field order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ApprovalRule {
    pub id: String,
    pub effect: String,
    #[serde(rename = "matchKind")]
    pub match_kind: String,
    #[serde(rename = "matchValue")]
    pub match_value: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

/// Which copy a settings call acts on. Omitted means the Space's override if it has one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsScope {
    Account,
    Space,
}

/// The validated `approvalRules.set` input for one actor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetRuleRequest {
    pub user_id: String,
    pub space_id: String,
    pub scope: Option<SettingsScope>,
    pub effect: &'static str,
    pub match_kind: &'static str,
    /// Trimmed with JavaScript's whitespace set.
    pub match_value: String,
}

/// The validated `approvalRules.remove` input for one actor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoveRuleRequest {
    pub user_id: String,
    pub space_id: String,
    pub scope: Option<SettingsScope>,
    pub id: String,
}

/// Why an approval-rule operation did not change anything.
#[derive(Debug)]
pub enum RuleError {
    /// The actor has no membership row in the Space, Node's `Space membership not found`, or a
    /// row Node's write requires vanished between the read and the write.
    Internal,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for RuleError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

type ListFuture =
    Pin<Box<dyn Future<Output = Result<Vec<ApprovalRule>, RuleError>> + Send + 'static>>;
type RuleFuture = Pin<Box<dyn Future<Output = Result<ApprovalRule, RuleError>> + Send + 'static>>;
type RemoveFuture = Pin<Box<dyn Future<Output = Result<(), RuleError>> + Send + 'static>>;

type ListRules = dyn Fn(String, String, Option<SettingsScope>) -> ListFuture + Send + Sync;
type SetRule = dyn Fn(SetRuleRequest) -> RuleFuture + Send + Sync;
type RemoveRule = dyn Fn(RemoveRuleRequest) -> RemoveFuture + Send + Sync;

/// The three deferred operations. The seam keeps route tests independent of PostgreSQL.
#[derive(Clone)]
pub struct ApprovalRuleStore {
    list: Arc<ListRules>,
    set: Arc<SetRule>,
    remove: Arc<RemoveRule>,
}

impl ApprovalRuleStore {
    pub fn new<L, LF, S, SF, R, RF>(list: L, set: S, remove: R) -> Self
    where
        L: Fn(String, String, Option<SettingsScope>) -> LF + Send + Sync + 'static,
        LF: Future<Output = Result<Vec<ApprovalRule>, RuleError>> + Send + 'static,
        S: Fn(SetRuleRequest) -> SF + Send + Sync + 'static,
        SF: Future<Output = Result<ApprovalRule, RuleError>> + Send + 'static,
        R: Fn(RemoveRuleRequest) -> RF + Send + Sync + 'static,
        RF: Future<Output = Result<(), RuleError>> + Send + 'static,
    {
        Self {
            list: Arc::new(move |space_id, user_id, scope| {
                Box::pin(list(space_id, user_id, scope))
            }),
            set: Arc::new(move |request| Box::pin(set(request))),
            remove: Arc::new(move |request| Box::pin(remove(request))),
        }
    }

    /// Runs against the shared pool. Every operation is tenant-scoped, so no bypass key is used.
    pub fn from_pool(pool: PgPool) -> Self {
        Self::new(
            {
                let pool = pool.clone();
                move |space_id, user_id, scope| {
                    let pool = pool.clone();
                    async move { list_on_pool(&pool, &space_id, &user_id, scope).await }
                }
            },
            {
                let pool = pool.clone();
                move |request| {
                    let pool = pool.clone();
                    async move { set_on_pool(&pool, request).await }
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
        scope: Option<SettingsScope>,
    ) -> Result<Vec<ApprovalRule>, RuleError> {
        (self.list)(space_id.to_string(), user_id.to_string(), scope).await
    }

    pub async fn set(&self, request: SetRuleRequest) -> Result<ApprovalRule, RuleError> {
        (self.set)(request).await
    }

    pub async fn remove(&self, request: RemoveRuleRequest) -> Result<(), RuleError> {
        (self.remove)(request).await
    }
}

#[derive(Clone)]
pub struct ApprovalRulesState {
    auth: Arc<AuthClient>,
    web_origin: WebOrigin,
    body_limit: u64,
    too_large_body: Arc<[u8]>,
    rules: ApprovalRuleStore,
    security_events: Option<SecurityEventLog>,
}

impl ApprovalRulesState {
    pub fn new(
        auth: AuthClient,
        config: &Config,
        rules: ApprovalRuleStore,
        security_events: Option<SecurityEventLog>,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            config.web_origin.clone(),
            config.rpc_body_limit(),
            config.max_upload_size_mib(),
            rules,
            security_events,
        )
    }

    pub fn with_limits(
        auth: AuthClient,
        web_origin: &str,
        body_limit: u64,
        upload_mib: u64,
        rules: ApprovalRuleStore,
        security_events: Option<SecurityEventLog>,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            WebOrigin::parse(web_origin)?,
            body_limit,
            upload_mib,
            rules,
            security_events,
        )
    }

    fn with_web_origin(
        auth: AuthClient,
        web_origin: WebOrigin,
        body_limit: u64,
        upload_mib: u64,
        rules: ApprovalRuleStore,
        security_events: Option<SecurityEventLog>,
    ) -> Result<Self, ConfigError> {
        Ok(Self {
            auth: Arc::new(auth),
            web_origin,
            body_limit,
            too_large_body: Arc::from(rpc::too_large_body(upload_mib)),
            rules,
            security_events,
        })
    }
}

pub fn router(state: ApprovalRulesState) -> Router {
    Router::new()
        .route(APPROVAL_RULES_LIST_PATH, post(list_route))
        .route(APPROVAL_RULES_SET_PATH, post(set_route))
        .route(APPROVAL_RULES_REMOVE_PATH, post(remove_route))
        .method_not_allowed_fallback(not_found)
        .with_state(state)
}

/// The routes mount only when the deployment configured the session verifier and Node's audit
/// sink. A self-host with only the auth token keeps every other auth route and leaves these three
/// off rather than writing approval-rule changes with no audit trail.
pub fn routes_configured(config: &Config) -> bool {
    config.auth_sidecar_token.is_some() && config.security_events_token.is_some()
}

async fn list_route(State(state): State<ApprovalRulesState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match &reply.outcome {
        SessionOutcome::Actor {
            user_id, space_id, ..
        } => match read_body(&state, request, &incoming).await {
            Ok(body) => match body.decoded {
                rpc::Decoded::Malformed => rpc::malformed_response(),
                decoded => match parse_list(decoded.value()) {
                    Ok(scope) => match state.rules.list(space_id, user_id, scope).await {
                        Ok(rules) => match rules_body(&rules) {
                            Ok(body) => rpc::json_response(StatusCode::OK, &body),
                            Err(_) => rpc::internal_error_response(),
                        },
                        Err(error) => rule_error_response(error),
                    },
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

async fn set_route(State(state): State<ApprovalRulesState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match &reply.outcome {
        SessionOutcome::Actor {
            user_id, space_id, ..
        } => match read_body(&state, request, &incoming).await {
            Ok(body) => match body.decoded {
                rpc::Decoded::Malformed => rpc::malformed_response(),
                decoded => match parse_set(decoded.value()) {
                    Ok(input) => {
                        let effect = input.effect;
                        let match_kind = input.match_kind;
                        let request = SetRuleRequest {
                            user_id: user_id.clone(),
                            space_id: space_id.clone(),
                            scope: input.scope,
                            effect,
                            match_kind,
                            match_value: input.match_value,
                        };
                        match state.rules.set(request).await {
                            Ok(rule) => {
                                record_approval_event(
                                    &state,
                                    &incoming,
                                    user_id,
                                    space_id,
                                    serde_json::json!({
                                        "procedure": "approvalRules.set",
                                        "effect": effect,
                                        "matchKind": match_kind,
                                    }),
                                )
                                .await;
                                rule_body_response(&rule)
                            }
                            Err(error) => rule_error_response(error),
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

async fn remove_route(State(state): State<ApprovalRulesState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match &reply.outcome {
        SessionOutcome::Actor {
            user_id, space_id, ..
        } => match read_body(&state, request, &incoming).await {
            Ok(body) => match body.decoded {
                rpc::Decoded::Malformed => rpc::malformed_response(),
                decoded => match parse_remove(decoded.value()) {
                    Ok(input) => {
                        let id = input.id.clone();
                        let request = RemoveRuleRequest {
                            user_id: user_id.clone(),
                            space_id: space_id.clone(),
                            scope: input.scope,
                            id: id.clone(),
                        };
                        match state.rules.remove(request).await {
                            Ok(()) => {
                                record_approval_event(
                                    &state,
                                    &incoming,
                                    user_id,
                                    space_id,
                                    serde_json::json!({
                                        "procedure": "approvalRules.remove",
                                        "id": id,
                                    }),
                                )
                                .await;
                                rpc::json_response(StatusCode::OK, OK_BODY.as_bytes())
                            }
                            Err(error) => rule_error_response(error),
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

/// Node's `{ ok: true }` answer, which a missing rule also returns.
pub const OK_BODY: &str = r#"{"json":{"ok":true}}"#;

/// Reads Node's signed-in body ceiling, then decodes the oRPC envelope.
async fn read_body(
    state: &ApprovalRulesState,
    request: Request,
    incoming: &axum::http::HeaderMap,
) -> Result<rpc::DecodedBody, Box<Response>> {
    match rpc::read_limited_body(request, state.body_limit).await {
        Ok(body) => Ok(rpc::decode_body_with_repairs(
            incoming.get(axum::http::header::CONTENT_TYPE),
            &body,
        )),
        Err(_) => Err(Box::new(rpc::json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            &state.too_large_body,
        ))),
    }
}

fn rule_error_response(error: RuleError) -> Response {
    match error {
        RuleError::Internal => rpc::internal_error_response(),
        RuleError::Database(error) if is_database_outage(&error) => {
            rpc::database_unavailable_response()
        }
        RuleError::Database(_) => rpc::internal_error_response(),
    }
}

/// Records Node's audit event after a committed write. The log swallows every failure: the change
/// is already applied, and a missing audit row must not turn it into a client error.
async fn record_approval_event(
    state: &ApprovalRulesState,
    incoming: &HeaderMap,
    user_id: &str,
    space_id: &str,
    metadata: Value,
) {
    let Some(security_events) = state.security_events.as_ref() else {
        return;
    };
    security_events
        .record(SecurityEvent::approval_policy_changed(
            user_id,
            space_id,
            request_ip(incoming),
            request_user_agent(incoming),
            metadata,
        ))
        .await;
}

fn rule_body_response(rule: &ApprovalRule) -> Response {
    match rule_body(rule) {
        Ok(body) => rpc::json_response(StatusCode::OK, &body),
        Err(_) => rpc::internal_error_response(),
    }
}

/// The exact success body Node's oRPC handler writes for the list procedure.
pub fn rules_body(rules: &[ApprovalRule]) -> Result<Vec<u8>, serde_json::Error> {
    #[derive(Serialize)]
    struct Body<'a> {
        json: &'a [ApprovalRule],
    }
    serde_json::to_vec(&Body { json: rules })
}

/// The exact success body for one saved rule.
pub fn rule_body(rule: &ApprovalRule) -> Result<Vec<u8>, serde_json::Error> {
    #[derive(Serialize)]
    struct Body<'a> {
        json: &'a ApprovalRule,
    }
    serde_json::to_vec(&Body { json: rule })
}

struct ParsedSet {
    scope: Option<SettingsScope>,
    effect: &'static str,
    match_kind: &'static str,
    match_value: String,
}

struct ParsedRemove {
    scope: Option<SettingsScope>,
    id: String,
}

/// `settingsScopeInput.optional()`: no input at all is fine; anything else must be an object.
fn parse_list(input: Option<&Value>) -> Result<Option<SettingsScope>, Vec<u8>> {
    match input {
        None => Ok(None),
        Some(Value::Object(object)) => {
            let mut issues = Vec::new();
            let scope = parse_scope(object.get("scope"), &mut issues);
            if issues.is_empty() {
                Ok(scope)
            } else {
                Err(rpc::validation_body(&issues))
            }
        }
        Some(other) => Err(rpc::validation_body(&[rpc::expected_object(
            rpc::json_type(Some(other)),
        )])),
    }
}

/// `settingsScopeInput.extend({ effect, matchKind, matchValue })`, in schema key order.
fn parse_set(input: Option<&Value>) -> Result<ParsedSet, Vec<u8>> {
    let Some(object) = input.and_then(Value::as_object) else {
        return Err(rpc::validation_body(&[rpc::expected_object(
            rpc::json_type(input),
        )]));
    };
    let mut issues = Vec::new();
    let scope = parse_scope(object.get("scope"), &mut issues);
    let effect = parse_effect(object.get("effect"), &mut issues);
    let match_kind = parse_match_kind(object.get("matchKind"), &mut issues);
    let match_value = parse_match_value(object.get("matchValue"), &mut issues);
    match (effect, match_kind, match_value) {
        (Some(effect), Some(match_kind), Some(match_value)) if issues.is_empty() => Ok(ParsedSet {
            scope,
            effect,
            match_kind,
            match_value,
        }),
        _ => Err(rpc::validation_body(&issues)),
    }
}

/// `settingsScopeInput.extend({ id: Id })`, in schema key order.
fn parse_remove(input: Option<&Value>) -> Result<ParsedRemove, Vec<u8>> {
    let Some(object) = input.and_then(Value::as_object) else {
        return Err(rpc::validation_body(&[rpc::expected_object(
            rpc::json_type(input),
        )]));
    };
    let mut issues = Vec::new();
    let scope = parse_scope(object.get("scope"), &mut issues);
    let id = match object.get("id") {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::String(_)) => {
            issues.push(rpc::too_small(
                "string",
                1,
                vec![rpc::PathSegment::Key("id")],
                "characters",
            ));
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
    match id {
        Some(id) if issues.is_empty() => Ok(ParsedRemove { scope, id }),
        _ => Err(rpc::validation_body(&issues)),
    }
}

/// `SettingsScopeSchema.optional()`: absent is no choice; anything else must be a known option.
fn parse_scope(value: Option<&Value>, issues: &mut Vec<rpc::Issue>) -> Option<SettingsScope> {
    match value {
        None => None,
        Some(Value::String(text)) => match text.as_str() {
            "account" => Some(SettingsScope::Account),
            "space" => Some(SettingsScope::Space),
            _ => {
                issues.push(enum_issue("scope", &SCOPES));
                None
            }
        },
        Some(_) => {
            issues.push(enum_issue("scope", &SCOPES));
            None
        }
    }
}

fn parse_effect(value: Option<&Value>, issues: &mut Vec<rpc::Issue>) -> Option<&'static str> {
    match value {
        Some(Value::String(text)) => EFFECTS.iter().copied().find(|effect| *effect == text),
        _ => None,
    }
    .or_else(|| {
        issues.push(enum_issue("effect", &EFFECTS));
        None
    })
}

fn parse_match_kind(value: Option<&Value>, issues: &mut Vec<rpc::Issue>) -> Option<&'static str> {
    match value {
        Some(Value::String(text)) => MATCH_KINDS.iter().copied().find(|kind| *kind == text),
        _ => None,
    }
    .or_else(|| {
        issues.push(enum_issue("matchKind", &MATCH_KINDS));
        None
    })
}

/// `z.string().trim().min(1)`: JavaScript trim, then the code-point-free character check.
fn parse_match_value(value: Option<&Value>, issues: &mut Vec<rpc::Issue>) -> Option<String> {
    let Some(Value::String(text)) = value else {
        issues.push(rpc::invalid_type(
            "string",
            rpc::json_type(value),
            vec![rpc::PathSegment::Key("matchValue")],
        ));
        return None;
    };
    let trimmed = js::trim(text);
    if trimmed.is_empty() {
        issues.push(rpc::too_small(
            "string",
            1,
            vec![rpc::PathSegment::Key("matchValue")],
            "characters",
        ));
        return None;
    }
    Some(trimmed.to_string())
}

/// Zod's `invalid_value` issue for an enum, with its exact values and message.
fn enum_issue(key: &'static str, values: &'static [&'static str]) -> rpc::Issue {
    let quoted: Vec<String> = values.iter().map(|value| format!("\"{value}\"")).collect();
    rpc::invalid_value(
        values,
        vec![rpc::PathSegment::Key(key)],
        format!("Invalid option: expected one of {}", quoted.join("|")),
    )
}

const TENANT_CONTEXT: &str = r#"SELECT set_config('app.space_id', $1, true),
       set_config('app.user_id', $2, true),
       set_config('app.rls_bypass', 'off', true),
       set_config('app.rls_bypass_key', '', true),
       set_config('app.vault_access_version', '1', true)"#;

/// Node's `lockSpaceSettings`: the membership row lock, and no row is its generic error.
const LOCK_SETTINGS: &str =
    r#"SELECT 1 FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2 FOR UPDATE"#;

const CONFIRMATIONS_OVERRIDE: &str = r#"SELECT 1 FROM "space_setting_overrides"
WHERE "spaceId" = $1 AND "userId" = $2 AND "setting" = 'confirmations'
LIMIT 1"#;

const ADVISORY_LOCK: &str = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";

/// The list query and write statements, chosen by copy. Each statement names its owner columns,
/// as Node's `where` clauses do; row-level security narrows them further.
struct Statements {
    account: bool,
}

impl Statements {
    fn for_copy(account: bool) -> Self {
        Self { account }
    }

    fn list(&self) -> &'static str {
        if self.account {
            r#"SELECT "id", "effect", "matchKind", "matchValue",
                      to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at
               FROM "user_action_approval_rules"
               WHERE "userId" = $1
               ORDER BY "createdAt" ASC"#
        } else {
            r#"SELECT "id", "effect", "matchKind", "matchValue",
                      to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at
               FROM "action_approval_rules"
               WHERE "spaceId" = $1 AND "createdByUserId" = $2
               ORDER BY "createdAt" ASC"#
        }
    }

    fn load(&self) -> &'static str {
        if self.account {
            r#"SELECT "id", "effect", "matchValue" FROM "user_action_approval_rules"
               WHERE "userId" = $1 AND "matchKind" = $2"#
        } else {
            r#"SELECT "id", "effect", "matchValue" FROM "action_approval_rules"
               WHERE "spaceId" = $1 AND "createdByUserId" = $2 AND "matchKind" = $3"#
        }
    }

    /// Node's `deleteMany({ where: { id: { in: ids } } })`: the ids come from the owner-filtered
    /// load above, and row-level security narrows the delete to the transaction's tenant.
    fn delete(&self) -> &'static str {
        if self.account {
            r#"DELETE FROM "user_action_approval_rules" WHERE "id" = ANY($1)"#
        } else {
            r#"DELETE FROM "action_approval_rules" WHERE "id" = ANY($1)"#
        }
    }

    fn insert(&self) -> &'static str {
        if self.account {
            r#"INSERT INTO "user_action_approval_rules"
                   ("id", "userId", "effect", "matchKind", "matchValue")
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT ("userId", "effect", "matchKind", "matchValue") DO NOTHING
               RETURNING "id", "effect", "matchKind", "matchValue",
                         to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at"#
        } else {
            r#"INSERT INTO "action_approval_rules"
                   ("id", "spaceId", "createdByUserId", "effect", "matchKind", "matchValue")
               VALUES ($1, $2, $3, $4, $5, $6)
               ON CONFLICT ("spaceId", "createdByUserId", "effect", "matchKind", "matchValue")
               DO NOTHING
               RETURNING "id", "effect", "matchKind", "matchValue",
                         to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at"#
        }
    }

    fn existing(&self) -> &'static str {
        if self.account {
            r#"SELECT "id", "effect", "matchKind", "matchValue",
                      to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at
               FROM "user_action_approval_rules"
               WHERE "userId" = $1 AND "effect" = $2 AND "matchKind" = $3 AND "matchValue" = $4
               LIMIT 1"#
        } else {
            r#"SELECT "id", "effect", "matchKind", "matchValue",
                      to_char("createdAt", 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_at
               FROM "action_approval_rules"
               WHERE "spaceId" = $1 AND "createdByUserId" = $2 AND "effect" = $3
                 AND "matchKind" = $4 AND "matchValue" = $5
               LIMIT 1"#
        }
    }

    fn remove(&self) -> &'static str {
        if self.account {
            r#"DELETE FROM "user_action_approval_rules" WHERE "id" = $1 AND "userId" = $2"#
        } else {
            r#"DELETE FROM "action_approval_rules"
               WHERE "id" = $1 AND "spaceId" = $2 AND "createdByUserId" = $3"#
        }
    }
}

struct RuleRow {
    id: String,
    effect: String,
    match_kind: String,
    match_value: String,
    created_at: String,
}

impl sqlx::FromRow<'_, sqlx::postgres::PgRow> for RuleRow {
    fn from_row(row: &sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row;
        Ok(Self {
            id: row.try_get("id")?,
            effect: row.try_get("effect")?,
            match_kind: row.try_get("matchKind")?,
            match_value: row.try_get("matchValue")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

impl From<RuleRow> for ApprovalRule {
    fn from(row: RuleRow) -> Self {
        Self {
            id: row.id,
            effect: row.effect,
            match_kind: row.match_kind,
            match_value: row.match_value,
            created_at: row.created_at,
        }
    }
}

struct MatchRow {
    id: String,
    effect: String,
    match_value: String,
}

impl sqlx::FromRow<'_, sqlx::postgres::PgRow> for MatchRow {
    fn from_row(row: &sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row;
        Ok(Self {
            id: row.try_get("id")?,
            effect: row.try_get("effect")?,
            match_value: row.try_get("matchValue")?,
        })
    }
}

async fn list_on_pool(
    pool: &PgPool,
    space_id: &str,
    user_id: &str,
    scope: Option<SettingsScope>,
) -> Result<Vec<ApprovalRule>, RuleError> {
    let mut transaction = begin(pool, space_id, user_id).await?;
    let result = list_rows(&mut transaction, space_id, user_id, scope).await;
    finish(transaction, result).await
}

async fn set_on_pool(pool: &PgPool, request: SetRuleRequest) -> Result<ApprovalRule, RuleError> {
    let mut transaction = begin(pool, &request.space_id, &request.user_id).await?;
    let result = set_in(&mut transaction, &request).await;
    finish(transaction, result).await
}

async fn remove_on_pool(pool: &PgPool, request: RemoveRuleRequest) -> Result<(), RuleError> {
    let mut transaction = begin(pool, &request.space_id, &request.user_id).await?;
    let result = remove_in(&mut transaction, &request).await;
    finish(transaction, result).await
}

/// Opens the transaction and sets the actor's tenant context transaction-locally.
async fn begin(
    pool: &PgPool,
    space_id: &str,
    user_id: &str,
) -> Result<Transaction<'static, Postgres>, RuleError> {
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
    result: Result<T, RuleError>,
) -> Result<T, RuleError> {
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
    user_id: &str,
    scope: Option<SettingsScope>,
) -> Result<Vec<ApprovalRule>, RuleError> {
    let account = copy_is_account(transaction, space_id, user_id, scope).await?;
    let statements = Statements::for_copy(account);
    let rows = if account {
        sqlx::query_as::<_, RuleRow>(statements.list())
            .bind(user_id)
            .fetch_all(&mut **transaction)
            .await?
    } else {
        sqlx::query_as::<_, RuleRow>(statements.list())
            .bind(space_id)
            .bind(user_id)
            .fetch_all(&mut **transaction)
            .await?
    };
    Ok(rows.into_iter().map(ApprovalRule::from).collect())
}

/// `settingsTarget`: an explicit scope wins, otherwise the `confirmations` override chooses the
/// Space's copy.
async fn copy_is_account(
    transaction: &mut Transaction<'_, Postgres>,
    space_id: &str,
    user_id: &str,
    scope: Option<SettingsScope>,
) -> Result<bool, RuleError> {
    match scope {
        Some(SettingsScope::Account) => Ok(true),
        Some(SettingsScope::Space) => Ok(false),
        None => {
            let found = sqlx::query_scalar::<_, i32>(CONFIRMATIONS_OVERRIDE)
                .bind(space_id)
                .bind(user_id)
                .fetch_optional(&mut **transaction)
                .await?;
            Ok(found.is_none())
        }
    }
}

/// Node's `lockSpaceSettings`; a missing row is the same generic error Node answers 500.
async fn lock_settings(
    transaction: &mut Transaction<'_, Postgres>,
    space_id: &str,
    user_id: &str,
) -> Result<(), RuleError> {
    let locked = sqlx::query_scalar::<_, i32>(LOCK_SETTINGS)
        .bind(space_id)
        .bind(user_id)
        .fetch_optional(&mut **transaction)
        .await?;
    if locked.is_none() {
        return Err(RuleError::Internal);
    }
    Ok(())
}

async fn set_in(
    transaction: &mut Transaction<'_, Postgres>,
    request: &SetRuleRequest,
) -> Result<ApprovalRule, RuleError> {
    lock_settings(transaction, &request.space_id, &request.user_id).await?;
    let account = copy_is_account(
        transaction,
        &request.space_id,
        &request.user_id,
        request.scope,
    )
    .await?;

    let owner = if account {
        format!("account:{}", request.user_id)
    } else {
        format!("{}:{}", request.space_id, request.user_id)
    };
    let value = js::lowercase(&request.match_value);
    let lock_key = format!("approval-rule:{owner}:{}:{value}", request.match_kind);
    sqlx::query(ADVISORY_LOCK)
        .bind(&lock_key)
        .execute(&mut **transaction)
        .await?;

    let statements = Statements::for_copy(account);
    let rows = if account {
        sqlx::query_as::<_, MatchRow>(statements.load())
            .bind(&request.user_id)
            .bind(request.match_kind)
            .fetch_all(&mut **transaction)
            .await?
    } else {
        sqlx::query_as::<_, MatchRow>(statements.load())
            .bind(&request.space_id)
            .bind(&request.user_id)
            .bind(request.match_kind)
            .fetch_all(&mut **transaction)
            .await?
    };

    // One rule per case-insensitive match, whatever its effect or spelling. Compared here, not
    // with `ILIKE`, where `_` is a wildcard.
    let replaced: Vec<String> = rows
        .into_iter()
        .filter(|row| js::lowercase(&row.match_value) == value)
        .filter(|row| row.effect != request.effect || row.match_value != request.match_value)
        .map(|row| row.id)
        .collect();
    if !replaced.is_empty() {
        sqlx::query(statements.delete())
            .bind(&replaced)
            .execute(&mut **transaction)
            .await?;
    }

    let inserted = insert_rule(transaction, &statements, request).await?;
    if let Some(rule) = inserted {
        return Ok(rule);
    }
    // The exact row was already there: Node's `upsert(update: {})` returns it unchanged.
    existing_rule(transaction, &statements, request)
        .await?
        .ok_or(RuleError::Internal)
}

async fn insert_rule(
    transaction: &mut Transaction<'_, Postgres>,
    statements: &Statements,
    request: &SetRuleRequest,
) -> Result<Option<ApprovalRule>, RuleError> {
    let mut query = sqlx::query_as::<_, RuleRow>(statements.insert()).bind(new_cuid(now_millis()));
    if statements.account {
        query = query
            .bind(&request.user_id)
            .bind(request.effect)
            .bind(request.match_kind)
            .bind(&request.match_value);
    } else {
        query = query
            .bind(&request.space_id)
            .bind(&request.user_id)
            .bind(request.effect)
            .bind(request.match_kind)
            .bind(&request.match_value);
    }
    let row = query.fetch_optional(&mut **transaction).await?;
    Ok(row.map(ApprovalRule::from))
}

async fn existing_rule(
    transaction: &mut Transaction<'_, Postgres>,
    statements: &Statements,
    request: &SetRuleRequest,
) -> Result<Option<ApprovalRule>, RuleError> {
    let query = if statements.account {
        sqlx::query_as::<_, RuleRow>(statements.existing())
            .bind(&request.user_id)
            .bind(request.effect)
            .bind(request.match_kind)
            .bind(&request.match_value)
    } else {
        sqlx::query_as::<_, RuleRow>(statements.existing())
            .bind(&request.space_id)
            .bind(&request.user_id)
            .bind(request.effect)
            .bind(request.match_kind)
            .bind(&request.match_value)
    };
    let row = query.fetch_optional(&mut **transaction).await?;
    Ok(row.map(ApprovalRule::from))
}

async fn remove_in(
    transaction: &mut Transaction<'_, Postgres>,
    request: &RemoveRuleRequest,
) -> Result<(), RuleError> {
    lock_settings(transaction, &request.space_id, &request.user_id).await?;
    let account = copy_is_account(
        transaction,
        &request.space_id,
        &request.user_id,
        request.scope,
    )
    .await?;
    let statements = Statements::for_copy(account);
    let mut query = sqlx::query(statements.remove()).bind(&request.id);
    if account {
        query = query.bind(&request.user_id);
    } else {
        query = query.bind(&request.space_id).bind(&request.user_id);
    }
    query.execute(&mut **transaction).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        APPROVAL_RULES_LIST_PATH, APPROVAL_RULES_REMOVE_PATH, APPROVAL_RULES_SET_PATH,
        ApprovalRule, OK_BODY, RuleError, SettingsScope, parse_list, parse_remove, parse_set,
        rule_body, rules_body,
    };
    use serde_json::json;

    const OBJECT_UNDEFINED: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received undefined"}]}}}"#;
    const BAD_SCOPE: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["account","space"],"path":["scope"],"message":"Invalid option: expected one of \"account\"|\"space\""}]}}}"#;
    const EMPTY_SET: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["always_allow","require_approval","deny"],"path":["effect"],"message":"Invalid option: expected one of \"always_allow\"|\"require_approval\"|\"deny\""},{"code":"invalid_value","values":["tool","connector","site"],"path":["matchKind"],"message":"Invalid option: expected one of \"tool\"|\"connector\"|\"site\""},{"expected":"string","code":"invalid_type","path":["matchValue"],"message":"Invalid input: expected string, received undefined"}]}}}"#;
    const BAD_KIND: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["tool","connector","site"],"path":["matchKind"],"message":"Invalid option: expected one of \"tool\"|\"connector\"|\"site\""}]}}}"#;
    const EMPTY_VALUE: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["matchValue"],"message":"Too small: expected string to have >=1 characters"}]}}}"#;
    const NUMBER_VALUE: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["matchValue"],"message":"Invalid input: expected string, received number"}]}}}"#;
    const EMPTY_ID: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["id"],"message":"Too small: expected string to have >=1 characters"}]}}}"#;
    const NUMBER_ID: &[u8] = br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"string","code":"invalid_type","path":["id"],"message":"Invalid input: expected string, received number"}]}}}"#;

    fn rule() -> ApprovalRule {
        ApprovalRule {
            id: "rule-1".to_string(),
            effect: "always_allow".to_string(),
            match_kind: "tool".to_string(),
            match_value: "Bash".to_string(),
            created_at: "2026-01-01T00:00:00.123Z".to_string(),
        }
    }

    #[test]
    fn success_bodies_keep_node_field_order() {
        assert_eq!(
            rule_body(&rule()).unwrap(),
            br#"{"json":{"id":"rule-1","effect":"always_allow","matchKind":"tool","matchValue":"Bash","createdAt":"2026-01-01T00:00:00.123Z"}}"#
        );
        assert_eq!(
            rules_body(&[rule()]).unwrap(),
            br#"{"json":[{"id":"rule-1","effect":"always_allow","matchKind":"tool","matchValue":"Bash","createdAt":"2026-01-01T00:00:00.123Z"}]}"#
        );
        assert_eq!(rules_body(&[]).unwrap(), br#"{"json":[]}"#);
        assert_eq!(OK_BODY.as_bytes(), br#"{"json":{"ok":true}}"#);
    }

    #[test]
    fn list_validation_matches_node() {
        assert_eq!(parse_list(None).unwrap(), None);
        assert_eq!(parse_list(Some(&json!({}))).unwrap(), None);
        assert_eq!(
            parse_list(Some(&json!({"scope": "space"}))).unwrap(),
            Some(SettingsScope::Space)
        );
        assert_eq!(
            parse_list(Some(&json!({"scope": "bogus"}))).err().unwrap(),
            BAD_SCOPE
        );
        assert_eq!(
            parse_list(Some(&json!(null))).err().unwrap(),
            br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"expected":"object","code":"invalid_type","path":[],"message":"Invalid input: expected object, received null"}]}}}"#
        );
        assert_eq!(
            parse_list(Some(&json!({"scope": 5}))).err().unwrap(),
            BAD_SCOPE
        );
    }

    #[test]
    fn set_validation_matches_node() {
        let parsed = parse_set(Some(&json!({
            "scope": "account",
            "effect": "deny",
            "matchKind": "connector",
            "matchValue": "\u{feff}  Com.Example  \u{a0}"
        })))
        .unwrap();
        assert_eq!(parsed.scope, Some(SettingsScope::Account));
        assert_eq!(parsed.effect, "deny");
        assert_eq!(parsed.match_kind, "connector");
        assert_eq!(parsed.match_value, "Com.Example");

        let without_scope = parse_set(Some(&json!({
            "effect": "always_allow",
            "matchKind": "site",
            "matchValue": "example.test"
        })))
        .unwrap();
        assert_eq!(without_scope.scope, None);

        let cases: [(&str, serde_json::Value, &[u8]); 6] = [
            ("empty", json!({}), EMPTY_SET),
            (
                "category is output-only",
                json!({"effect": "deny", "matchKind": "category", "matchValue": "x"}),
                BAD_KIND,
            ),
            (
                "blank value",
                json!({"effect": "deny", "matchKind": "tool", "matchValue": " \t\u{feff}"}),
                EMPTY_VALUE,
            ),
            (
                "number value",
                json!({"effect": "deny", "matchKind": "tool", "matchValue": 5}),
                NUMBER_VALUE,
            ),
            (
                "bad effect and scope",
                json!({"scope": "x", "effect": "y", "matchKind": "tool", "matchValue": "x"}),
                br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["account","space"],"path":["scope"],"message":"Invalid option: expected one of \"account\"|\"space\""},{"code":"invalid_value","values":["always_allow","require_approval","deny"],"path":["effect"],"message":"Invalid option: expected one of \"always_allow\"|\"require_approval\"|\"deny\""}]}}}"#,
            ),
            ("missing envelope", serde_json::Value::Null, OBJECT_UNDEFINED),
        ];
        for (label, value, expected) in cases {
            // A null envelope stands for the no-input case the route passes as `None`.
            let body = if value.is_null() {
                parse_set(None)
            } else {
                parse_set(Some(&value))
            };
            assert_eq!(body.err().unwrap(), expected, "{label}");
        }
        assert_eq!(
            parse_set(Some(&json!({"scope": null, "effect": null, "matchKind": null, "matchValue": null})))
                .err()
                .unwrap(),
            br#"{"json":{"defined":false,"code":"BAD_REQUEST","status":400,"message":"Input validation failed","data":{"issues":[{"code":"invalid_value","values":["account","space"],"path":["scope"],"message":"Invalid option: expected one of \"account\"|\"space\""},{"code":"invalid_value","values":["always_allow","require_approval","deny"],"path":["effect"],"message":"Invalid option: expected one of \"always_allow\"|\"require_approval\"|\"deny\""},{"code":"invalid_value","values":["tool","connector","site"],"path":["matchKind"],"message":"Invalid option: expected one of \"tool\"|\"connector\"|\"site\""},{"expected":"string","code":"invalid_type","path":["matchValue"],"message":"Invalid input: expected string, received null"}]}}}"#
        );
    }

    #[test]
    fn remove_validation_matches_node() {
        let parsed = parse_remove(Some(&json!({"scope": "account", "id": "rule-1"}))).unwrap();
        assert_eq!(parsed.scope, Some(SettingsScope::Account));
        assert_eq!(parsed.id, "rule-1");

        assert_eq!(
            parse_remove(Some(&json!({"id": ""}))).err().unwrap(),
            EMPTY_ID
        );
        assert_eq!(
            parse_remove(Some(&json!({"id": 5}))).err().unwrap(),
            NUMBER_ID
        );
        assert_eq!(parse_remove(None).err().unwrap(), OBJECT_UNDEFINED);
        assert_eq!(
            parse_remove(Some(&json!({"scope": "nope", "id": "rule-1"})))
                .err()
                .unwrap(),
            BAD_SCOPE
        );
    }

    #[test]
    fn paths_are_exact() {
        assert_eq!(APPROVAL_RULES_LIST_PATH, "/rpc/approvalRules/list");
        assert_eq!(APPROVAL_RULES_SET_PATH, "/rpc/approvalRules/set");
        assert_eq!(APPROVAL_RULES_REMOVE_PATH, "/rpc/approvalRules/remove");
        assert!(matches!(RuleError::Internal, RuleError::Internal));
    }
}
