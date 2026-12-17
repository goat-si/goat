//! `identity [--json]`: make this node's keys without joining and print them, over `goat2-pen-store`'s identity
//! (the P1-C open gap, `docs/design/devlog/2026-12-18-pen-host-rust-p1-c-cli-switch.md`).
//!
//! Owner: lane P2-A (runtime + control). Ports: `pen/internal/cli/identity.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    unsupported(inv)
}
