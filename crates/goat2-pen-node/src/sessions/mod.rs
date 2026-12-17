//! Sessions: admission and the responder over `goat2-pen-proto`'s `responder` (no client admission before
//! X-1 and P2-H), the outgoing path race over `goat2-pen-net`'s `pathrace`, the session meter, and the TCP, mesh
//! and join dispatch.
//!
//! Ports: `pen/internal/daemon/accept.go`, `race.go`, `sessionmeter.go`, `traffic.go`.
//!
//! Owner: lane P2-D (sessions).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.
