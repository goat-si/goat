//! `relay add|rm <url>`, `relay ls` and `relay download [url]`: change or list this node's relays. P3-0 adds
//! `relay serve` and `relay check` as `serve.rs` and `check.rs` in this folder (`relaycmd.go` serve,
//! `relaycmd_security.go`, `relaypush.go`, `relaycmd_sighup_*.go`; `relaycheck.go`).
//!
//! Owner: lane P2-C (links). Ports: `pen/internal/cli/relaycmd.go:37-56` (add, rm, ls, download).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2", "Phase 3").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    unsupported(inv)
}
