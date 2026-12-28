//! Golden wire and policy fixtures shared with @goat2/client and Go Pen (packages/goat2-client/fixtures/golden/): the
//! host's serde rules read the same JSON vectors the phone's decoder (packages/goat2-client/src/goldenFixtures.test.ts)
//! and Pen's node id rule (crates/goat2-pen-proto/tests/proto_protocol_vectors.rs) read. A vector one runtime accepts and another refuses is
//! drift between the surfaces.

use goat2_contracts::HostFrame;
use serde_json::Value;
use std::path::Path;

fn load_golden(file: &str, domain: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/goat2-client/fixtures/golden")
        .join(file);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let golden: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(golden["schema"], "goat2-golden/1", "{file}");
    assert_eq!(golden["domain"], domain, "{file}");
    let vectors = golden["vectors"].as_array().cloned().unwrap_or_default();
    assert!(!vectors.is_empty(), "{file} has no vectors");
    vectors
}

fn name(vector: &Value) -> &str {
    vector["name"].as_str().unwrap()
}

#[test]
fn golden_phone_hello_vectors_read_the_same_on_the_host() {
    for vector in load_golden("phone-hello.json", "phone-hello") {
        let parsed = serde_json::from_value::<HostFrame>(vector["frame"].clone());
        let accept = vector["accept"].as_bool().unwrap();
        assert_eq!(parsed.is_ok(), accept, "{}: {parsed:?}", name(&vector));
        if let Ok(frame) = parsed {
            assert_eq!(
                serde_json::to_value(&frame).unwrap(),
                vector["decoded"],
                "{}",
                name(&vector)
            );
        }
    }
}

#[test]
fn golden_pen_node_id_vectors_match_the_phone_id_rule() {
    let hellos = load_golden("phone-hello.json", "phone-hello");
    let minimal = hellos
        .iter()
        .find(|v| name(v) == "minimal")
        .expect("the minimal phone_hello vector");
    for vector in load_golden("pen-node-id.json", "pen-node-id") {
        let mut frame = minimal["frame"].clone();
        frame["phoneId"] = vector["value"].clone();
        let valid = vector["valid"].as_bool().unwrap();
        assert_eq!(
            serde_json::from_value::<HostFrame>(frame).is_ok(),
            valid,
            "{}",
            name(&vector)
        );
    }
}
