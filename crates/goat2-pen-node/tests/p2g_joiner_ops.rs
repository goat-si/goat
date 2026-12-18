//! Lane P2-G, part `joiner`: its control ops served by a daemon in this process through the real control socket, on
//! a scratch home, with the production seams (the other parts not connected yet): each op is registered, answers in
//! Go's shape, and a seam that is not connected answers its explicit error instead of guessing.
#![cfg(unix)]

mod common;

use std::time::Duration;

use goat2_pen_node::account::{AccountLane, AccountOptions};
use goat2_pen_node::runtime::StopReason;

use common::{call_verified, scratch, start};

const NOT_CONNECTED: &str = "{\"error\":\"account part local is not connected yet\"}\n";

#[tokio::test]
async fn the_joiner_ops_are_served_in_gos_shapes() {
    let home = scratch(&["wss://relay.invalid"]);
    let lane = AccountLane::new(AccountOptions::default());
    let r = start(&home, home.options(), &[&lane]).await;
    let sock = home.sock();
    let ask = |line: &'static [u8]| {
        let sock = sock.clone();
        async move { String::from_utf8(call_verified(&sock, line).await).unwrap() }
    };
    assert_eq!(
        ask(b"{\"op\":\"account.delete\"}\n").await,
        "{\"completed\":false,\"deleted\":false,\"needsApproval\":true,\"status\":\"needs_approval\",\"message\":\"Account deletion is irreversible; confirm explicitly before deleting.\"}\n"
    );
    assert_eq!(
        ask(b"{\"op\":\"account.login\",\"caller\":\"remote\"}\n").await,
        "{\"error\":\"remote_self_lockout_blocked\"}\n"
    );
    assert_eq!(
        ask(b"{\"op\":\"account.login.complete\",\"caller\":\"remote\"}\n").await,
        "{\"error\":\"remote_self_lockout_blocked\"}\n"
    );
    assert_eq!(
        ask(b"{\"op\":\"account.login\",\"provider\":\"google\"}\n").await,
        NOT_CONNECTED
    );
    assert_eq!(
        ask(b"{\"op\":\"account.join.cancel\"}\n").await,
        NOT_CONNECTED
    );
    assert_eq!(
        ask(b"{\"op\":\"account.join.qr.refresh\"}\n").await,
        "{\"error\":\"no pending account join request to refresh QR for\"}\n"
    );
    r.core.stop(StopReason::Signal);
    let ended = tokio::time::timeout(Duration::from_secs(10), r.task).await;
    assert!(ended.is_ok(), "the daemon and the vouch loop end on stop");
}
