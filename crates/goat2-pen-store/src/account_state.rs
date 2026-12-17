//! The D7a check: lists the account and deletion state a home holds, so a daemon that cannot honour it refuses the home (and every transition that would bring it in).
//!
//! Owner: lane P1-B (store + mesh). Ports: the files Go reads in `pen/internal/daemon/daemon.go`, `signout.go`, `ops.go` and `pen/internal/mesh/sync.go`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
