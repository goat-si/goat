//! `mesh.json`: verify every record on load, merge with concurrent disk writes under the state lock.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/mesh/store.go`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
