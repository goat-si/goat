//! `invite [--ttl 10m] [--auto]`: print a single-use join token (plain invites; bound invites are P2-G's).
//!
//! Owner: lane P2-B (membership). Ports: `pen/internal/cli/invite.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    unsupported(inv)
}
