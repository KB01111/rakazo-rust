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

    /// The one PostgreSQL pool this service owns, for routes that read other tables.
    pub fn pool(&self) -> PgPool {
        self.pool.clone()
    }
}

/// PostgreSQL and connection codes Node treats as the database being unavailable: failover,
/// shutdown or startup, lost connections, and too many connections.
const UNAVAILABLE_DATABASE_CODES: [&str; 10] = [
    "08000", "08001", "08003", "08004", "08006", "25006", "53300", "57P01", "57P02", "57P03",
];

/// Node's `databaseOutage.failed` treats a pool checkout timeout, a closed or crashed
/// connection, a database communication error, and the failover/shutdown/connection SQLSTATEs as
/// an outage. Everything else is a query failure.
pub fn is_database_outage(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::WorkerCrashed => true,
        sqlx::Error::Io(_) => true,
        sqlx::Error::Database(database) => database
            .code()
            .is_some_and(|code| UNAVAILABLE_DATABASE_CODES.contains(&code.as_ref())),
        _ => false,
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

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::error::Error as StdError;
    use std::fmt;
    use std::io;

    use sqlx::error::{DatabaseError, ErrorKind};

    use super::is_database_outage;

    #[derive(Debug)]
    struct SyntheticDatabaseError(&'static str);

    impl fmt::Display for SyntheticDatabaseError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "synthetic database error {}", self.0)
        }
    }

    impl StdError for SyntheticDatabaseError {}

    impl DatabaseError for SyntheticDatabaseError {
        fn message(&self) -> &str {
            "synthetic database error"
        }

        fn code(&self) -> Option<Cow<'_, str>> {
            Some(Cow::Borrowed(self.0))
        }

        fn as_error(&self) -> &(dyn StdError + Send + Sync + 'static) {
            self
        }

        fn as_error_mut(&mut self) -> &mut (dyn StdError + Send + Sync + 'static) {
            self
        }

        fn into_error(self: Box<Self>) -> Box<dyn StdError + Send + Sync + 'static> {
            self
        }

        fn kind(&self) -> ErrorKind {
            ErrorKind::Other
        }
    }

    #[test]
    fn recognized_database_outages_follow_node() {
        for error in [
            sqlx::Error::PoolTimedOut,
            sqlx::Error::PoolClosed,
            sqlx::Error::WorkerCrashed,
            sqlx::Error::Io(io::Error::from(io::ErrorKind::ConnectionRefused)),
            sqlx::Error::database(SyntheticDatabaseError("08000")),
            sqlx::Error::database(SyntheticDatabaseError("08001")),
            sqlx::Error::database(SyntheticDatabaseError("08003")),
            sqlx::Error::database(SyntheticDatabaseError("08004")),
            sqlx::Error::database(SyntheticDatabaseError("08006")),
            sqlx::Error::database(SyntheticDatabaseError("25006")),
            sqlx::Error::database(SyntheticDatabaseError("53300")),
            sqlx::Error::database(SyntheticDatabaseError("57P01")),
            sqlx::Error::database(SyntheticDatabaseError("57P02")),
            sqlx::Error::database(SyntheticDatabaseError("57P03")),
        ] {
            assert!(is_database_outage(&error), "{error}");
        }
    }

    #[test]
    fn other_query_failures_are_not_outages() {
        for error in [
            sqlx::Error::Protocol("synthetic protocol detail".into()),
            sqlx::Error::RowNotFound,
            sqlx::Error::ColumnNotFound("website".into()),
            sqlx::Error::database(SyntheticDatabaseError("42501")),
            sqlx::Error::database(SyntheticDatabaseError("40001")),
        ] {
            assert!(!is_database_outage(&error), "{error}");
        }
    }
}
