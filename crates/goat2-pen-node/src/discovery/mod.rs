//! Discovery: the direct listener on and off (`direct.set`), LAN addresses and the LAN advice, tailnet serve,
//! mDNS candidates over `goat2-pen-discovery`, and the signed `addrs` answer.
//!
//! Ports: `pen/internal/daemon/direct.go`, `addrs.go`, `directaddrs.go`, `lanaddrs.go`, `lanadvice.go`,
//! `serve.go`, `mdns.go`, `hidewindow_unix.go`, `hidewindow_windows.go`.
//!
//! Owner: lane P2-F (discovery).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.
