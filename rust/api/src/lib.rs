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
pub mod availability;
pub mod availability_choose;
pub mod availability_place;
pub mod availability_set;
pub mod bot_sections;
pub mod claims;
pub mod config;
pub mod db;
pub mod degraded;
pub mod health;
pub mod presets;
pub mod rls;
pub mod roster;
pub mod rpc;

pub use auth::{AuthClient, SessionOutcome, SidecarReply};
pub use availability::{
    AccountItem, AvailabilityKind, AvailabilityState, OwnedItem, OwnedItems, SpaceAvailability,
};
pub use availability_choose::{
    AvailabilityChooseState, ChoicePlacement, ChooseRequest, ChosenItem,
};
pub use availability_place::{PlaceItem, SetError};
pub use availability_set::{AvailabilitySetState, ItemPlacement, SetAvailabilityRequest};
pub use bot_sections::{
    BotSection, BotSectionsState, CreateSectionRequest, RemoveSectionRequest, RemovedSection,
    SectionError, SectionStore, UpdateSectionRequest,
};
pub use claims::{ClaimRow, Claims, ClaimsState, IntegrationClaim, dedupe_claims};
pub use config::{Config, ConfigError};
pub use db::{DATABASE_CHECK_TIMEOUT, Database, Probe};
pub use degraded::{DEGRADED_CHECK_TIMEOUT, Degraded};
pub use health::HealthState;
pub use presets::PresetsState;
pub use roster::RosterSignal;

/// The complete service: health, readiness, and the public integration-claims route.
pub fn router(health_state: HealthState, claims_state: ClaimsState) -> axum::Router {
    router_with_routes(health_state, claims_state, None, None, None, None, None)
}

/// The same service, plus the authenticated routes when an operator configured the auth sidecar
/// token.
pub fn router_with_routes(
    health_state: HealthState,
    claims_state: ClaimsState,
    presets_state: Option<PresetsState>,
    availability_state: Option<AvailabilityState>,
    availability_set_state: Option<AvailabilitySetState>,
    availability_choose_state: Option<AvailabilityChooseState>,
    bot_sections_state: Option<BotSectionsState>,
) -> axum::Router {
    let mut router = health::router(health_state).merge(claims::router(claims_state));
    if let Some(state) = presets_state {
        router = router.merge(presets::router(state));
    }
    if let Some(state) = availability_state {
        router = router.merge(availability::router(state));
    }
    if let Some(state) = availability_set_state {
        router = router.merge(availability_set::router(state));
    }
    if let Some(state) = availability_choose_state {
        router = router.merge(availability_choose::router(state));
    }
    if let Some(state) = bot_sections_state {
        router = router.merge(bot_sections::router(state));
    }
    router
}
