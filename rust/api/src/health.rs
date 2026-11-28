//! The two public endpoints: constant liveness and readiness.
//!
//! `/health` is a constant JSON body and never reads the database or calls Node.
//! `/ready` reads Node's `degraded` flag and one shared database probe. Field order is `ok`,
//! `degraded`, `database`; `database` appears only when its probe failed.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

use crate::db::Probe;
use crate::degraded::Degraded;

#[derive(Clone)]
pub struct HealthState {
    pub database: Option<Arc<Probe>>,
    pub degraded: Arc<Degraded>,
}

impl HealthState {
    pub fn new(database: Option<Arc<Probe>>, degraded: Arc<Degraded>) -> Self {
        Self { database, degraded }
    }
}

pub fn router(state: HealthState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .method_not_allowed_fallback(not_found)
        .fallback(not_found)
        .with_state(state)
}

#[derive(Serialize)]
struct HealthBody {
    ok: bool,
}

#[derive(Serialize)]
struct ReadyBody {
    ok: bool,
    degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    database: Option<&'static str>,
}

async fn health() -> Json<HealthBody> {
    Json(HealthBody { ok: true })
}

async fn ready(State(state): State<HealthState>) -> (StatusCode, Json<ReadyBody>) {
    let degraded = state.degraded.is_degraded().await;
    let database_up = match state.database.as_ref() {
        Some(probe) => probe.check().await,
        None => true,
    };
    let ok = !degraded && database_up;
    let body = ReadyBody {
        ok,
        degraded,
        database: (!database_up).then_some("unreachable"),
    };
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (status, Json(body))
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}
