//! P2-G part `codes` through the public API: a daemon with the account lane installed and no membership port (the
//! integrator's connection to P2-B is not on this base) serves `join.code.watch` and `join.code.answer` as Go does,
//! advertises none of the features it cannot serve yet, and answers the bound lines and `join.code` as a node
//! without them (D9). The ported behaviour itself is proven by the unit tests of `account::codes` (they plug the
//! test port), including their Go differentials.
#![cfg(unix)]

mod common;

use common::*;
use goat2_pen_node::account::{AccountLane, AccountOptions};
use goat2_pen_node::membership::{MembershipLane, MembershipOptions};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codes_without_the_membership_port_serve_only_what_works() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let s = scratch(&[]);
    let m = MembershipLane::new(MembershipOptions::default());
    let a = AccountLane::new(AccountOptions::default());
    let running = start(&s, s.options(), &[&m, &a]).await;
    let sock = s.sock();
    let mut w = Client::verified(&sock).await;
    w.send(b"{\"op\":\"join.code.watch\"}\n").await;
    assert_eq!(w.line().await, b"{\"requests\":[],\"t\":\"code-joins\"}\n");
    assert_eq!(
        call_verified(
            &sock,
            b"{\"op\":\"join.code.answer\",\"id\":\"x\",\"accept\":true}\n"
        )
        .await,
        b"{\"id\":\"x\",\"state\":\"absent\",\"t\":\"code-join\"}\n"
    );
    assert_eq!(
        call_verified(&sock, b"{\"op\":\"invite.status\",\"mintId\":\"m\"}\n").await,
        b"{\"error\":\"unknown op \\\"invite.status\\\"\"}\n"
    );
    assert_eq!(
        call_verified(
            &sock,
            b"{\"op\":\"join.code\",\"address\":\"10.0.0.1:1\"}\n"
        )
        .await,
        b"{\"error\":\"unknown op \\\"join.code\\\"\"}\n"
    );
    let status: serde_json::Value =
        serde_json::from_slice(&call_verified(&sock, b"{\"op\":\"status\"}\n").await).unwrap();
    let features = status["features"].to_string();
    for f in [
        "invite.subject/1",
        "invite.status/1",
        "join.code.relay/1",
        "join.code.magicdns/1",
    ] {
        assert!(
            !features.contains(f),
            "{f} advertised without the port: {features}"
        );
    }
    drop(running);
}
