//! Wire compatibility of the mux types and the stable status hash.

use serde_json::json;

use super::*;

fn status(collected_at: &str) -> PeerHostStatus {
    serde_json::from_value(json!({
        "machine": {"nodeId": "dev-1", "name": "Dev 1"},
        "serverVersion": "0.0.0", "platform": "linux", "arch": "x86_64",
        "collectedAt": collected_at, "protocolVersion": 1, "minProtocolVersion": 1,
        "capabilities": ["host_status", "live_heads/1"],
        "threads": {"running": 1, "waiting": 0, "queued": 2, "subagentsRunning": 0},
        "providers": [{
            "instanceId": "codex", "driver": "codex", "displayName": "Codex",
            "enabled": true, "status": "ready", "installed": true
        }]
    }))
    .unwrap()
}

#[test]
fn requests_and_responses_without_the_new_fields_read_and_write_as_before() {
    // What an older peer sends and expects.
    let old_request = json!({"reqId": "mux-1", "op": "host_status"});
    let read: PeerMuxRequest = serde_json::from_value(old_request.clone()).unwrap();
    assert_eq!(read, PeerMuxRequest::new("mux-1", PeerMuxOp::HostStatus));
    assert_eq!(serde_json::to_value(&read).unwrap(), old_request);

    let old_response =
        json!({"reqId": "mux-1", "ok": true, "status": status("2026-12-18T00:00:00Z")});
    let read: PeerMuxResponse = serde_json::from_value(old_response.clone()).unwrap();
    assert!(
        !read.status_unchanged && read.status_hash.is_none() && read.live_head_deltas.is_empty()
    );
    assert_eq!(serde_json::to_value(&read).unwrap(), old_response);

    // A new request carries its fields camelCase.
    let new = PeerMuxRequest {
        if_status_hash: Some("ab".into()),
        live_heads_since: Some(LiveHeadsSince {
            store_epoch: 7,
            digest_seq: 3,
        }),
        ..PeerMuxRequest::new("mux-2", PeerMuxOp::LiveHeads)
    };
    let raw = serde_json::to_value(&new).unwrap();
    assert_eq!(raw["ifStatusHash"], "ab");
    assert_eq!(
        raw["liveHeadsSince"],
        json!({"storeEpoch": 7, "digestSeq": 3})
    );
}

#[test]
fn the_status_hash_covers_only_the_slow_changing_part() {
    let a = status("2026-12-18T00:00:00Z");
    let mut b = status("2026-12-18T00:00:15Z");
    b.threads.running = 4;
    b.pressure = None;
    assert_eq!(
        peer_status_hash(&a),
        peer_status_hash(&b),
        "samples and counts are not hashed"
    );
    assert_eq!(peer_status_hash(&a).map(|h| h.len()), Some(64));

    let mut c = status("2026-12-18T00:00:00Z");
    c.providers[0].installed = false;
    assert_ne!(peer_status_hash(&a), peer_status_hash(&c));
    let mut d = status("2026-12-18T00:00:00Z");
    d.capabilities.push("remote_dispatch/1".into());
    assert_ne!(peer_status_hash(&a), peer_status_hash(&d));
}

#[test]
fn an_unchanged_status_is_sent_small_and_completed_from_the_held_copy() {
    let held = status("2026-12-18T00:00:00Z");
    let mut fresh = status("2026-12-18T00:00:15Z");
    fresh.threads.waiting = 1;
    let full_bytes = serde_json::to_vec(&fresh).unwrap().len();
    let light = fresh.clone().without_stable_part();
    let light_bytes = serde_json::to_vec(&light).unwrap().len();
    assert!(light_bytes < full_bytes, "{light_bytes} >= {full_bytes}");
    assert!(light.providers.is_empty() && light.capabilities.is_empty());

    let completed = light.with_stable_part_of(&held);
    assert_eq!(completed, fresh);
    assert_eq!(peer_status_hash(&completed), peer_status_hash(&held));
}
