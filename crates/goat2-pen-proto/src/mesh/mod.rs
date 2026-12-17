//! Signed mesh records and cards, canonical order, the replayed view, shared epoch, counters, prev links and forks.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/mesh` (`record.go`, `view.go`, `lines.go`, `check.go`, `lineage.go`, `owner.go`, `shares.go`, `account.go`, `bound.go`, `sync.go`).
//!
//! The files under `mesh.json` and `offers.json` live in `goat2-pen-store`; this module holds the pure record logic.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
