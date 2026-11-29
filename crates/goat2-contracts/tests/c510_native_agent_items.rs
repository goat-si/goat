use goat2_contracts::{Fold, HostFrame};
use serde_json::{Value, json};

fn agent() -> Value {
    json!({"driver":"codex", "subagentId":"agent-1", "itemId":"item-3", "firstItemId":"item-1", "runId":"run-1", "status":"running", "firstSeq":1, "lastSeq":3, "firstAt":"2026-11-30T00:00:00Z", "lastAt":"2026-11-30T00:01:00Z"})
}

fn decodes(v: &Value, is_fold: bool) -> Option<Value> {
    if is_fold {
        serde_json::from_value::<Fold>(v.clone())
            .ok()
            .map(|f| serde_json::to_value(f).unwrap())
    } else {
        serde_json::from_value::<HostFrame>(v.clone())
            .ok()
            .map(|f| serde_json::to_value(f).unwrap())
    }
}

fn bases() -> [(Value, bool); 2] {
    [
        (serde_json::to_value(Fold::default()).unwrap(), true),
        (
            json!({"type":"thread_caught_up", "subId":"s", "threadId":"t", "cursor":{"epoch":"e", "seq":3}}),
            false,
        ),
    ]
}

#[test]
fn native_agent_item_ids_roundtrip_and_stay_optional() {
    for (base, is_fold) in bases() {
        let mut with = base.clone();
        with["nativeAgents"] = json!([agent()]);
        assert_eq!(
            decodes(&with, is_fold),
            Some(with.clone()),
            "item ids must round-trip"
        );
        let mut old = agent();
        old.as_object_mut().unwrap().remove("itemId");
        old.as_object_mut().unwrap().remove("firstItemId");
        let mut without = base.clone();
        without["nativeAgents"] = json!([old]);
        assert_eq!(
            decodes(&without, is_fold),
            Some(without.clone()),
            "older entries read without item ids"
        );
    }
}

#[test]
fn native_agent_item_ids_are_absent_only() {
    for (base, is_fold) in bases() {
        for field in ["itemId", "firstItemId"] {
            for bad in [Value::Null, json!(""), json!(7)] {
                let mut a = agent();
                a[field] = bad.clone();
                let mut v = base.clone();
                v["nativeAgents"] = json!([a]);
                assert!(decodes(&v, is_fold).is_none(), "accepted {field}={bad}");
            }
        }
    }
}
