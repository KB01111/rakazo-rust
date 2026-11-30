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

pub mod approval_rules;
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
pub mod ids;
pub mod js;
pub mod presets;
pub mod rls;
pub mod roster;
pub mod rpc;
pub mod security_events;

pub use approval_rules::{
    ApprovalRule, ApprovalRuleStore, ApprovalRulesState, RemoveRuleRequest, RuleError,
    SetRuleRequest, SettingsScope,
};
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
pub use security_events::{
    SecurityEvent, SecurityEventLog, SecurityEventsClient, request_ip, request_user_agent,
};

/// The authenticated route states a deployment enabled. A route family mounts only when its state
/// is present, so a self-host without a token leaves all of them off.
#[derive(Default)]
pub struct AuthenticatedRoutes {
    pub presets: Option<PresetsState>,
    pub availability: Option<AvailabilityState>,
    pub availability_set: Option<AvailabilitySetState>,
    pub availability_choose: Option<AvailabilityChooseState>,
    pub bot_sections: Option<BotSectionsState>,
    pub approval_rules: Option<ApprovalRulesState>,
}

/// The complete service: health, readiness, and the public integration-claims route.
pub fn router(health_state: HealthState, claims_state: ClaimsState) -> axum::Router {
    router_with_routes(health_state, claims_state, AuthenticatedRoutes::default())
}

/// The same service, plus the authenticated routes when an operator configured the auth sidecar
/// token.
pub fn router_with_routes(
    health_state: HealthState,
    claims_state: ClaimsState,
    routes: AuthenticatedRoutes,
) -> axum::Router {
    let mut router = health::router(health_state).merge(claims::router(claims_state));
    if let Some(state) = routes.presets {
        router = router.merge(presets::router(state));
    }
    if let Some(state) = routes.availability {
        router = router.merge(availability::router(state));
    }
    if let Some(state) = routes.availability_set {
        router = router.merge(availability_set::router(state));
    }
    if let Some(state) = routes.availability_choose {
        router = router.merge(availability_choose::router(state));
    }
    if let Some(state) = routes.bot_sections {
        router = router.merge(bot_sections::router(state));
    }
    if let Some(state) = routes.approval_rules {
        router = router.merge(approval_rules::router(state));
    }
    router
}
