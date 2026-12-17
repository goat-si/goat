//! Serde types for every control-socket op and reply, and Go's error shape (`{"error":"..."}`).
//!
//! Owner: lane P1-A (proto). Ports: `pen/internal/daemon/control.go`, `clientops.go`, `boundinvite.go`.
//!
//! The Rust-only additions (`impl`, `continue`, `impl.yield`, `code: impl_unverified`) follow the switch contract of the blueprint.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
