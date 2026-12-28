//! `relay ls`: each relay with its uplink state from the running node (and the source of a relay recovery added),
//! or the configured relays with `daemon not running`.
//!
//! Owner: lane P2-C (links). Ports `pen/internal/cli/relaycmd.go:159-187` (`runRelayLs`). Go falls back to
//! config.json on any error of its call; goat2-pen-rust refuses a Go daemon instead (exit 1), as its `ls` does.

use super::super::common::{Dialed, answer_error, dial_checked};
use super::Io;
use goat2_pen_node::standby::relay_roles;

pub(super) fn run(io: &mut Io<'_>) -> i32 {
    let home = match (io.open)() {
        Ok(h) => h,
        Err(e) => return io.fail(e),
    };
    let roles = match relay_roles(&home) {
        Ok(r) => r,
        Err(e) => return io.fail(e),
    };
    let role = |u: &str| {
        if roles.is_standby(u) {
            "\trole standby"
        } else {
            ""
        }
    };
    match dial_checked(&home) {
        Ok(Dialed::Rust(mut conn)) => {
            if let Err(e) = conn.send(b"{\"op\":\"status\"}") {
                return io.fail(e);
            }
            let line = match conn.next(None) {
                Ok(l) => l,
                Err(e) => return io.fail(e),
            };
            if let Some(e) = answer_error(&line) {
                return io.fail(e);
            }
            let s: serde_json::Value = match serde_json::from_slice(&line) {
                Ok(s) => s,
                Err(e) => return io.fail(e),
            };
            let none = Vec::new();
            for r in s["relays"].as_array().unwrap_or(&none) {
                let (url, uplink) = (
                    r["url"].as_str().unwrap_or_default(),
                    r["uplink"].as_str().unwrap_or_default(),
                );
                match r["source"].as_str().filter(|s| !s.is_empty()) {
                    // Added by relay recovery, not in config.json: learned or fallback.
                    Some(src) => {
                        let _ = writeln!(io.out, "{url}\tuplink {uplink}\t{src}{}", role(url));
                    }
                    None => {
                        let _ = writeln!(io.out, "{url}\tuplink {uplink}{}", role(url));
                    }
                }
            }
            0
        }
        Ok(Dialed::NotRunning) => {
            let cfg = match home.load_config() {
                Ok(c) => c,
                Err(e) => return io.fail(e),
            };
            for r in cfg.relay_list() {
                let _ = writeln!(io.out, "{r}\tdaemon not running{}", role(&r));
            }
            0
        }
        Err(e) => io.fail(e),
    }
}
