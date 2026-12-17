//! The local management page (Phase 2b): the `dashboard` and `dashboard-stop` ops and the HTTP server, serving
//! Go's assets in `pen/internal/daemon/dashboard/` by `include_str!`, and the host keys `ssh-config` reads.
//!
//! Ports: `pen/internal/daemon/dashboard.go`, `dashboard/index.html`, `dashboard/app.js`, `dashboard/style.css`,
//! `hostkeys.go`, `hostkeys_unix.go`, `hostkeys_windows.go`.
//!
//! Owner: lane P2-I (dashboard, Phase 2b).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.
