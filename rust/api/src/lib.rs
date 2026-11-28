#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod auth;
pub mod claims;
pub mod config;
pub mod db;
pub mod degraded;
pub mod health;
pub mod presets;

pub use auth::{AuthClient, SessionOutcome, SidecarReply};
pub use claims::{ClaimRow, Claims, ClaimsState, IntegrationClaim, dedupe_claims};
pub use config::{Config, ConfigError};
pub use db::{DATABASE_CHECK_TIMEOUT, Database, Probe};
pub use degraded::{DEGRADED_CHECK_TIMEOUT, Degraded};
pub use health::HealthState;
pub use presets::PresetsState;

/// The complete service: health, readiness, and the public integration-claims route.
pub fn router(health_state: HealthState, claims_state: ClaimsState) -> axum::Router {
    router_with_presets(health_state, claims_state, None)
}

/// The same service, with the authenticated source-presets route when an operator configured the
/// auth sidecar token.
pub fn router_with_presets(
    health_state: HealthState,
    claims_state: ClaimsState,
    presets_state: Option<PresetsState>,
) -> axum::Router {
    let router = health::router(health_state).merge(claims::router(claims_state));
    match presets_state {
        Some(state) => router.merge(presets::router(state)),
        None => router,
    }
}
