//! Test-only proof CLI. Not a product boundary.
//!
//! The cross-language harness starts this binary with `CONTENT_CRYPTO_CLI` and sends
//! one JSON request per line. `rust/app` must never import or spawn it.

mod cli;

fn main() {
    cli::run();
}
