//! Secret-store degradation, read from Node's private health endpoint.
//!
//! `degraded` has no Rust source yet. This service asks Node's `/internal/health` on every
//! readiness answer, reads only the `degraded` field, and treats any failure, timeout, non-200
//! response, or malformed body as degraded. No forwarding headers are sent.

use std::time::Duration;

use reqwest::StatusCode;
use url::Url;

use crate::config::ConfigError;

pub const DEGRADED_CHECK_TIMEOUT: Duration = Duration::from_millis(500);

pub struct Degraded {
    url: Url,
    client: reqwest::Client,
}

impl Degraded {
    pub fn new(internal_health_url: &Url) -> Result<Self, ConfigError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ConfigError::HttpClient)?;
        Ok(Self {
            url: internal_health_url.clone(),
            client,
        })
    }

    pub async fn is_degraded(&self) -> bool {
        tokio::time::timeout(DEGRADED_CHECK_TIMEOUT, self.fetch())
            .await
            .ok()
            .flatten()
            .unwrap_or(true)
    }

    async fn fetch(&self) -> Option<bool> {
        let response = self.client.get(self.url.clone()).send().await.ok()?;
        if response.status() != StatusCode::OK {
            return None;
        }
        let body: serde_json::Value = response.json().await.ok()?;
        body.get("degraded")?.as_bool()
    }
}
