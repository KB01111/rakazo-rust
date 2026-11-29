//! Node's private roster signal for Rust-owned writes.
//!
//! Node's authed RPC middleware publishes `{spaceIds:[actor.spaceId]}` after a successful
//! `botSections.create`, `.update`, or `.remove`, and that is the only signal apps read before
//! re-reading `spaces.list`. Rust writes commit in their own transaction, so the route calls this
//! bridge after the commit. A failure is ignored: the write already happened, and apps catch up
//! when their stream reopens. The call is bounded, sends only the dedicated token and a JSON
//! `{spaceIds:[...]}` body, and never logs either body.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::http::header;
use reqwest::redirect::Policy;
use serde_json::json;
use url::Url;

use crate::config::{Config, ConfigError};

/// The dedicated bearer credential Node's private roster route accepts.
pub const ROSTER_NOTIFICATIONS_TOKEN_HEADER: &str = "x-rakazo-notifications-token";
/// A signal is best effort; it never holds the write's response longer than this.
pub const ROSTER_SIGNAL_TIMEOUT: Duration = Duration::from_secs(2);

type PublishFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
type Publish = dyn Fn(String) -> PublishFuture + Send + Sync;

/// A deferred publish of one Space's roster change. The seam keeps route tests independent of HTTP.
#[derive(Clone)]
pub struct RosterSignal {
    publish: Arc<Publish>,
}

impl RosterSignal {
    pub fn new<F, Fut>(publish: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Self {
            publish: Arc::new(move |space_id| Box::pin(publish(space_id))),
        }
    }

    /// Builds the bridge when the deployment configured its dedicated token.
    pub fn from_config(config: &Config) -> Result<Option<Self>, ConfigError> {
        let Some(token) = config.notifications_token.clone() else {
            return Ok(None);
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(ROSTER_SIGNAL_TIMEOUT)
            .build()
            .map_err(|_| ConfigError::RosterHttpClient)?;
        let url = config.internal_roster_url();
        let token = token.as_str().to_string();
        Ok(Some(Self::new(move |space_id| {
            let client = client.clone();
            let url = url.clone();
            let token = token.clone();
            async move {
                let _ = publish(&client, &url, &token, &space_id).await;
            }
        })))
    }

    /// Publishes one Space's roster change. Never returns an error: the write is already committed.
    pub async fn publish(&self, space_id: &str) {
        (self.publish)(space_id.to_string()).await;
    }
}

async fn publish(client: &reqwest::Client, url: &Url, token: &str, space_id: &str) -> Option<()> {
    let response = client
        .post(url.clone())
        .header(ROSTER_NOTIFICATIONS_TOKEN_HEADER, token)
        .header(header::CONTENT_TYPE, "application/json")
        .json(&json!({ "spaceIds": [space_id] }))
        .send()
        .await
        .ok()?;
    response.error_for_status().ok()?;
    Some(())
}
