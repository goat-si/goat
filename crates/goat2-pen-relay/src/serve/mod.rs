//! [`server::serve`] runs public and admin listeners and drains them at shutdown. Plain public HTTP requires
//! loopback or a configured TLS proxy origin (`relaycmd.go:400-405`). [`server::RelayFactory`] supplies the
//! service, admission limits and optional meter. Ports of `pen/internal/cli/relaycmd.go`,
//! `relaycmd_security.go`, `relaypush.go`, `relaycmd_sighup_unix.go`, `relaycmd_sighup_other.go` and
//! `pen/internal/relayserver/mempressure*.go`.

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

/// Hide revocation and owner-slot endpoints behind public 404s when served separately.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServeConfig {
    pub disable_public_admin: bool,
}

/// Operator log lines omit the newline. The sink adds it (`relay serve` uses stderr).
pub type LogSink = Arc<dyn Fn(&str) + Send + Sync>;

/// Propagate JSONL write errors for drop counting and summary retries.
pub type TrafficWriter = Arc<dyn Fn(&[u8]) -> std::io::Result<()> + Send + Sync>;
