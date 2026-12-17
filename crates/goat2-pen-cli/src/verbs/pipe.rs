//! `pipe`: connect stdin and stdout to a member's local port or registered service, with its traffic report and
//! the signals that end a session.
//!
//! Owner: lane P2-E (services). Ports: `pen/internal/cli/pipe.go`, `pipe_orphan_unix.go`, `pipe_orphan_other.go`, `netclose.go`,
//! `netclose_unix.go`, `netclose_windows.go`, `trace.go`, `traffic.go`, and from `common.go` `Stdin` and `sessionStopSignals`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    unsupported(inv)
}
