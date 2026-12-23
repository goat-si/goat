//! The daemon half of the host switch (blueprint "Host opt-in switch contract"; P1-C's client): the `continue` reply,
//! exactly one more request, the same answers for a client that skips the check (Phase 4b), `impl.yield` without
//! the `down` marker, `stop` with it, the `impl` marker in `status` and `watch.snapshot`, and Go's error shapes.
#![cfg(unix)]

mod common;

use common::*;
use goat2_pen_node::StopReason;
use goat2_pen_node::control::COMPACT_STATUS_MAX;
use goat2_pen_proto::control::{GO_OPS, holder, side_effect_free};

#[tokio::test]
async fn continue_answers_compactly_and_serves_one_more_request() {
    let s = scratch(&[]);
    let d = start(&s, s.options(), &[]).await;
    let mut c = Client::connect(&s.sock()).await;
    c.send(CHECK).await;
    let compact = c.line().await;
    assert!(compact.len() < COMPACT_STATUS_MAX);
    let v: serde_json::Value = serde_json::from_slice(&compact).unwrap();
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 4, "{v}");
    assert!(compact.starts_with(b"{\"impl\":\"rust\",\"version\":\"dev\",\"pid\":"));
    assert_eq!(v["features"], serde_json::json!([]));
    assert_eq!(v["pid"].as_u64(), Some(u64::from(std::process::id())));
    // exactly one more request, then the connection ends after its answer
    c.send(b"{\"op\":\"ls\"}\n").await;
    let ls = c.json().await;
    assert_eq!(ls["self"], d.core.keys().node_id.as_str());
    c.send_late(b"{\"op\":\"ls\"}\n").await;
    assert!(c.line().await.is_empty(), "a third request is never read");
    // a second continue on the verified connection is a plain status
    let mut c = Client::verified(&s.sock()).await;
    c.send(CHECK).await;
    let full = c.json().await;
    assert_eq!(full["nodeId"], d.core.keys().node_id.as_str());
    // a check that never sends the request is closed at the request deadline
    let s2 = scratch(&[]);
    let mut o = s2.options();
    o.limits = limits(|l| l.request_timeout = std::time::Duration::from_millis(200));
    let _d2 = start(&s2, o, &[]).await;
    let mut c = Client::connect(&s2.sock()).await;
    c.send(CHECK).await;
    assert!(!c.line().await.is_empty());
    assert!(
        c.line().await.is_empty(),
        "no second line: closed after the request timeout"
    );
}

/// Phase 4b: Go's goat2-pen, which knows no implementation check, gets the same answers as a client that made it.
#[tokio::test]
async fn a_client_without_the_check_is_served_like_one_with_it() {
    let s = scratch(&[]);
    let d = start(&s, s.options(), &[]).await;
    let mut ops: Vec<&str> = GO_OPS.to_vec();
    ops.extend([
        holder::CLIENTS_OP,
        holder::INVITE_OP,
        holder::CANCEL_OP,
        holder::VOUCH_OP,
        "bogus",
        "",
    ]);
    let mut served = 0;
    for op in ops {
        if side_effect_free(op) || op == "stop" {
            continue;
        }
        let line = format!("{}\n", serde_json::json!({ "op": op }));
        let plain = call(&s.sock(), line.as_bytes()).await;
        assert_ne!(plain, UNVERIFIED, "{op}");
        assert_eq!(
            plain,
            call_verified(&s.sock(), line.as_bytes()).await,
            "{op}"
        );
        served += 1;
    }
    assert!(served >= 55, "{served}");
    // bound-invite lines, in any member case and with null, go the same way (no lane serves them here)
    for line in [
        "{\"op\":\"invite\",\"subject\":null}\n",
        "{\"OP\":\"invite\",\"Subject\":{\"kind\":\"node\"}}\n",
        "{\"op\":\"invite\",\"mintId\":\"m\",\"expiresAt\":1}\n",
    ] {
        assert_eq!(
            call(&s.sock(), line.as_bytes()).await,
            b"{\"error\":\"unknown op \\\"invite\\\"\"}\n",
            "{line}"
        );
    }
    let st: serde_json::Value =
        serde_json::from_slice(&call(&s.sock(), b"{\"op\":\"status\"}\n").await).unwrap();
    assert_eq!(st["impl"], "rust");
    assert_eq!(
        call(&s.sock(), b"not json\n").await,
        b"{\"error\":\"bad request\"}\n"
    );
    assert_eq!(
        call(&s.sock(), b"[1]\n").await,
        b"{\"error\":\"bad request\"}\n"
    );
    // goat2-pen down: the daemon ends and the marker keeps the host from starting it again
    assert!(!s.path("down").exists());
    assert_eq!(
        call(&s.sock(), b"{\"op\":\"stop\"}\n").await,
        b"{\"ok\":true}\n"
    );
    assert_eq!(
        tokio::time::timeout(WAIT, d.task).await.unwrap().unwrap(),
        Ok(StopReason::Stopped)
    );
    assert!(s.path("down").exists());
}

#[tokio::test]
async fn status_and_snapshot_carry_the_marker_first() {
    let s = scratch(&["https://relay.example"]);
    let d = start(&s, s.options(), &[]).await;
    let st = call(&s.sock(), b"{\"op\":\"status\"}\n").await;
    assert!(st.starts_with(b"{\"impl\":\"rust\",\"nodeId\":"));
    let v: serde_json::Value = serde_json::from_slice(&st).unwrap();
    assert_eq!(v["uplink"], "anonymous");
    assert_eq!(
        v["relays"],
        serde_json::json!([{"url":"https://relay.example","uplink":"anonymous"}])
    );
    assert!(v.get("features").is_none(), "no feature is served yet (D9)");
    assert!(v.get("failClosed").is_none());
    let mut c = Client::connect(&s.sock()).await;
    c.send(b"{\"op\":\"watch.snapshot\"}\n").await;
    let f = c.line().await;
    assert!(
        f.starts_with(b"{\"impl\":\"rust\",\"t\":\"snapshot\",\"gen\":2,"),
        "{}",
        String::from_utf8_lossy(&f)
    );
    let mut w = Client::connect(&s.sock()).await;
    w.send(b"{\"op\":\"watch\"}\n").await;
    let first = w.json().await;
    assert_eq!(first["t"], "view");
    assert_eq!(first["members"][0]["name"], "node-a");
    // a relay change publishes the next frame with a raised generation
    d.core.relays().hold("signed-out");
    d.core.publish_relays();
    let next = c.line().await;
    assert!(next.starts_with(b"{\"impl\":\"rust\",\"t\":\"snapshot\",\"gen\":3,"));
}

#[tokio::test]
async fn impl_yield_stops_without_the_down_marker() {
    let s = scratch(&[]);
    let d = start(&s, s.options(), &[]).await;
    assert_eq!(
        call(&s.sock(), b"{\"op\":\"impl.yield\"}\n").await,
        b"{\"t\":\"yielding\"}\n"
    );
    let r = tokio::time::timeout(WAIT, d.task).await.unwrap().unwrap();
    assert_eq!(r, Ok(StopReason::Yielded));
    assert!(!s.path("down").exists());
    assert!(!s.sock().exists() && !s.path("daemon.json").exists());
}

#[tokio::test]
async fn stop_needs_the_check_and_writes_down() {
    let s = scratch(&[]);
    let d = start(&s, s.options(), &[]).await;
    assert!(s.path("daemon.json").exists());
    assert_eq!(
        call_verified(&s.sock(), b"{\"op\":\"stop\"}\n").await,
        b"{\"ok\":true}\n"
    );
    let r = tokio::time::timeout(WAIT, d.task).await.unwrap().unwrap();
    assert_eq!(r, Ok(StopReason::Stopped));
    assert!(s.path("down").exists());
    // a second daemon on a home whose lock is held is refused
    let s2 = scratch(&[]);
    let _d2 = start(&s2, s2.options(), &[]).await;
    let d3 = goat2_pen_node::Daemon::new(s2.options()).unwrap();
    let e = d3
        .run(std::future::pending())
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        e,
        "a pen daemon is already running for this state directory"
    );
}
