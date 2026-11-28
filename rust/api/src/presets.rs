//! `POST /rpc/capabilities/sourcePresets`, behind Node's auth sidecar.
//!
//! The route has no input, performs no database or external call, and renders the four
//! `MCP_SOURCE_PRESETS` in Node's exact order and field order. Node remains authoritative: every
//! request is verified by its private session sidecar, and its renewed cookies, build header, and
//! no-store policy are preserved. An outdated client, a cross-site cookie, a signed-out caller, an
//! oversized body, a sidecar outage, and an unexpected failure answer with Node's exact envelopes.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use serde::Serialize;

use crate::auth::{AuthClient, SessionOutcome};
use crate::config::{Config, ConfigError, WebOrigin};
use crate::rpc;

pub const SOURCE_PRESETS_PATH: &str = "/rpc/capabilities/sourcePresets";
/// oRPC accepts a trailing slash for the same procedure, so the Rust route does too.
const SOURCE_PRESETS_TRAILING_PATH: &str = "/rpc/capabilities/sourcePresets/";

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
            config.rpc_body_limit(),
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
        let too_large_body = rpc::too_large_body(upload_mib);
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
    let mut response = match &reply.outcome {
        SessionOutcome::Actor { .. } => {
            if rpc::request_too_large(request, state.body_limit).await {
                rpc::json_response(StatusCode::PAYLOAD_TOO_LARGE, &state.too_large_body)
            } else {
                rpc::json_response(StatusCode::OK, &state.presets_body)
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
