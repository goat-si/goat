//! Why a fleet machine could not be reached, in words a person can act on.
//!
//! The Update dialog reached Pen members with `ssh goat2-pen-<name>` and showed ssh's own last line:
//! "Connection closed by UNKNOWN port 65535" (ssh's words when its ProxyCommand, `goat2-pen pipe`,
//! ends at once because Pen cannot reach the machine) and "No ED25519 host key is known for ..."
//! (the machine publishes no SSH host key to Pen, so Pen's known_hosts has none for it; Pen's own
//! `goat2-pen ls` says why there, pen/internal/cli/ls.go:65-71).

use std::sync::Arc;

use super::fleet_updater::FleetTarget;

/// Whether a Pen member (by fleet target id, the bound device id) is online on Pen now; None when
/// this host cannot tell.
pub type PenPresenceFn = Arc<dyn Fn(&str) -> Option<bool> + Send + Sync>;

/// The sentence for a member Pen reports offline: no ssh is tried.
#[must_use]
pub fn offline_on_pen(target: &FleetTarget) -> String {
    let _ = target;
    String::new()
}

/// What ssh's failure means when ssh never got a session (exit 255 and a known reason in its
/// stderr); None for a command that ran on the machine and failed there.
#[must_use]
pub fn ssh_unreachable(target: &FleetTarget, code: Option<i32>, stderr: &str) -> Option<String> {
    let _ = (target, code, stderr);
    None
}

#[cfg(test)]
#[path = "fleet_reach_tests.rs"]
mod tests;
