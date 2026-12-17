//! `dashboard [--no-open] [--stop]`: open this node's local management page, or close it (Phase 2b).
//!
//! Owner: lane P2-I (dashboard). Ports: `pen/internal/cli/dashboard.go` and its browser helper
//! (`browser_darwin.go`, `browser_other.go`, `browser_windows.go`; `dashboard.go:11` is its only caller).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    unsupported(inv)
}
