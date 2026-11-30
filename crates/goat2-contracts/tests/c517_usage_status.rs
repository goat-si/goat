use goat2_contracts::{ProviderUsageSnapshot, ProviderWireUsage};
use serde_json::{Value, json};

fn snapshot() -> Value {
    json!({"providerInstanceId":"codex","accountId":"acct","checkedAt":"2026-11-30T00:00:00Z","windows":[]})
}

#[test]
fn usage_status_rides_on_both_types_and_stays_optional() {
    for status in ["unavailable", "stale", "a_future_status"] {
        let mut v = snapshot();
        v["status"] = json!(status);
        let snap: ProviderUsageSnapshot = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&snap).unwrap(), v);
        let wire = serde_json::to_value(ProviderWireUsage::from(snap)).unwrap();
        assert_eq!(wire["status"], json!(status));
        assert!(wire.get("accountId").is_none());
    }
    let old: ProviderUsageSnapshot = serde_json::from_value(snapshot()).unwrap();
    let wire = serde_json::to_value(ProviderWireUsage::from(old)).unwrap();
    assert!(wire.get("status").is_none(), "absent stays absent");
}

#[test]
fn usage_status_is_absent_only() {
    let mut v = snapshot();
    v["status"] = Value::Null;
    assert!(serde_json::from_value::<ProviderUsageSnapshot>(v).is_err());
    let mut w =
        json!({"providerInstanceId":"codex","checkedAt":"2026-11-30T00:00:00Z","windows":[]});
    w["status"] = Value::Null;
    assert!(serde_json::from_value::<ProviderWireUsage>(w).is_err());
}
