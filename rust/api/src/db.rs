//! Lazy PostgreSQL readiness probe.
//!
//! The pool is created with `connect_lazy_with`, so startup never dials PostgreSQL and `/health`
//! never depends on it. The first `/ready` request opens a connection; later requests share one
//! in-flight probe instead of opening one connection each. A probe starts a transaction, sets the
//! server-side statement timeout, runs `SELECT 1`, and commits. Any failure or the deadline makes
//! the database unreachable for that answer.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::sync::{Mutex, watch};
use tokio::time::timeout;

use crate::config::{Config, ConfigError};

pub const DATABASE_CHECK_TIMEOUT: Duration = Duration::from_millis(1500);

type BoxJob = Pin<Box<dyn Future<Output = bool> + Send + 'static>>;
type Job = Box<dyn Fn() -> BoxJob + Send + Sync>;

pub struct Database {
    pool: PgPool,
}

impl Database {
    /// Builds a lazy pool. No connection is opened here, so an outage cannot stop startup.
    pub fn new(config: &Config) -> Result<Self, ConfigError> {
        let options = PgConnectOptions::from_str(&config.database_url)
            .map_err(|_| ConfigError::InvalidDatabaseUrl)?;
        let pool = PgPoolOptions::new()
            .max_connections(config.db_pool_max)
            .acquire_timeout(DATABASE_CHECK_TIMEOUT)
            .connect_lazy_with(options);
        Ok(Self { pool })
    }

    pub fn probe(&self) -> Arc<Probe> {
        let pool = self.pool.clone();
        Probe::new(move || {
            let pool = pool.clone();
            async move { run_probe(&pool).await }
        })
    }

    /// The approved integration-claims read, sharing this pool.
    pub fn claims(&self) -> crate::claims::Claims {
        crate::claims::Claims::from_pool(self.pool.clone())
    }
}

/// One probe shared by every caller that arrives while it is in flight.
pub struct Probe {
    in_flight: Arc<Mutex<Option<watch::Receiver<Option<bool>>>>>,
    job: Job,
}

impl Probe {
    pub fn new<F, Fut>(job: F) -> Arc<Self>
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        Arc::new(Self {
            in_flight: Arc::new(Mutex::new(None)),
            job: Box::new(move || Box::pin(job())),
        })
    }

    /// Answers with the result of the in-flight probe, or starts one. The lock is held only while
    /// reading or replacing the slot, never across the probe itself.
    pub async fn check(&self) -> bool {
        let mut receiver = {
            let mut in_flight = self.in_flight.lock().await;
            match in_flight.as_ref() {
                Some(receiver) => receiver.clone(),
                None => {
                    let (sender, receiver) = watch::channel(None);
                    let shared = Arc::clone(&self.in_flight);
                    let job = (self.job)();
                    tokio::spawn(async move {
                        let up = timeout(DATABASE_CHECK_TIMEOUT, job).await.unwrap_or(false);
                        let _ = sender.send(Some(up));
                        let mut in_flight = shared.lock().await;
                        *in_flight = None;
                    });
                    *in_flight = Some(receiver.clone());
                    receiver
                }
            }
        };
        match receiver.wait_for(|value| value.is_some()).await {
            Ok(value) => (*value).unwrap_or(false),
            Err(_) => false,
        }
    }
}

async fn run_probe(pool: &PgPool) -> bool {
    probe_transaction(pool).await.is_ok()
}

async fn probe_transaction(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = 1500")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("SELECT 1").execute(&mut *transaction).await?;
    transaction.commit().await?;
    Ok(())
}
