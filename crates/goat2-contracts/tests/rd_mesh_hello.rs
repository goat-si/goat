//! R-D real remote links (lane C review, 2026-11-30): the peer stream's mesh_hello frame and the host's disk-only
//! device id -> Pen node bindings.

use goat2_contracts::{HostFrame, MeshCache};
use serde_json::{Value, json};

fn binding(device: &str, node: &str) -> Value {
    json!({"deviceId": device, "penNodeId": node, "firstSeenAt": "2026-11-30T00:00:00Z"})
}

/// Sorted by deviceId and one binding per Pen node: serde refuses both, without echoing ids. JSON Schema cannot say
/// either (uniqueItems compares whole items), so these live here rather than in fixtures/invalid.
#[test]
fn bindings_are_sorted_and_hold_each_node_once() {
    let a = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let b = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    for bindings in [
        json!([binding("device-b", b), binding("device-a", a)]),
        json!([binding("device-a", a), binding("device-b", a)]),
        json!([binding("device-a", a), binding("device-a", b)]),
    ] {
        let err =
            serde_json::from_value::<MeshCache>(json!({"machines": [], "bindings": bindings}))
                .unwrap_err()
                .to_string();
        assert!(err.contains("invalid mesh bindings"), "{err}");
        assert!(!err.contains("device-"), "{err}");
    }
    let ok: MeshCache = serde_json::from_value(
        json!({"machines": [], "bindings": [binding("device-a", a), binding("device-b", b)]}),
    )
    .unwrap();
    assert_eq!(ok.bindings.len(), 2);
    // absent when empty: today's files stay byte-identical
    let empty: MeshCache = serde_json::from_value(json!({"machines": []})).unwrap();
    assert_eq!(serde_json::to_string(&empty).unwrap(), r#"{"machines":[]}"#);
}

/// The frame round-trips byte for byte and today's frames are unchanged by it.
#[test]
fn mesh_hello_round_trips_and_leaves_other_frames_alone() {
    let text = r#"{"type":"mesh_hello","hello":{"protocolVersion":1,"minProtocolVersion":1,"capabilities":["text_append_replace"],"hostVersion":"1"},"machine":{"nodeId":"machine-a","name":"Machine A"}}"#;
    let frame: HostFrame = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&frame).unwrap(), text);
    let ping = r#"{"type":"ping","at":"2026-11-30T00:00:00Z"}"#;
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<HostFrame>(ping).unwrap()).unwrap(),
        ping
    );
}

fn cache_with(bindings: Vec<goat2_contracts::MeshBinding>) -> MeshCache {
    let mut cache: MeshCache = serde_json::from_value(json!({"machines": []})).unwrap();
    cache.bindings = bindings;
    cache
}

fn typed(device: &str, node: &str, at: &str) -> goat2_contracts::MeshBinding {
    serde_json::from_value(json!({"deviceId": device, "penNodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "firstSeenAt": "2026-11-30T00:00:00Z"}))
        .map(|mut b: goat2_contracts::MeshBinding| {
            b.pen_node_id = node.into();
            b.first_seen_at = at.into();
            b
        })
        .unwrap()
}

/// Lane C P2-1: the host cannot write a cache every reader would refuse (the writer checks what the reader checks).
#[test]
fn the_host_cannot_write_bindings_every_reader_would_refuse() {
    let (a, b) = ("aaaaaaaaaaaaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbbbbbbbbbbbb");
    let t = "2026-11-30T00:00:00Z";
    let many: Vec<_> = (0..1001)
        .map(|i| {
            let node: String = format!("{i:026}")
                .chars()
                .map(|c| (b'a' + (c as u8 - b'0')) as char)
                .collect();
            typed(&format!("d{i:04}"), &node, t)
        })
        .collect();
    for bad in [
        vec![typed("device-b", a, t), typed("device-a", b, t)],
        vec![typed("device-a", a, t), typed("device-a", b, t)],
        vec![typed("device-a", a, t), typed("device-b", a, t)],
        many,
        vec![typed("device-a", "NOT-A-NODE", t)],
        vec![typed("device-a", a, "tomorrow")],
    ] {
        assert!(serde_json::to_string(&cache_with(bad)).is_err());
    }
    assert!(
        serde_json::to_string(&cache_with(vec![
            typed("device-a", a, t),
            typed("device-b", b, t)
        ]))
        .is_ok()
    );
}

/// 1000 bindings read; the 1001st is refused by serde and by the schema.
#[test]
fn bindings_hold_1000_and_refuse_the_1001st_in_serde_and_schema() {
    let list = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| {
                let node: String = format!("{i:026}")
                    .chars()
                    .map(|c| (b'a' + (c as u8 - b'0')) as char)
                    .collect();
                binding(&format!("d{i:04}"), &node)
            })
            .collect()
    };
    let schema = goat2_contracts::codegen::schema_value::<MeshCache>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let ok = json!({"machines": [], "bindings": list(1000)});
    assert!(validator.is_valid(&ok));
    assert!(serde_json::from_value::<MeshCache>(ok).is_ok());
    let over = json!({"machines": [], "bindings": list(1001)});
    assert!(!validator.is_valid(&over));
    assert!(serde_json::from_value::<MeshCache>(over).is_err());
}

/// Lane C P2-2: the wait is a named limit.
#[test]
fn the_hello_wait_is_ten_seconds() {
    assert_eq!(goat2_contracts::limits::MESH_HELLO_WAIT_SECS, 10);
}
