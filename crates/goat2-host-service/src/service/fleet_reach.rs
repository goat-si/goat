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
    format!(
        "{} is offline on Pen, so GOAT cannot check it now. Turn it on (or run `goat2-pen up` there), then choose Check again.",
        target.machine_label
    )
}

/// Whether `target` is dialed through Pen's ssh config (`goat2-pen-<name>`, Dev
/// `goat2-dev-pen-<name>`; pen/internal/state/names.go SSHAlias).
fn through_pen(target: &FleetTarget) -> bool {
    let host = target.host.as_str();
    host.starts_with("goat2-pen-") || host.starts_with("goat2-dev-pen-")
}

/// What ssh's failure means when ssh never got a session: exit 255 (ssh's own error) and one of
/// ssh's own diagnostic lines, matched as whole lines (as GOAT 1 matches ssh's lines,
/// apps/server/src/hub/disposable/EnrollHost.ts:29-40 @ 916b5ccc1b2) so a remote command that
/// exits 255 and prints a similar phrase inside its own line keeps its own failure. None otherwise.
#[must_use]
pub fn ssh_unreachable(target: &FleetTarget, code: Option<i32>, stderr: &str) -> Option<String> {
    if code != Some(255) {
        return None;
    }
    let name = &target.machine_label;
    let pen = through_pen(target);
    let lines: Vec<&str> = stderr.lines().map(str::trim).collect();
    let line = |test: &dyn Fn(&str) -> bool| lines.iter().any(|l| test(l));
    // A changed key comes with the generic "Host key verification failed." too: it goes first.
    if line(&|l| l.starts_with('@') && l.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")) {
        return Some(format!(
            "{name}'s SSH host key changed since it was trusted, so GOAT does not sign in to it; check the machine, then trust its new key in Fleet."
        ));
    }
    if line(&|l| l.starts_with("No ") && l.contains(" host key is known for ")) {
        return Some(if pen {
            // Pen writes its known_hosts from the keys members publish (pen/internal/cli/ls.go:65-71).
            format!(
                "{name} has not published an SSH host key to Pen, so GOAT does not sign in to it over SSH. Run `goat2-pen ls` on {name}: it says whether no SSH server runs there or Pen cannot read the host keys, and how to fix that."
            )
        } else {
            format!(
                "{name}'s SSH host key is not trusted on this machine yet: add it once in Fleet > Add a machine and check its fingerprint."
            )
        });
    }
    if line(&|l| l == "Host key verification failed.") {
        return Some(format!(
            "GOAT could not verify {name}'s SSH host key, so it does not sign in to it; check the machine's key in Fleet."
        ));
    }
    if line(&|l| l == "Connection closed by UNKNOWN port 65535")
        || (pen
            && line(&|l| {
                l.starts_with("kex_exchange_identification:")
                    || l.starts_with("Connection closed by ")
            }))
    {
        return Some(if pen {
            format!(
                "Pen could not reach {name}: it is off or asleep, or its Pen service is not running. Turn it on, or run `goat2-pen up` there; `goat2-pen ls` on this machine shows whether Pen sees it."
            )
        } else {
            format!("{name} closed the SSH connection before it started.")
        });
    }
    if line(&|l| l.contains(": Permission denied (") && l.ends_with(").")) {
        return Some(format!(
            "{name} refused this machine's SSH key: add this machine's public key to {name}'s authorized_keys."
        ));
    }
    if line(&|l| l.starts_with("ssh: connect to host ")) {
        return Some(format!(
            "{name} did not answer on SSH: check that it is on and its SSH server runs."
        ));
    }
    if line(&|l| l.starts_with("ssh: Could not resolve hostname ")) {
        return Some(format!(
            "This machine cannot find {name}'s SSH address (`{}`).",
            target.host
        ));
    }
    None
}

#[cfg(test)]
#[path = "fleet_reach_tests.rs"]
mod tests;
