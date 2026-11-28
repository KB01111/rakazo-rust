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

pub mod config;
pub mod db;
pub mod degraded;
pub mod health;

pub use config::{Config, ConfigError};
pub use db::{DATABASE_CHECK_TIMEOUT, Database, Probe};
pub use degraded::{DEGRADED_CHECK_TIMEOUT, Degraded};
pub use health::HealthState;
