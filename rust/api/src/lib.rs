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

pub mod claims;
pub mod config;
pub mod db;
pub mod degraded;
pub mod health;

pub use claims::{ClaimRow, Claims, ClaimsState, IntegrationClaim, dedupe_claims};
pub use config::{Config, ConfigError};
pub use db::{DATABASE_CHECK_TIMEOUT, Database, Probe};
pub use degraded::{DEGRADED_CHECK_TIMEOUT, Degraded};
pub use health::HealthState;

/// The complete service: health, readiness, and the public integration-claims route.
pub fn router(health_state: HealthState, claims_state: ClaimsState) -> axum::Router {
    health::router(health_state).merge(claims::router(claims_state))
}
