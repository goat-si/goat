//! Extensions beside the node and client sessions: account rooms (`/v1/account-room/<room>`, members proving an
//! account with an entitlement and the `pen-account-room-v1` challenge) and push (`/v1/push/*`: device
//! registration, signed notify requests, per-device, per-host and per-source rate limits, coalescing and dedupe,
//! delivery workers, and the APNs (ES256 provider tokens) and FCM (RS256 service-account OAuth) providers). The push
//! service is a handle passed to the core, as Go's `Server.Push`. APNs requires HTTP/2, which needs `h2`, a crate
//! not yet in `Cargo.lock`: it arrives with this lane's C4 new-dependency review, like ACME.
//!
//! Ports: `pen/internal/relayserver/accountroom.go`, `push.go`, `push_http.go`, `push_provider.go`,
//! `push_jwt.go`, `push_apns.go`, `push_fcm.go`.
//!
//! Owner: lane P3-D (with `serve/`).
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").
