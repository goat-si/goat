//! `impl.yield` lets a Rust daemon hand off its home without writing the down marker.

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
