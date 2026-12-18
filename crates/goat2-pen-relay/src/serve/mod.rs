//! Serving: the public listener (TLS from static files or from ACME with TLS-ALPN-01, or plain: on loopback only
//! unless a public origin names the TLS proxy in front, `relaycmd.go:400-405`), the
//! admin listener, connection caps and fixed socket buffers at accept (through the core's transport), graceful drain,
//! cgroup v2 memory pressure ([`crate::MemoryPressure`]), the meter state keeper (atomic writes, stale temp
//! removal), entitlement key files reloaded on SIGHUP, and push providers built from the environment. ACME needs a new
//! dependency (candidate `instant-acme`); it arrives with this lane's C4 new-dependency review. `goat2-pen-rust
//! relay serve` (`goat2-pen-cli` `verbs/relay/serve.rs`, also this lane's) parses the flags and runs it.
//!
//! Ports: `pen/internal/relayserver/mempressure.go`, `mempressure_linux.go`, `mempressure_other.go`, and the
//! library half of `pen/internal/cli/relaycmd.go` (`serve`, `serveOn`, `prepareCache`, `autocertManager`,
//! `meterKeeper`, `removeStaleTemps`, `writeFileAtomic`, and `parseEntitlementKeys`, which both the start-up
//! flags and the key store's reload use, `relaycmd_security.go:126,149`), `relaycmd_security.go` (the entitlement
//! key store), `relaypush.go` and `relaycmd_sighup_unix.go` / `relaycmd_sighup_other.go`.
//!
//! Owner: lane P3-D (with `extensions/`).
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").

/// `DisablePublicAdmin`: `/revocations/*` and `/owner-slot*` answer 404 on the public listener, because the admin
/// listener serves them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServeConfig {
    pub disable_public_admin: bool,
}
