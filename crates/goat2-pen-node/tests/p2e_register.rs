//! P2-E: `service.register` through `Daemon::install(&ServicesLane)`: a client that skips the implementation check, the `registered` answer
//! with the Rust marker, validation, replacement and its `replaced` notice, the eight-name cap, the holder's ops, a
//! stalled holder's queue, and the end of a registration on stop.
#![cfg(unix)]

#[path = "p2e_support.rs"]
mod support;

use std::time::Duration;

use goat2_pen_node::services::ServicesLane;
use serde_json::json;
use support::*;
use tokio::io::AsyncWriteExt as _;

#[tokio::test]
async fn a_client_without_the_check_registers_too() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let _d = start(s.options(|_| {}), &[&lane]).await;
    let mut c = Client::connect(&s).await;
    c.send(
        format!("{{\"op\":\"service.register\",\"name\":\"echo\",\"port\":7,\"key\":\"{KEY}\"}}\n")
            .as_bytes(),
    )
    .await;
    let j: serde_json::Value = serde_json::from_slice(&c.line().await).unwrap();
    assert_eq!(
        (j["t"].as_str(), j["impl"].as_str()),
        (Some("registered"), Some("rust")),
        "the marker tells a host on Go to drop it: {j}"
    );
    assert_eq!(lane.services().registrations(), 1);
}

#[tokio::test]
async fn registered_answer_carries_the_rust_marker() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let _d = start(s.options(|_| {}), &[&lane]).await;
    let mut c = Client::verified(&s).await;
    c.send(
        format!(
            "{{\"op\":\"service.register\",\"name\":\"echo\",\"port\":4000,\"key\":\"{KEY}\"}}\n"
        )
        .as_bytes(),
    )
    .await;
    let line = c.line().await;
    let j: serde_json::Value = serde_json::from_slice(&line).unwrap();
    let id = j["id"].as_str().unwrap().to_owned();
    assert_eq!(id.len(), 26);
    let want = format!(
        "{{\"id\":\"{id}\",\"impl\":\"rust\",\"name\":\"echo\",\"port\":4000,\"t\":\"registered\"}}\n"
    );
    assert_eq!(
        String::from_utf8(line).unwrap(),
        want,
        "Go's sorted map plus impl"
    );
    assert_eq!(lane.services().registrations(), 1);
    // the holder's half-close releases it: the node closes too
    c.w.shutdown().await.unwrap();
    assert!(c.eof().await);
    until(|| lane.services().registrations() == 0).await;
}

#[tokio::test]
async fn bad_registrations_are_refused_with_go_texts() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let _d = start(s.options(|_| {}), &[&lane]).await;
    for (req, want) in [
        (
            format!(
                "{{\"op\":\"service.register\",\"name\":\"pen\",\"port\":7,\"key\":\"{KEY}\"}}"
            ),
            "a service name is 1 to 32 of a-z 0-9 -, starts with a letter, and is not pen",
        ),
        (
            format!(
                "{{\"op\":\"service.register\",\"name\":\"echo\",\"port\":70000,\"key\":\"{KEY}\"}}"
            ),
            "the port must be 1 to 65535",
        ),
        (
            "{\"op\":\"service.register\",\"name\":\"echo\",\"port\":7,\"key\":\"short\"}"
                .to_owned(),
            "the key must be 32 bytes, base64url without padding",
        ),
    ] {
        let mut c = Client::verified(&s).await;
        c.send(format!("{req}\n").as_bytes()).await;
        assert_eq!(c.json().await, json!({ "error": want }));
    }
    assert_eq!(lane.services().registrations(), 0);
}

#[tokio::test]
async fn a_newer_registration_replaces_the_old_one() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let _d = start(s.options(|l| l.conn_cap = 3), &[&lane]).await;
    let (mut a, ja) = register(&s, "echo", 4000).await;
    let (mut b, jb) = register(&s, "echo", 4001).await;
    assert_eq!(jb["t"], "registered");
    let notice = a.line().await;
    assert_eq!(
        String::from_utf8(notice).unwrap(),
        format!(
            "{{\"t\":\"replaced\",\"id\":\"{}\"}}\n",
            ja["id"].as_str().unwrap()
        )
    );
    assert!(
        a.eof().await,
        "the old holder's connection is half-closed after the notice"
    );
    drop(a);
    assert_eq!(lane.services().registrations(), 1);
    // the old connection's control slot is free once drained: a third and fourth client fit in cap 3
    let mut c = Client::connect(&s).await;
    c.send(b"{\"op\":\"status\"}\n").await;
    assert!(c.line().await.starts_with(b"{\"impl\""));
    // the new registration still answers its ops
    b.send(b"{\"op\":\"service.invite.cancel\",\"id\":\"AAAAAAAAAAAAAAAA\"}\n")
        .await;
    assert_eq!(
        b.json().await["reason"],
        "only the goat2 registration holds clients and invites"
    );
}

#[tokio::test]
async fn a_ninth_name_is_refused() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let _d = start(s.options(|_| {}), &[&lane]).await;
    let mut held = Vec::new();
    for i in 0..8 {
        let (c, j) = register(&s, &format!("svc{i}"), 4000 + i).await;
        assert_eq!(j["t"], "registered");
        held.push(c);
    }
    let (_c, j) = register(&s, "svc9", 4009).await;
    assert_eq!(
        j,
        json!({ "error": "this node already holds 8 service names" })
    );
    // replacing a held name is not a ninth one
    let (_c, j) = register(&s, "svc0", 4010).await;
    assert_eq!(j["t"], "registered");
}

#[tokio::test]
async fn goat2_holder_ops_answer_in_order() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let d = start(s.options(|_| {}), &[&lane]).await;
    let (mut c, _) = register(&s, "goat2", 4000).await;
    let phone = "a".repeat(26);
    let noise = goat2_pen_proto::identity::encode_b64url(&[3u8; 32]);
    c.send(format!("{{\"op\":\"service.clients\",\"gen\":1,\"clients\":[{{\"id\":\"{phone}\",\"noisePub\":\"{noise}\"}}]}}\n").as_bytes())
        .await;
    assert_eq!(c.json().await, json!({"t": "clients", "gen": 1}));
    assert!(lane.services().phone_reachable(d.core.now_ms()));
    assert!(lane.services().client_by_id(&phone).is_some());
    c.send(b"{\"op\":\"service.clients.vouch\",\"gen\":1}\n")
        .await;
    assert_eq!(c.json().await, json!({"t": "vouched", "gen": 1}));
    assert!(
        lane.services().has_solo_blocker(d.core.now_ms()),
        "a listed phone blocks a solo replacement"
    );
    c.send(b"{\"op\":\"service.clients\",\"gen\":1,\"clients\":[]}\n")
        .await;
    assert_eq!(
        c.json().await,
        json!({"t": "refused", "op": "service.clients", "gen": 1, "reason": "gen does not rise above the last list applied on this registration"})
    );
    // this node's own key is never a client
    let own = d.core.keys().noise_pub.clone();
    c.send(format!("{{\"op\":\"service.clients\",\"gen\":2,\"clients\":[{{\"id\":\"{phone}\",\"noisePub\":\"{own}\"}}]}}\n").as_bytes())
        .await;
    assert_eq!(c.json().await["reason"], "a client key is this node's key");
    let expires = d.core.now_ms() + 60_000;
    c.send(format!("{{\"op\":\"service.invite\",\"id\":\"AAAAAAAAAAAAAAAA\",\"psk\":\"{KEY}\",\"expiresAt\":{expires}}}\n").as_bytes())
        .await;
    assert_eq!(
        c.json().await,
        json!({"t": "invite", "id": "AAAAAAAAAAAAAAAA", "direct": []})
    );
    c.send(format!("{{\"op\":\"service.invite\",\"id\":\"AAAAAAAAAAAAAAAA\",\"psk\":\"{KEY}\",\"expiresAt\":{expires}}}\n").as_bytes())
        .await;
    assert_eq!(
        c.json().await["reason"],
        "the registration holds an invite with this id"
    );
    c.send(b"{\"op\":\"service.invite.cancel\",\"id\":\"AAAAAAAAAAAAAAAA\"}\n")
        .await;
    assert_eq!(
        c.json().await,
        json!({"t": "invite-cancelled", "id": "AAAAAAAAAAAAAAAA", "was": "live"})
    );
    c.send(b"{\"op\":\"service.invite.cancel\",\"id\":\"AAAAAAAAAAAAAAAA\"}\n")
        .await;
    assert_eq!(c.json().await["was"], "absent");
    c.send(b"{\"op\":\"nope\"}\n").await;
    assert_eq!(
        c.json().await,
        json!({"t": "refused", "op": "", "reason": "unknown op"})
    );
    c.send(b"not json\n").await;
    assert_eq!(
        c.json().await["reason"],
        "not one JSON object with distinct members"
    );
    // an op line over 4096 bytes ends the registration
    let mut long = b"{\"op\":\"service.invite.cancel\",\"id\":\"".to_vec();
    long.extend(std::iter::repeat_n(b'x', 4100));
    long.extend_from_slice(b"\"}\n");
    c.send(&long).await;
    assert!(c.eof().await);
    until(|| lane.services().registrations() == 0).await;
}

#[tokio::test]
async fn a_holder_that_stops_reading_loses_its_registration() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let _d = start(
        s.options(|l| l.write_timeout = Duration::from_millis(200)),
        &[&lane],
    )
    .await;
    let (mut c, _) = register(&s, "goat2", 4000).await;
    // ops whose answers the holder never reads fill the socket; the bounded write fails and the queue with it
    let op = b"{\"op\":\"service.invite.cancel\",\"id\":\"AAAAAAAAAAAAAAAA\"}\n".repeat(40_000);
    let w = tokio::spawn(async move {
        let _ = tokio::io::AsyncWriteExt::write_all(&mut c.w, &op).await;
        c
    });
    until(|| lane.services().registrations() == 0).await;
    drop(w);
}

#[tokio::test]
async fn stop_ends_every_registration() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let d = start(s.options(|_| {}), &[&lane]).await;
    let (mut c, _) = register(&s, "echo", 4000).await;
    let mut st = Client::verified(&s).await;
    st.send(b"{\"op\":\"stop\"}\n").await;
    assert_eq!(st.line().await, b"{\"ok\":true}\n");
    assert!(
        c.eof().await,
        "the holder's connection ends with the daemon"
    );
    assert!(
        tokio::time::timeout(WAIT, d.task)
            .await
            .unwrap()
            .unwrap()
            .is_ok()
    );
}

#[tokio::test]
async fn the_fail_closed_state_ends_every_registration() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let mut o = s.options(|_| {});
    o.signout_every = Duration::from_millis(20);
    let d = start(o, &[&lane]).await;
    let (mut c, _) = register(&s, "goat2", 4000).await;
    std::fs::write(s.home.path("signout.pending"), b"1\n").unwrap();
    assert!(
        c.eof().await,
        "the holder is closed: no holder op runs after the transition"
    );
    until(|| d.core.fail_closed().is_some() && lane.services().registrations() == 0).await;
    let (_c, j) = register(&s, "goat2", 4000).await;
    assert!(
        j["error"]
            .as_str()
            .unwrap()
            .starts_with("this node failed closed: "),
        "{j}"
    );
}
