//! The control socket: framing (one request line of at most 64 KiB read within 10 s, 5 s per reply write), 512
//! control slots, Go's error shapes and `{"error":"unknown op \"<op>\""}` for every op Rust lacks (D9), the
//! `features` it advertises, the `status`, `ls`, `watch`, `watch.snapshot` and `stop` ops, and the daemon half
//! of the host switch (the `continue` reply, the `impl` marker, the `impl_unverified` gate and `impl.yield`,
//! `docs/design/devlog/2026-12-18-pen-host-rust-p1-c-cli-switch.md`). Other lanes register their ops here.
//!
//! Ports: `pen/internal/daemon/control.go`, `snapshot.go`.
//!
//! Owner: lane P2-A (runtime + control).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.
