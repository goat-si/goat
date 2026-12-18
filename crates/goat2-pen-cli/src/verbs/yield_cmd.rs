//! `yield` (Rust only, not in Go's usage text): sends `impl.yield` to this home's daemon, which stops without writing
//! the `down` marker, so the default host takes the home back to Go (the blueprint's rollback). It refuses a Go
//! daemon after the implementation check, which is all Go receives.
//!
//! Owner: lane P2-A (runtime + control); the client is P1-C's `control_client::yield_daemon`, unchanged.

use super::Invocation;
use crate::control_client;

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    match control_client::yield_daemon(inv.channel) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("pen: {e}");
            1
        }
    }
}

