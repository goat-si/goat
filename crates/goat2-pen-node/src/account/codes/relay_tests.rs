//! Code join through the rendezvous on a Rust relay (`goat2-pen-rust relay serve --plain`), between two
//! Rust nodes. The Go answers from both directions are recorded from `pen/` at `2b747c0bf5`.

use std::time::Duration;

use goat2_pen_net::conn::{Link, close_code};
use goat2_pen_net::socket::{DialOptions, NetEnv, dial};
use goat2_pen_proto::identity::node_id;

use super::harness::*;
use super::rendezvous::rendezvous_identity;

const LABEL: &str = "tail1234.ts.net/100.101.1.2";

/// Waits until the relay has registered the rendezvous of `label` (its uplink answered and the relay checked it).
async fn reachable(relay: &str, label: &str, me_too: bool) {
    let meet = node_id(rendezvous_identity(label).unwrap().sign_pub());
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let ok = match dial(&NetEnv::system(), relay, &meet, &DialOptions::default()).await {
            Ok(c) => {
                let r = tokio::time::timeout(Duration::from_secs(2), c.recv()).await;
                c.close(close_code::NORMAL).await;
                matches!(r, Ok(Ok(_)))
            }
            Err(_) => false,
        };
        if ok == me_too {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "rendezvous {label}: not as expected in time"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a condition after ready, never a sleep then read
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn names(v: &serde_json::Value) -> Vec<String> {
    let mut n: Vec<String> = v["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap().to_owned())
        .collect();
    n.sort();
    n
}

fn json(b: &[u8]) -> serde_json::Value {
    serde_json::from_slice(b).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(b)))
}

fn relay_line(label: &str) -> Vec<u8> {
    format!("{{\"op\":\"join.code.relay\",\"label\":\"{label}\"}}\n").into_bytes()
}

fn join_line(address: &str, name: &str) -> Vec<u8> {
    format!("{{\"op\":\"join.code\",\"address\":\"{address}\",\"rendezvous\":\"{LABEL}\",\"name\":\"{name}\"}}\n")
        .into_bytes()
}

/// `TestCodeJoinThroughTheRelayRendezvous` between two Rust nodes, and `TestCodeJoinRendezvousOnlyWhileOpen`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rust_to_rust_through_the_rendezvous() {
    let go = json(include_bytes!(
        "../../../tests/go_recorded/codes_rendezvous.json"
    ));
    for (address, joiner) in [("127.0.0.1:9", "joiner"), ("10.255.255.1:9", "gjoiner")] {
        relay_join(address, joiner, &go).await;
    }
}

async fn relay_join(address: &str, joiner: &str, go: &serde_json::Value) {
    let rt = tempfile::Builder::new()
        .prefix("p2g-relay-")
        .tempdir_in("/tmp")
        .unwrap();
    let (_relay, url) = RelayChild::relay(rt.path());
    let a = scratch("member", std::slice::from_ref(&url));
    let an = start(
        &a,
        Setup {
            sessions: true,
            ..Setup::default()
        },
    )
    .await;
    let b = scratch(joiner, std::slice::from_ref(&url));
    let bn = start(&b, Setup::default()).await;
    assert_eq!(
        call(&an.sock, &relay_line("has space")).await,
        b"{\"error\":\"join.code.relay: invalid label\"}\n"
    );
    let open = call(&an.sock, &relay_line(LABEL)).await;
    assert_eq!(
        open,
        b"{\"t\":\"code-join-relay\",\"open\":true,\"relays\":1,\"up\":true}\n"
    );
    assert_eq!(json(&open), go["member"]["open"]);
    reachable(&url, LABEL, true).await;
    // another join.code.relay with the label keeps it open
    assert_eq!(call(&an.sock, &relay_line(LABEL)).await, open);
    let mut watch = Client::verified(&an.sock).await;
    watch.send(b"{\"op\":\"join.code.watch\"}\n").await;
    watch.line().await;
    let mut join = Client::verified(&bn.sock).await;
    join.send(&join_line(address, joiner)).await;
    let code = join.json().await;
    assert_eq!(
        (code["t"].as_str(), code["path"].as_str()),
        (Some("code"), Some("relay")),
        "{code}"
    );
    assert_eq!(code["t"], go["joiner"]["type"]);
    assert_eq!(code["path"], go["joiner"]["path"]);
    let w = watch.json().await;
    assert_eq!(w["requests"][0]["code"], code["code"]);
    assert_eq!(w["requests"][0]["name"], joiner);
    if joiner == "joiner" {
        assert_eq!(w["requests"][0]["name"], go["member"]["watchedName"]);
    }
    let id = w["requests"][0]["id"].as_str().unwrap();
    let accepted = call(
        &an.sock,
        format!("{{\"op\":\"join.code.answer\",\"id\":\"{id}\",\"accept\":true}}\n").as_bytes(),
    )
    .await;
    assert_eq!(json(&accepted)["state"], "accepted");
    assert_eq!(json(&accepted)["state"], go["member"]["accepted"]);
    join.send(b"{\"op\":\"confirm\"}\n").await;
    let end = join.json().await;
    let expected = if joiner == "joiner" {
        &go["member"]["names"]
    } else {
        &go["joiner"]["names"]
    };
    assert_eq!(serde_json::json!(names(&end)), *expected, "{end}");
    until("the member sees the joiner", || {
        an.core.view().members.len() == 2
    })
    .await;
    let members = call(&an.sock, b"{\"op\":\"ls\"}\n").await;
    assert_eq!(serde_json::json!(names(&json(&members))), *expected);
    // closed: the rendezvous answers nobody
    assert_eq!(
        call(&an.sock, &relay_line("")).await,
        b"{\"t\":\"code-join-relay\",\"open\":false}\n"
    );
    reachable(&url, LABEL, false).await;
    an.stop().await;
    bn.stop().await;
}

/// `TestCodeJoinMagicDNSUnreachableUsesTheRendezvous`: a MagicDNS name that answers in the tailnet but whose listener
/// does not still falls back to the rendezvous.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreachable_magicdns_name_uses_the_rendezvous() {
    let rt = tempfile::Builder::new()
        .prefix("p2g-relay-")
        .tempdir_in("/tmp")
        .unwrap();
    let (_relay, url) = RelayChild::relay(rt.path());
    let a = scratch("member", std::slice::from_ref(&url));
    let an = start(
        &a,
        Setup {
            sessions: true,
            ..Setup::default()
        },
    )
    .await;
    call(&an.sock, &relay_line(LABEL)).await;
    reachable(&url, LABEL, true).await;
    let (_h, dialer) = super::magicdns_tests::hook("100.101.1.2", None);
    let b = scratch("joiner", std::slice::from_ref(&url));
    let codes = super::Options {
        magicdns: Some(dialer),
        ..super::Options::default()
    };
    let bn = start(
        &b,
        Setup {
            codes: Some(codes),
            ..Setup::default()
        },
    )
    .await;
    let mut join = Client::verified(&bn.sock).await;
    join.send(&join_line(
        &format!("{}:47021", super::magicdns_tests::NAME),
        "joiner",
    ))
    .await;
    let code = join.json().await;
    assert_eq!(code["path"], "relay", "{code}");
    drop(join);
    an.stop().await;
    bn.stop().await;
}
