//! The client side of the control socket for this binary's own verbs, with the same-connection implementation check (`{"op":"status","continue":true}`) that refuses to drive a Go daemon.
//!
//! Owner: lane P1-C (CLI + host switch + harness). Ports: the client half of `pen/internal/daemon/control.go`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
