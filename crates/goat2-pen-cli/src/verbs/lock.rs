//! `lock on|off`: lock mode, where machines that sign in wait for `approve`. Turning it on signs a lock record, which
//! is account state: a daemon that honours account state (the account lane installed, D7a lifted) signs it as Go does,
//! and one that does not refuses `on` without effect; `off` works as in Go on both.
//!
//! Owner: lane P2-B (membership; the user's Phase 2 brief moved the verb here from P2-G). Ports:
//! `pen/internal/cli/account.go` (`RunLock`).

use serde_json::json;

use super::Invocation;
use super::common::{Flags, fail, open_state};
use super::revoke::{call, print_results};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let Ok(pos) = Flags::new("lock").parse(inv.args) else {
        return 2;
    };
    if pos.len() != 1 || (pos[0] != "on" && pos[0] != "off") {
        eprintln!("usage: goat2-pen lock on|off");
        return 2;
    }
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    let req = if pos[0] == "on" {
        json!({"op": "lock", "on": true})
    } else {
        json!({"op": "lock"})
    };
    let r = match call(&home, &req, None) {
        Ok(v) => v,
        Err(e) => return fail(e.text()),
    };
    if r["locked"].as_bool() == Some(true) {
        println!("lock mode is on: machines that sign in wait for goat2-pen approve on a member");
    } else {
        println!(
            "lock mode is off: machines that sign in with the mesh's Google account join at once"
        );
    }
    print_results(&r["results"]);
    0
}
