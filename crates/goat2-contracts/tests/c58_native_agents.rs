use goat2_contracts::{Fold, HostFrame};
use serde_json::{Value, json};

fn agent() -> Value {
    json!({"driver":"codex", "subagentId":"agent-1", "runId":"run-1", "status":"running", "title":"Research", "task":"Inspect", "model":"model", "childThreadId":"child", "firstSeq":1, "lastSeq":2, "firstAt":"2026-11-30T00:00:00Z", "lastAt":"2026-11-30T00:01:00Z"})
}
fn fold() -> Value {
    serde_json::to_value(Fold::default()).unwrap()
}
fn frame() -> Value {
    json!({"type":"thread_caught_up", "subId":"s", "threadId":"t", "cursor":{"epoch":"e", "seq":2}})
}

#[test]
fn native_agents_roundtrip_and_old_data() {
    for (mut v, is_fold) in [(fold(), true), (frame(), false)] {
        let old = v.clone();
        v["nativeAgents"] = json!([agent()]);
        v["nativeAgentsTruncated"] = json!(2);
        v["nativeAgentsFrom"] = json!(1);
        let roundtrip = |v: Value| {
            if is_fold {
                serde_json::to_value(serde_json::from_value::<Fold>(v).unwrap()).unwrap()
            } else {
                serde_json::to_value(serde_json::from_value::<HostFrame>(v).unwrap()).unwrap()
            }
        };
        assert_eq!(roundtrip(old.clone()), old);
        assert_eq!(roundtrip(v.clone()), v);
    }
}

#[test]
fn native_agents_reject_invalid_data() {
    for (base, is_fold) in [(fold(), true), (frame(), false)] {
        let mut cases = vec![];
        for field in ["nativeAgents", "nativeAgentsTruncated", "nativeAgentsFrom"] {
            let mut v = base.clone();
            v[field] = Value::Null;
            cases.push(v);
        }
        let mut v = base.clone();
        v["nativeAgents"] = json!(vec![agent(); 257]);
        cases.push(v);
        for (field, value) in [
            ("firstAt", json!("bad")),
            ("title", json!("x".repeat(201))),
            ("title", Value::Null),
        ] {
            let mut a = agent();
            a[field] = value;
            let mut v = base.clone();
            v["nativeAgents"] = json!([a]);
            cases.push(v);
        }
        for v in cases {
            let ok = if is_fold {
                serde_json::from_value::<Fold>(v.clone()).is_ok()
            } else {
                serde_json::from_value::<HostFrame>(v.clone()).is_ok()
            };
            assert!(!ok, "accepted {v}");
        }
    }
}
