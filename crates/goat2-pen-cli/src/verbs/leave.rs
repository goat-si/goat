//! `leave`: revoke this node's own key, push it, stop the daemon and delete the keys. With no daemon, a leave the
//! daemon finished after this verb stopped waiting (or one that could not delete every file) is finished here, under
//! the state lock.
//!
//! goat2-pen-rust installs no service and never removes one (D6), so Go's service steps (the logon-task turn, removing
//! the systemd unit, launchd job or task) are not taken: the service mode is always `none` here.
//!
//! Owner: lane P2-B (membership). Ports: `pen/internal/cli/leave.go`.

use std::time::Duration;

use goat2_pen_node::membership::{ERR_NOT_LEAVING, finish_leave_or_empty};
use goat2_pen_store::StoreError;
use goat2_pen_store::dirs::{DAEMON_LOCK, LEFT_MARKER};
use serde_json::json;

use super::Invocation;
use super::common::{Flags, fail, open_state};
use super::revoke::{CallError, call, print_results};

/// `leaveTimeout` (`opTimeout`, one minute).
const LEAVE_TIMEOUT: Duration = Duration::from_secs(60);
/// The service mode (D6: never one).
const MODE: &str = "none";

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    if Flags::new("leave").parse(inv.args).is_err() {
        return 2;
    }
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    let res = match call(&home, &json!({"op": "leave"}), Some(LEAVE_TIMEOUT)) {
        Ok(v) => v,
        Err(CallError::NotRunning) if left_or_empty(&home) => return finish(&home),
        Err(CallError::NotSent(e)) => {
            eprintln!(
                "pen: the daemon did not take the leave request (the request did not reach the daemon: {e}); nothing changed and the {MODE} service is kept. Run goat2-pen leave again."
            );
            return 1;
        }
        Err(CallError::Timeout) => {
            eprintln!(
                "pen: the leave is still in progress after 1m0s; the {MODE} service is kept. Run goat2-pen leave again: once the node has left it removes the service, until then it says the leave is running."
            );
            return 1;
        }
        Err(e) => return fail(e.text()),
    };
    println!("left the mesh and deleted this node's keys; told:");
    print_results(&res["results"]);
    0
}

/// `leftOrEmpty`: the node left (the marker), or no Pen identity is here at all.
fn left_or_empty(home: &goat2_pen_store::Home) -> bool {
    home.has(LEFT_MARKER).unwrap_or(false) || matches!(home.load_identity(), Ok(None))
}

/// The resumed leave: refused while a daemon holds daemon.lock, then decided once under the state lock.
fn finish(home: &goat2_pen_store::Home) -> i32 {
    match home.try_lock_daemon() {
        Ok(g) => drop(g),
        Err(StoreError::Locked) => {
            eprintln!(
                "pen: a pen daemon still runs here (it holds {}) but does not answer; the {MODE} service is kept. Run goat2-pen down, then goat2-pen leave again.",
                home.path(DAEMON_LOCK).display()
            );
            return 1;
        }
        Err(e) => {
            eprintln!(
                "pen: cannot check whether a pen daemon still runs here ({e}); the {MODE} service is kept"
            );
            return 1;
        }
    }
    let left = match finish_leave_or_empty(home) {
        Ok(left) => left,
        Err(e) if e == ERR_NOT_LEAVING => {
            eprintln!(
                "pen: this node is not leaving its mesh, so there is nothing to finish (goat2-pen up, goat2-pen join or goat2-pen login started a node here meanwhile); the {MODE} service is kept"
            );
            return 1;
        }
        Err(e) => {
            eprintln!("pen: {e}; the {MODE} service is kept");
            return 1;
        }
    };
    if left {
        println!("this node has already left its mesh; nothing else to remove");
    } else {
        println!(
            "no Pen identity in {}; nothing else to remove",
            home.dir().display()
        );
    }
    0
}
