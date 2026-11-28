//! `POST /rpc/capabilities/sourcePresets`, behind Node's auth sidecar.
//!
//! The route has no input, performs no database or external call, and renders the four
//! `MCP_SOURCE_PRESETS` in Node's exact order and field order. Node remains authoritative: every
//! request is verified by its private session sidecar, and its renewed cookies, build header, and
//! no-store policy are preserved. An outdated client, a cross-site cookie, a signed-out caller, an
//! oversized body, a sidecar outage, and an unexpected failure answer with Node's exact envelopes.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use http_body_util::BodyExt;
use serde::Serialize;

use crate::auth::{
    AuthClient, RETRY_AFTER_SECONDS, SERVER_BUILD_HEADER, SessionOutcome, SidecarReply,
};
use crate::config::{Config, ConfigError, WebOrigin};

pub const SOURCE_PRESETS_PATH: &str = "/rpc/capabilities/sourcePresets";
/// oRPC accepts a trailing slash for the same procedure, so the Rust route does too.
const SOURCE_PRESETS_TRAILING_PATH: &str = "/rpc/capabilities/sourcePresets/";

const JSON: &str = "application/json";
const UNAUTHORIZED_BODY: &str =
    r#"{"json":{"defined":false,"code":"UNAUTHORIZED","status":401,"message":"Unauthorized"}}"#;
const ORIGIN_REFUSED_BODY: &str = r#"{"error":"Request origin is not allowed."}"#;
const CLIENT_UPDATE_BODY: &str = r#"{"json":{"defined":false,"code":"CLIENT_UPDATE_REQUIRED","status":426,"message":"Update required"}}"#;
const SERVICE_UNAVAILABLE_BODY: &str = r#"{"json":{"defined":false,"code":"SERVICE_UNAVAILABLE","status":503,"message":"Service Unavailable"}}"#;
const INTERNAL_SERVER_ERROR_BODY: &str = r#"{"json":{"defined":false,"code":"INTERNAL_SERVER_ERROR","status":500,"message":"Internal server error"}}"#;

/// One remote MCP service offered as a one-step source. Field order is Node's schema order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct McpSourcePreset {
    pub id: &'static str,
    pub name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<&'static str>,
    #[serde(rename = "defaultUrl", skip_serializing_if = "Option::is_none")]
    pub default_url: Option<&'static str>,
    #[serde(rename = "urlPlaceholder", skip_serializing_if = "Option::is_none")]
    pub url_placeholder: Option<&'static str>,
    #[serde(rename = "signIn", skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub featured: Option<bool>,
    #[serde(rename = "credentialHelpUrl", skip_serializing_if = "Option::is_none")]
    pub credential_help_url: Option<&'static str>,
}

#[derive(Serialize)]
struct SourcePresetsBody {
    json: Vec<McpSourcePreset>,
}

/// Node's `MCP_SOURCE_PRESETS`, in the same order and with the same fields.
pub fn source_presets() -> Vec<McpSourcePreset> {
    vec![
        McpSourcePreset {
            id: "github",
            name: "GitHub",
            url: Some("https://api.githubcopilot.com/mcp/readonly"),
            default_url: None,
            url_placeholder: None,
            sign_in: None,
            featured: Some(true),
            credential_help_url: Some("https://github.com/settings/personal-access-tokens/new"),
        },
        McpSourcePreset {
            id: "linear",
            name: "Linear",
            url: Some("https://mcp.linear.app/mcp"),
            default_url: None,
            url_placeholder: None,
            sign_in: Some(true),
            featured: Some(true),
            credential_help_url: None,
        },
        McpSourcePreset {
            id: "notion",
            name: "Notion",
            url: Some("https://mcp.notion.com/mcp"),
            default_url: None,
            url_placeholder: None,
            sign_in: Some(true),
            featured: Some(true),
            credential_help_url: None,
        },
        McpSourcePreset {
            id: "executor",
            name: "Executor",
            url: None,
            default_url: Some("https://mcp.executor.sh/mcp"),
            url_placeholder: None,
            sign_in: Some(true),
            featured: None,
            credential_help_url: None,
        },
    ]
}

/// The exact success body Node's oRPC handler writes for this procedure.
pub fn source_presets_body() -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&SourcePresetsBody {
        json: source_presets(),
    })
}

#[derive(Clone)]
pub struct PresetsState {
    auth: Arc<AuthClient>,
    web_origin: WebOrigin,
    body_limit: u64,
    presets_body: Arc<[u8]>,
    too_large_body: Arc<[u8]>,
}

impl PresetsState {
    pub fn new(auth: AuthClient, config: &Config) -> Result<Self, ConfigError> {
        Self::with_web_origin(
            auth,
            config.web_origin.clone(),
            config.presets_body_limit(),
            config.max_upload_size_mib(),
        )
    }

    pub fn with_limits(
        auth: AuthClient,
        web_origin: &str,
        body_limit: u64,
        upload_mib: u64,
    ) -> Result<Self, ConfigError> {
        Self::with_web_origin(auth, WebOrigin::parse(web_origin)?, body_limit, upload_mib)
    }

    fn with_web_origin(
        auth: AuthClient,
        web_origin: WebOrigin,
        body_limit: u64,
        upload_mib: u64,
    ) -> Result<Self, ConfigError> {
        let presets_body = source_presets_body().map_err(|_| ConfigError::PresetsBody)?;
        let too_large_body = format!(
            r#"{{"error":"Request body is too large. Upload limit: {upload_mib} MiB per file."}}"#
        )
        .into_bytes();
        Ok(Self {
            auth: Arc::new(auth),
            web_origin,
            body_limit,
            presets_body: Arc::from(presets_body),
            too_large_body: Arc::from(too_large_body),
        })
    }
}

pub fn router(state: PresetsState) -> Router {
    Router::new()
        .route(SOURCE_PRESETS_PATH, post(source_presets_route))
        .route(SOURCE_PRESETS_TRAILING_PATH, post(source_presets_route))
        .method_not_allowed_fallback(not_found)
        .with_state(state)
}

async fn source_presets_route(State(state): State<PresetsState>, request: Request) -> Response {
    let incoming = request.headers().clone();
    let reply = state.auth.session(&incoming).await;
    let mut response = match reply.outcome {
        SessionOutcome::Actor { .. } => {
            if request_too_large(&state, request).await {
                json_response(StatusCode::PAYLOAD_TOO_LARGE, &state.too_large_body)
            } else {
                json_response(StatusCode::OK, &state.presets_body)
            }
        }
        SessionOutcome::Anonymous => {
            json_response(StatusCode::UNAUTHORIZED, UNAUTHORIZED_BODY.as_bytes())
        }
        SessionOutcome::OriginRefused => {
            json_response(StatusCode::FORBIDDEN, ORIGIN_REFUSED_BODY.as_bytes())
        }
        SessionOutcome::ClientUpdate => {
            json_response(StatusCode::UPGRADE_REQUIRED, CLIENT_UPDATE_BODY.as_bytes())
        }
        SessionOutcome::Unavailable => {
            let mut response = json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                SERVICE_UNAVAILABLE_BODY.as_bytes(),
            );
            let retry_after = reply
                .retry_after
                .clone()
                .unwrap_or_else(|| HeaderValue::from_static(RETRY_AFTER_SECONDS));
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, retry_after);
            response
        }
        SessionOutcome::ServerError => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            INTERNAL_SERVER_ERROR_BODY.as_bytes(),
        ),
    };
    decorate(&mut response, &state, &incoming, &reply);
    response
}

fn json_response(status: StatusCode, body: &[u8]) -> Response {
    let mut response = Response::new(Body::from(body.to_vec()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON));
    response
}

/// Preserves Node's CORS, no-store, build, and renewal-cookie headers on every outcome.
fn decorate(
    response: &mut Response,
    state: &PresetsState,
    incoming: &HeaderMap,
    reply: &SidecarReply,
) {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(origin) = cors_origin(&state.web_origin, incoming) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static(SERVER_BUILD_HEADER),
    );
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    if let Some(build) = reply.build.as_ref() {
        headers.insert(SERVER_BUILD_HEADER, build.clone());
    }
    for cookie in &reply.set_cookies {
        headers.append(header::SET_COOKIE, cookie.clone());
    }
}

/// Node's CORS origin rule for this deployment's web client and native app shell.
fn cors_origin(web_origin: &WebOrigin, incoming: &HeaderMap) -> Option<HeaderValue> {
    match incoming.get(header::ORIGIN) {
        None => HeaderValue::from_str(web_origin.configured()).ok(),
        Some(origin) => {
            let origin = origin.to_str().ok()?;
            web_origin
                .accepts(origin)
                .then(|| HeaderValue::from_str(origin).ok())
                .flatten()
        }
    }
}

/// Counts the request body without keeping it. Node checks the same ceiling only after the
/// session is valid, so a signed-out oversized request is still a 401.
async fn request_too_large(state: &PresetsState, request: Request) -> bool {
    if let Some(value) = request.headers().get(header::CONTENT_LENGTH) {
        let Ok(text) = value.to_str() else {
            return true;
        };
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return true;
        }
        match text.parse::<u64>() {
            Ok(size) if size <= state.body_limit => {}
            _ => return true,
        }
    }

    let mut body = request.into_body();
    let mut size = 0u64;
    loop {
        match body.frame().await {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    size = size.saturating_add(data.len() as u64);
                    if size > state.body_limit {
                        return true;
                    }
                }
            }
            Some(Err(_)) => return true,
            None => return false,
        }
    }
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

#[cfg(test)]
mod tests {
    use super::{source_presets, source_presets_body};

    #[test]
    fn presets_serialize_exactly_as_node() {
        let body = source_presets_body().unwrap();
        assert_eq!(
            String::from_utf8(body).unwrap(),
            include_str!("../tests/fixtures/source-presets-body.json")
        );
    }

    #[test]
    fn presets_keep_node_order_and_field_order() {
        let presets = source_presets();
        let ids: Vec<_> = presets.iter().map(|preset| preset.id).collect();
        assert_eq!(ids, ["github", "linear", "notion", "executor"]);
        assert_eq!(
            presets[0].credential_help_url,
            Some("https://github.com/settings/personal-access-tokens/new")
        );
        assert_eq!(presets[3].default_url, Some("https://mcp.executor.sh/mcp"));
        assert!(presets[3].url.is_none());
    }
}
