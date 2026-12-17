//! Helpers several verbs share: flag parsing and the exit code of a failure, the state store and the local view,
//! daemon options from the environment, the default node name and direct port, the known-hosts path, short node ids,
//! and the terminal-safe labels `ls` and `login` print. Session-only helpers (`Stdin`, `sessionStopSignals`) are
//! P2-E's, in `pipe`.
//!
//! Owner: lane P2-A (runtime + control). Ports: `pen/internal/cli/common.go` (all but `Stdin` and
//! `sessionStopSignals`), `qrlabel.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
