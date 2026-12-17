//! Atomic JSON writes in Go's shape (field order, two-space indent, LF), with the Windows 2 s rename retry.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/state.go` (`WriteJSON`, `ReadJSON`), `rename_unix.go`, `rename_windows.go`, `retry.go`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
