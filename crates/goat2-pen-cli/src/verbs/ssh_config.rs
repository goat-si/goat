//! `ssh-config [--write|--install|--uninstall]`: ssh_config for `goat2-pen-<name>` hosts (Phase 2b).
//!
//! Owner: lane P2-I (dashboard). Ports: `pen/internal/cli/sshconfig.go`, `sshconfig_unix.go`, `sshconfig_windows.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    unsupported(inv)
}
