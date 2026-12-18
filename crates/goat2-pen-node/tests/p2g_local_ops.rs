//! Part `local`'s ops through a running daemon's control socket (the account lane installed on a scratch home that
//! holds no account file, so D7a's start check passes as it is): `account.status`, `entitlement.set` (which writes
//! `entitlement.token` while the node runs), `account.early_access.redeem` against the Go login service, and
//! `account.logout` (the remote caller's refusal; a local logout that runs every part's teardown and answers Go's
//! result).
#![cfg(unix)]

mod common;
#[path = "p2g_support.rs"]
mod p2g_support;

use common::*;
use goat2_pen_node::account::{AccountLane, AccountOptions};

fn json(line: &[u8]) -> serde_json::Value {
    serde_json::from_slice(line)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(line)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_entitlement_redeem_and_logout_over_the_socket() {
    let bin = p2g_support::build_logintest();
    let svc = p2g_support::LoginTest::start(&bin, None);
    let home = scratch(&[]);
    let lane = AccountLane::new(AccountOptions::default());
    let node = start(&home, home.options(), &[&lane]).await;
    let sock = home.sock();
    let mesh = node.core.view().mesh_id.clone();

    let st = call_verified(&sock, b"{\"op\":\"account.status\"}\n").await;
    let want = format!(
        "{{\"bound\":false,\"signedIn\":false,\"meshId\":\"{mesh}\",\"acctGen\":0,\"deleting\":false,\"uplink\":\"anonymous\"}}\n"
    );
    assert_eq!(String::from_utf8(st).unwrap(), want);

    let set = call_verified(
        &sock,
        b"{\"op\":\"entitlement.set\",\"token\":\" tok-live \"}\n",
    )
    .await;
    let v = json(&set);
    assert_eq!(
        (v["signedIn"].as_bool(), v["acctGen"].as_u64()),
        (Some(true), Some(1))
    );
    assert!(!String::from_utf8_lossy(&set).contains("tok-live"));
    assert_eq!(
        std::fs::read(home.path("entitlement.token")).unwrap(),
        b"tok-live"
    );
    assert_eq!(lane.entitlement().token(), "tok-live");

    // Bearer only (no account id yet): the service does not know the token, so a sign-in is needed.
    let line = format!(
        "{{\"op\":\"account.early_access.redeem\",\"code\":\"goat-ab12-cd34\",\"loginUrl\":\"{}/\"}}\n",
        svc.url
    );
    let r = call_verified(&sock, line.as_bytes()).await;
    assert_eq!(
        r,
        b"{\"error\":\"sign in to redeem an early-access invite code\"}\n"
    );
    let r = call_verified(
        &sock,
        b"{\"op\":\"account.early_access.redeem\",\"code\":\"nope\"}\n",
    )
    .await;
    assert_eq!(r, b"{\"error\":\"invalid early-access invite code\"}\n");
    let r = call_verified(
        &sock,
        b"{\"op\":\"account.early_access.redeem\",\"code\":\"GOAT-AB12-CD34\",\"loginUrl\":\"http://example.com\"}\n",
    )
    .await;
    assert_eq!(
        r,
        b"{\"error\":\"daemon: invalid login url: daemon: plain http push url is only allowed for loopback hosts\"}\n"
    );

    let r = call_verified(
        &sock,
        b"{\"op\":\"account.logout\",\"caller\":\"remote\"}\n",
    )
    .await;
    assert_eq!(r, b"{\"error\":\"remote_self_lockout_blocked\"}\n");
    assert!(home.path("entitlement.token").exists());
    let r = call_verified(&sock, b"{\"op\":\"account.logout\"}\n").await;
    assert_eq!(
        String::from_utf8(r).unwrap(),
        format!(
            "{{\"signedOut\":true,\"hadAccount\":true,\"meshBound\":false,\"relayMode\":\"zero-relay-anonymous\",\"account\":{{\"bound\":false,\"signedIn\":false,\"meshId\":\"{mesh}\",\"acctGen\":2,\"deleting\":false,\"uplink\":\"signed-out\"}}}}\n"
        )
    );
    assert!(
        !home.path("entitlement.token").exists(),
        "the teardown cleared the entitlement"
    );
    assert_eq!(
        std::fs::read(home.path("account-signed-out")).unwrap(),
        b"1\n"
    );
    let st = json(&call_verified(&sock, b"{\"op\":\"account.status\"}\n").await);
    assert_eq!(st["signedIn"], false);
    node.core.stop(goat2_pen_node::StopReason::Signal);
    let _ = node.task.await;
}
