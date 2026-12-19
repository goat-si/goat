//! Lane P2-G, part `joiner`: its control ops served by a daemon in this process through the real control socket, on
//! a scratch home, with the production seams (every account part connected): each op is registered and answers in
//! Go's shape. `account.login` talks to the Go login service (`logintest`), never to a production one.
#![cfg(unix)]

mod common;
#[path = "p2g_support.rs"]
mod p2g_support;

use std::time::Duration;

use goat2_pen_node::account::{AccountLane, AccountOptions};
use goat2_pen_node::runtime::StopReason;

use common::{call_verified, scratch, start};

fn json(line: &str) -> serde_json::Value {
    serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_joiner_ops_are_served_in_gos_shapes() {
    let bin = p2g_support::build_logintest();
    let svc = p2g_support::LoginTest::start(&bin, None);
    let home = scratch(&["wss://relay.invalid"]);
    let lane = AccountLane::new(AccountOptions::default());
    let r = start(&home, home.options(), &[&lane]).await;
    let sock = home.sock();
    let ask = |line: Vec<u8>| {
        let sock = sock.clone();
        async move { String::from_utf8(call_verified(&sock, &line).await).unwrap() }
    };
    assert_eq!(
        ask(b"{\"op\":\"account.delete\"}\n".to_vec()).await,
        "{\"completed\":false,\"deleted\":false,\"needsApproval\":true,\"status\":\"needs_approval\",\"message\":\"Account deletion is irreversible; confirm explicitly before deleting.\"}\n"
    );
    assert_eq!(
        ask(b"{\"op\":\"account.login\",\"caller\":\"remote\"}\n".to_vec()).await,
        "{\"error\":\"remote_self_lockout_blocked\"}\n"
    );
    assert_eq!(
        ask(b"{\"op\":\"account.login.complete\",\"caller\":\"remote\"}\n".to_vec()).await,
        "{\"error\":\"remote_self_lockout_blocked\"}\n"
    );

    // A device flow started against the login service: Go's member order, the node's status inside.
    let start_line = format!(
        "{{\"op\":\"account.login\",\"provider\":\"google\",\"loginUrl\":\"{}\"}}\n",
        svc.url
    );
    let line = ask(start_line.into_bytes()).await;
    let v = json(&line);
    let order = [
        "\"provider\":",
        ",\"loginUrl\":",
        ",\"verificationUri\":",
        ",\"userCode\":",
        ",\"deviceCode\":",
        ",\"interval\":",
        ",\"expiresIn\":",
        ",\"expiresAt\":",
        ",\"account\":{",
    ];
    let at: Vec<usize> = order
        .iter()
        .map(|k| {
            line.find(k)
                .unwrap_or_else(|| panic!("{k} missing: {line}"))
        })
        .collect();
    assert!(
        at.windows(2).all(|w| w[0] < w[1]),
        "Go's member order: {line}"
    );
    assert_eq!(v.as_object().unwrap().len(), order.len(), "{line}");
    assert_eq!(v["provider"], "google");
    assert_eq!(v["loginUrl"], svc.url.as_str());
    assert!(!v["deviceCode"].as_str().unwrap().is_empty());
    assert_eq!(v["account"]["meshId"], r.core.view().mesh_id.as_str());
    assert_eq!(v["account"]["signedIn"], false);

    // Cancelling a join that never started answers the account status, as account.status does.
    let status = ask(b"{\"op\":\"account.status\"}\n".to_vec()).await;
    assert_eq!(
        ask(b"{\"op\":\"account.join.cancel\"}\n".to_vec()).await,
        status
    );
    assert_eq!(
        ask(b"{\"op\":\"account.join.qr.refresh\"}\n".to_vec()).await,
        "{\"error\":\"no pending account join request to refresh QR for\"}\n"
    );
    r.core.stop(StopReason::Signal);
    let ended = tokio::time::timeout(Duration::from_secs(10), r.task).await;
    assert!(ended.is_ok(), "the daemon and the vouch loop end on stop");
}
