//! `state.lock` and `daemon.lock`, interoperable with Go both ways (flock, `LockFileEx`).
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/lock_unix.go`, `lock_windows.go`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
