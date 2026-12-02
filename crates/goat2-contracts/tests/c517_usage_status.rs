use goat2_contracts::{
    MAX_USAGE_STATUS_DETAIL_CHARS, ProviderUsageSnapshot, ProviderWireUsage,
    sanitize_usage_status_detail,
};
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
    assert!(
        wire.get("statusDetail").is_none(),
        "absent statusDetail stays absent"
    );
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

#[test]
fn usage_status_detail_roundtrips_is_absent_only_and_sanitizes_on_wire() {
    let mut v = snapshot();
    v["status"] = json!("unavailable");
    v["statusDetail"] = json!("agy 1.5.19 < 1.5.20 — run agy update");
    let snap: ProviderUsageSnapshot = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(&snap).unwrap(), v);
    let wire_struct = ProviderWireUsage::from(snap);
    let wire = serde_json::to_value(&wire_struct).unwrap();
    assert_eq!(
        wire["statusDetail"],
        json!("agy 1.5.19 < 1.5.20 — run agy update")
    );
    let wire_rt: ProviderWireUsage = serde_json::from_value(wire).unwrap();
    assert_eq!(wire_rt, wire_struct);

    // Absent-only: explicit null is rejected on both types.
    let mut v_null = snapshot();
    v_null["statusDetail"] = Value::Null;
    assert!(serde_json::from_value::<ProviderUsageSnapshot>(v_null).is_err());
    let mut w_null =
        json!({"providerInstanceId":"codex","checkedAt":"2026-11-30T00:00:00Z","windows":[]});
    w_null["statusDetail"] = Value::Null;
    assert!(serde_json::from_value::<ProviderWireUsage>(w_null).is_err());

    // Blank / control-only detail is dropped when converting to wire.
    let mut v_blank = snapshot();
    v_blank["status"] = json!("unavailable");
    v_blank["statusDetail"] = json!("  \t\r\n\u{0007}  ");
    let snap_blank: ProviderUsageSnapshot = serde_json::from_value(v_blank).unwrap();
    let wire_blank = serde_json::to_value(ProviderWireUsage::from(snap_blank)).unwrap();
    assert!(wire_blank.get("statusDetail").is_none());

    // Multi-line + control chars collapse to single ASCII spaces and >256-char strings truncate.
    let long_multiline = format!("  line one\n\tline\u{0000}two  {}  ", "é".repeat(300));
    let mut v_long = snapshot();
    v_long["status"] = json!("unavailable");
    v_long["statusDetail"] = json!(long_multiline);
    let snap_long: ProviderUsageSnapshot = serde_json::from_value(v_long).unwrap();
    let wire_long = ProviderWireUsage::from(snap_long);
    let detail = wire_long.status_detail.expect("non-empty sanitized detail");
    assert_eq!(detail.chars().count(), MAX_USAGE_STATUS_DETAIL_CHARS);
    assert!(detail.starts_with("line one line two "));
    assert!(detail.ends_with('…'));
    assert!(!detail.chars().any(char::is_control));

    // Direct helper check for exact boundary (256 chars stays untruncated) and bidi/zero-width stripping.
    let exact = "a".repeat(MAX_USAGE_STATUS_DETAIL_CHARS);
    assert_eq!(
        sanitize_usage_status_detail(Some(exact.clone())),
        Some(exact)
    );
    assert_eq!(
        sanitize_usage_status_detail(Some("safe\u{202E}bidi\u{200B}text\u{FEFF}".into())),
        Some("safebiditext".into())
    );
    assert_eq!(
        sanitize_usage_status_detail(Some("\u{202E}\u{200B}\u{FEFF}".into())),
        None
    );
}
