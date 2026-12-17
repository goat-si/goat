//! `forward`: forward a local port to a member's port.
//!
//! Owner: lane P2-E (services). Ports: `pen/internal/cli/forward.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    unsupported(inv)
}
