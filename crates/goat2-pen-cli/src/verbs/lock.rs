//! Lock mode requires approval for new sign-ins. Enabling it requires signed account state.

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
