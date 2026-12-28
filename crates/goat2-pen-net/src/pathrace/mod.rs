//! Path race: the pure candidate plan ([`plan`]) and the runtime that races direct and relay paths ([`runtime`]).
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/pathrace/pathrace.go`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.

pub mod dial_memory;
pub mod offline_memory;
pub mod plan;
pub mod runtime;
pub(crate) mod standby;
pub mod standby_backoff;
