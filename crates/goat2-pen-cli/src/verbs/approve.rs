//! `approve [<id>|'<fingerprint>']`: list pending requests, or admit one (Phase 2b).
//!
//! Owner: lane P2-G (account). Ports: `pen/internal/cli/account.go` (`RunApprove`).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    unsupported(inv)
}
