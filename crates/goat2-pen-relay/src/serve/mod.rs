//! Serving: the public listener (TLS from static files or from ACME with TLS-ALPN-01, or plain: on loopback only
//! unless a public origin names the TLS proxy in front, `relaycmd.go:400-405`), the admin listener, graceful drain,
//! cgroup v2 memory pressure ([`crate::MemoryPressure`]), the meter state keeper (atomic writes, stale temp
//! removal), entitlement key files reloaded on change and on SIGHUP, and push providers built from the environment.
//! `goat2-pen-rust relay serve` (`goat2-pen-cli` `verbs/relay/serve.rs`, also this lane's) parses the flags and
//! runs [`server::serve`].
//!
//! The relay core (P3-A) plugs in through [`server::RelayFactory`]: `serve` builds every handle the core takes
//! (the entitlement key store, the push service, the traffic log) and the core hands back its
//! [`crate::RelayService`], its accept-time caps and, when metering, its meter state.
//!
//! Ports: `pen/internal/relayserver/mempressure.go` (except `noiseSessionKind`, P3-A's), `mempressure_linux.go`,
//! `mempressure_other.go` ([`mempressure`]); the library half of `pen/internal/cli/relaycmd.go`: `serve`,
//! `serveOn` ([`server`]), `prepareCache`, `autocertManager` ([`acme`]), `meterKeeper` ([`meter`]),
//! `removeStaleTemps`, `writeFileAtomic` ([`files`]) and `parseEntitlementKeys` ([`keys`]);
//! `relaycmd_security.go`'s entitlement key store ([`keys`]); `relaypush.go` ([`push_env`]);
//! `relaycmd_sighup_unix.go` and `relaycmd_sighup_other.go` ([`sighup`]).
//!
//! Owner: lane P3-D (with `extensions/`).

use std::sync::Arc;

pub mod acme;
pub mod conn;
pub mod files;
pub mod flags;
pub mod keys;
pub mod mempressure;
pub mod meter;
pub mod push_env;
pub mod server;
pub mod sighup;
pub mod tls;

/// `DisablePublicAdmin`: `/revocations/*` and `/owner-slot*` answer 404 on the public listener, because the admin
/// listener serves them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServeConfig {
    pub disable_public_admin: bool,
}

/// Where the relay writes its operator lines (Go's `trafficLog`, stderr under `relay serve`, so the service
/// journal). Each call is one whole line without its newline; the sink adds it.
pub type LogSink = Arc<dyn Fn(&str) + Send + Sync>;

/// Fallible byte sink for JSONL traffic records so write errors propagate to [`crate::accounting::Traffic`]
/// (`linesDropped` accounting and summary retry).
pub type TrafficWriter = Arc<dyn Fn(&[u8]) -> std::io::Result<()> + Send + Sync>;
