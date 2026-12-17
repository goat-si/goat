//! Accounts (Phase 2b): login and `login-bind`, entitlement refresh, `lock`, pending requests and approvals,
//! QR join, code join and its rendezvous, bound invites, vouch, forgets, sign-out, delete, and the refusal of a remote
//! caller's self-lockout. Replaces the D7a refusal of account state with real handling.
//!
//! Ports: `pen/internal/daemon/account.go`, `account_join.go`, `account_qr.go`, `boundinvite.go`, `codejoin.go`,
//! `codejoin_relay.go`, `entitlement_refresh.go`, `forgets.go`, `lockout.go`, `login_flight.go`, `pending.go`,
//! `signout.go`, `vouch.go`, `wallsleep.go`, and the `shared.go` symbols P2-A delegates, `ApproveQuestion`, `NormalizeFingerprint` and
//! `MatchPending`.
//!
//! Owner: lane P2-G (account, Phase 2b).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.
