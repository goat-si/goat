//! `join <token> [--name N]`: join the mesh an invite token names through the running daemon, then list the
//! members.
//!
//! Go also joins with no daemon running and then starts one in the background (`joinOffline`, then `up`). The Rust
//! node never starts in the background before Phase 4 (D6) and its sessions belong to the daemon, so with no daemon
//! this verb says how to start one and changes nothing in the folder; `--no-service` is accepted and has nothing to
//! do.
//!
//! Owner: lane P2-B (membership). Ports: `pen/internal/cli/join.go`.

use goat2_pen_proto::tokens::invite::InviteToken;
use serde_json::json;

use super::Invocation;
use super::common::{Flags, default_name, fail, open_state, tag, valid_name};
use super::revoke::{CallError, call};
use crate::pq_flag::quote;

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let mut f = Flags::new("join")
        .string("name", "", "this node's name")
        .string("owner", "", "not allowed when joining an existing mesh")
        .bool(
            "no-service",
            false,
            "never install a systemd or launchd service",
        );
    let Ok(pos) = f.parse(inv.args) else {
        return 2;
    };
    if f.passed("owner") {
        return fail("--owner cannot be used when joining an existing mesh");
    }
    if pos.len() != 1 {
        eprintln!("usage: goat2-pen join <token> [--name N]");
        return 2;
    }
    let ch = tag(inv.channel);
    let tok = match InviteToken::parse(ch, &pos[0]) {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    // Go makes the identity here (and clears the left marker) for its offline join; the Rust join runs in the
    // daemon, which already has its identity, so this verb creates and clears nothing (a refused join leaves the
    // folder as it was)
    let cfg = match home.load_config() {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let mut name = f.get_str("name");
    if name.is_empty() {
        name = cfg.name;
    }
    if name.is_empty() {
        name = default_name();
    }
    if !valid_name(&name) {
        return fail(format!("invalid name {}", quote(&name)));
    }
    let req = json!({"op": "join", "token": tok.encode(ch).as_str(), "name": name});
    match call(&home, &req, None) {
        // the members as a fresh ls prints them (Go prints the join's own ls answer)
        Ok(_) => super::ls::run(&Invocation {
            channel: inv.channel,
            verb: "ls",
            args: &[],
            require_pq: false,
        }),
        Err(CallError::NotRunning) => fail(format!(
            "the pen daemon is not running; start it with {}-rust up --foreground and run this join again (goat2-pen-rust does not join without its daemon)",
            inv.channel.text_name()
        )),
        Err(e) => fail(e.text()),
    }
}
