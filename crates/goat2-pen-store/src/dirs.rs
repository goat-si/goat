//! The data home: `<home>/pen` layout, private 0700/0600 (user DACL on Windows), the channel marker by hard link, the `left` and `down` markers, and refusal of the other channel's default home.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/state.go`, `names.go`, `private_unix.go`, `private_windows.go`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
