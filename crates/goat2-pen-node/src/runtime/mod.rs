//! The daemon runtime: options, start, run and stop, `daemon.lock`, the D7a refusal and the saved PQ policy applied
//! before any lock, write or socket, the D7a fail-closed state (only `status` with the reason, `stop` and
//! `impl.yield` stay; a `signout.pending` request leads there until P2-G), the event bus for merge, revoke, link
//! change and shutdown (so network waits never hold a view lock), log capping and the awake clock.
//!
//! Ports: `pen/internal/daemon/daemon.go`, `logcap.go`, `awake_unix.go`, `awake_windows.go`.
//!
//! Owner: lane P2-A (runtime + control).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2"). The lane adds its
//! files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A integrator.
