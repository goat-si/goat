//! `leave`: revoke this node's own key, push it, stop the daemon and delete the keys. With no daemon, a leave the
//! daemon finished after this verb stopped waiting (or one that could not delete every file) is finished here, under
//! the state lock. Only then does the node's service go, as Go's: the task turn first (so a start in flight finishes),
//! and the systemd unit, launchd job or logon task removed once the node is known to have left.
//!
//! goat2-pen-rust removes only a service that starts goat2-pen-rust (Phase 4a-1, os_service): a Go service is left as
//! it is (its next start finds the left marker and refuses), and the mode in the messages is then `none`.
//!
//! Owner: lane P2-B (membership); the service steps are Phase 4a-1's. Ports: `pen/internal/cli/leave.go`.

use std::time::Duration;

use goat2_pen_node::membership::{ERR_NOT_LEAVING, finish_leave_or_empty};
use goat2_pen_store::StoreError;
use goat2_pen_store::dirs::{DAEMON_LOCK, LEFT_MARKER};
use serde_json::json;

use super::Invocation;
use super::common::{Flags, fail, open_state, tag};
use super::os_service::{self as svc, Mode};
use super::revoke::{CallError, call, print_results};

/// `leaveTimeout` (`opTimeout`, one minute).
const LEAVE_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    if Flags::new("leave").parse(inv.args).is_err() {
        return 2;
    }
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    let sys = svc::System::new();
    // the turn before looking for the service, so a start in flight finishes first
    let _turn = if svc::task_turn_applies(&sys, &home) {
        match svc::task_turn(&sys, &home, "goat2-pen leave", &mut std::io::stderr()) {
            Ok(t) => Some(t),
            Err(e) => return fail(e),
        }
    } else {
        None
    };
    let mode = svc::own_service(&sys, tag(inv.channel)).map_or(Mode::None, |s| s.mode);
    let m = mode.as_str();
    let res = match call(&home, &json!({"op": "leave"}), Some(LEAVE_TIMEOUT)) {
        Ok(v) => v,
        Err(CallError::NotRunning) if left_or_empty(&home) => return finish(&sys, &home, mode),
        Err(CallError::NotSent(e)) => {
            eprintln!(
                "pen: the daemon did not take the leave request (the request did not reach the daemon: {e}); nothing changed and the {m} service is kept. Run goat2-pen leave again."
            );
            return 1;
        }
        Err(CallError::Timeout) => {
            eprintln!(
                "pen: the leave is still in progress after 1m0s; the {m} service is kept. Run goat2-pen leave again: once the node has left it removes the service, until then it says the leave is running."
            );
            return 1;
        }
        Err(e) if mode != Mode::None => {
            eprintln!(
                "pen: leave did not finish, the {m} service is kept: {}",
                e.text()
            );
            return 1;
        }
        Err(e) => return fail(e.text()),
    };
    println!("left the mesh and deleted this node's keys; told:");
    print_results(&res["results"]);
    // only now that the leave succeeded does the service go; the left marker keeps a restart meanwhile from minting a
    // new node
    if let Err(e) = svc::remove_service(&sys, &home, mode) {
        return fail(format!(
            "left the mesh, but removing the {m} service failed: {e}"
        ));
    }
    0
}

/// `leftOrEmpty`: the node left (the marker), or no Pen identity is here at all.
fn left_or_empty(home: &goat2_pen_store::Home) -> bool {
    home.has(LEFT_MARKER).unwrap_or(false) || matches!(home.load_identity(), Ok(None))
}

/// The resumed leave: refused while a daemon holds daemon.lock, then decided once under the state lock; the service goes
/// last.
fn finish(sys: &svc::System, home: &goat2_pen_store::Home, mode: Mode) -> i32 {
    let m = mode.as_str();
    match home.try_lock_daemon() {
        Ok(g) => drop(g),
        Err(StoreError::Locked) => {
            eprintln!(
                "pen: a pen daemon still runs here (it holds {}) but does not answer; the {m} service is kept. Run goat2-pen down, then goat2-pen leave again.",
                home.path(DAEMON_LOCK).display()
            );
            return 1;
        }
        Err(e) => {
            eprintln!(
                "pen: cannot check whether a pen daemon still runs here ({e}); the {m} service is kept"
            );
            return 1;
        }
    }
    let left = match finish_leave_or_empty(home) {
        Ok(left) => left,
        Err(e) if e == ERR_NOT_LEAVING => {
            eprintln!(
                "pen: this node is not leaving its mesh, so there is nothing to finish (goat2-pen up, goat2-pen join or goat2-pen login started a node here meanwhile); the {m} service is kept"
            );
            return 1;
        }
        Err(e) => {
            eprintln!("pen: {e}; the {m} service is kept");
            return 1;
        }
    };
    let why = if left {
        "this node has already left its mesh".to_owned()
    } else {
        format!("no Pen identity in {}", home.dir().display())
    };
    if mode != Mode::None {
        if let Err(e) = svc::remove_service(sys, home, mode) {
            return fail(format!("{why}, but removing the {m} service failed: {e}"));
        }
        println!("{why}; removed the background service ({m})");
        return 0;
    }
    println!("{why}; nothing else to remove");
    0
}
