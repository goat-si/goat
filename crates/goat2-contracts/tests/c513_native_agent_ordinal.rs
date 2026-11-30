use goat2_contracts::Fold;
use serde_json::{Value, json};

fn agent() -> Value {
    json!({"driver":"codex", "subagentId":"agent-1", "itemId":"item-3", "firstItemId":"item-1", "itemOrdinal":7, "runId":"run-1", "status":"running", "firstSeq":1, "lastSeq":3, "firstAt":"2026-11-30T00:00:00Z", "lastAt":"2026-11-30T00:01:00Z"})
}

fn fold_with(a: Value) -> Value {
    let mut f = serde_json::to_value(Fold::default()).unwrap();
    f["nativeAgents"] = json!([a]);
    f
}

fn decodes(v: &Value) -> Option<Value> {
    serde_json::from_value::<Fold>(v.clone())
        .ok()
        .map(|f| serde_json::to_value(f).unwrap())
}

#[test]
fn item_ordinal_round_trips_and_stays_optional() {
    let with = fold_with(agent());
    assert_eq!(decodes(&with), Some(with.clone()));
    let mut old = agent();
    old.as_object_mut().unwrap().remove("itemOrdinal");
    let without = fold_with(old);
    assert_eq!(decodes(&without), Some(without.clone()));
    let mut max = agent();
    max["itemOrdinal"] = json!(u32::MAX);
    assert!(decodes(&fold_with(max)).is_some());
}

#[test]
fn item_ordinal_is_absent_only_u32() {
    for bad in [
        Value::Null,
        json!(-1),
        json!(4_294_967_296u64),
        json!("7"),
        json!(1.5),
    ] {
        let mut a = agent();
        a["itemOrdinal"] = bad.clone();
        assert!(
            decodes(&fold_with(a)).is_none(),
            "accepted itemOrdinal={bad}"
        );
    }
}

// C5-10 review P2: the item id bound counts UTF-16 units (astral characters count 2).
#[test]
fn item_ids_are_bounded_in_utf16_units() {
    for field in ["itemId", "firstItemId"] {
        for (value, ok) in [
            ("x".repeat(256), true),
            ("x".repeat(257), false),
            ("\u{1F600}".repeat(128), true),
            ("\u{1F600}".repeat(128) + "x", false),
        ] {
            let mut a = agent();
            a[field] = json!(value);
            assert_eq!(
                decodes(&fold_with(a)).is_some(),
                ok,
                "{field} len {}",
                value.len()
            );
        }
    }
}
