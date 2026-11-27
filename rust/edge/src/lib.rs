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
pub mod headers;
pub mod log;
pub mod proxy;
pub mod shutdown;
pub mod upgrade;
pub mod upstream;
