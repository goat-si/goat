//! `service register <name> --port <port>`: hold a local service registration while stdin is open. The OS
//! service install of `service.go` and `service_task.go` is Phase 4.
//!
//! Owner: lane P2-E (services). Ports: `pen/internal/cli/svcregister.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use super::{Invocation, unsupported};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    unsupported(inv)
}
