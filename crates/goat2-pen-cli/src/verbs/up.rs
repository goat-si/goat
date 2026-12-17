//! `up`: start this node. Before Phase 4 only `up --foreground` runs (D6): goat2-pen-rust installs and rewrites no
//! OS service, so any other `up` exits 2.
//!
//! Owner: lane P2-A (runtime + control). Ports: `pen/internal/cli/up.go`, `startconfig.go`, `proc_unix.go`, `proc_windows.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    if !inv.args.iter().any(|a| a == "--foreground") {
        eprintln!("pen: goat2-pen-rust installs no OS service before Phase 4; use up --foreground");
        return 2;
    }
    unsupported(inv)
}
