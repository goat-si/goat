use goat2_contracts::{
    ClientFrame, HostAdmission, HostDiskPressure, HostPressure, HostPressureReason, codegen,
};
use serde_json::{Value, json};

fn pressure() -> Value {
    json!({"level":"future", "since":"2026-11-29T00:00:00Z", "reasons":[], "loadPerCore":null, "eventLoopDelayMs":null})
}
fn admission() -> Value {
    json!({"running":0,"waiting":0,"waitingThreadIds":[],"maxRuns":null})
}
fn schema<T: schemars::JsonSchema>(value: &Value) -> bool {
    jsonschema::validator_for(&codegen::schema_value::<T>())
        .unwrap()
        .is_valid(value)
}

#[test]
fn open_enums_and_message_normalization() {
    let reason = json!({"signal":"future", "level":"future", "message":"  busy  "});
    let r: HostPressureReason = serde_json::from_value(reason).unwrap();
    assert_eq!(
        serde_json::to_value(r).unwrap(),
        json!({"signal":"future","level":"future","message":"busy"})
    );
    let p = pressure();
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<HostPressure>(p.clone()).unwrap()).unwrap(),
        p
    );
    for message in [" ".to_owned(), "a\nb".to_owned(), "😀".repeat(251)] {
        assert!(
            serde_json::from_value::<HostPressureReason>(
                json!({"signal":"cpu","level":"critical","message":message})
            )
            .is_err()
        );
    }
    for since in ["2026-02-29T00:00:00Z", "tomorrow"] {
        let mut p = pressure();
        p["since"] = json!(since);
        assert!(serde_json::from_value::<HostPressure>(p).is_err());
    }
    for n in [-1.0, -0.1] {
        let mut p = pressure();
        p["loadPerCore"] = json!(n);
        assert!(!schema::<HostPressure>(&p));
        assert!(serde_json::from_value::<HostPressure>(p).is_err());
    }
    let disk = json!({"level":"future","since":"2026-11-29T00:00:00Z","availableBytes":9007199254740992u64,"totalBytes":2});
    assert!(!schema::<HostDiskPressure>(&disk));
    assert!(serde_json::from_value::<HostDiskPressure>(disk).is_err());
}
#[test]
fn null_versus_absent() {
    for field in ["loadPerCore", "eventLoopDelayMs"] {
        let mut p = pressure();
        assert!(schema::<HostPressure>(&p));
        assert!(serde_json::from_value::<HostPressure>(p.clone()).is_ok());
        p.as_object_mut().unwrap().remove(field);
        assert!(
            !schema::<HostPressure>(&p),
            "schema accepted missing {field}"
        );
        assert!(
            serde_json::from_value::<HostPressure>(p).is_err(),
            "serde accepted missing {field}"
        );
    }
    let mut a = admission();
    assert!(schema::<HostAdmission>(&a));
    assert!(serde_json::from_value::<HostAdmission>(a.clone()).is_ok());
    a.as_object_mut().unwrap().remove("maxRuns");
    assert!(!schema::<HostAdmission>(&a));
    assert!(serde_json::from_value::<HostAdmission>(a).is_err());
}
#[test]
fn caps() {
    let mut p = pressure();
    p["reasons"] = json!(vec![
        json!({"signal":"cpu","level":"critical","message":"busy"});
        16
    ]);
    assert!(schema::<HostPressure>(&p));
    assert!(serde_json::from_value::<HostPressure>(p.clone()).is_ok());
    p["reasons"]
        .as_array_mut()
        .unwrap()
        .push(json!({"signal":"cpu","level":"critical","message":"busy"}));
    assert!(!schema::<HostPressure>(&p));
    assert!(serde_json::from_value::<HostPressure>(p).is_err());
    let mut a = admission();
    a["waitingThreadIds"] = json!(vec!["thread-1"; 1000]);
    assert!(schema::<HostAdmission>(&a));
    assert!(serde_json::from_value::<HostAdmission>(a.clone()).is_ok());
    a["waitingThreadIds"]
        .as_array_mut()
        .unwrap()
        .push(json!("thread-1"));
    assert!(!schema::<HostAdmission>(&a));
    assert!(serde_json::from_value::<HostAdmission>(a).is_err());
}
#[test]
fn closed_frame_refusal() {
    let mut frame = json!({"type":"subscribe_host_status","subId":"s"});
    assert!(schema::<ClientFrame>(&frame));
    assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_ok());
    frame["sentinel_secret"] = json!("private");
    assert!(!schema::<ClientFrame>(&frame));
    let e = serde_json::from_value::<ClientFrame>(frame)
        .unwrap_err()
        .to_string();
    assert_eq!(e, "invalid client frame");
    assert!(!e.contains("sentinel_secret"));
}

#[test]
fn writers_refuse_invalid_values() {
    let mut p: HostPressure = serde_json::from_value(pressure()).unwrap();
    p.load_per_core = Some(f64::NAN);
    assert!(serde_json::to_value(&p).is_err());
    p.load_per_core = Some(-1.0);
    assert!(serde_json::to_value(&p).is_err());
    p.load_per_core = None;
    p.since = "2026-02-29T00:00:00Z".into();
    assert!(serde_json::to_value(&p).is_err());
    p.since = "2026-11-29T00:00:00Z".into();
    let reason: HostPressureReason =
        serde_json::from_value(json!({"signal":"cpu","level":"critical","message":"busy"}))
            .unwrap();
    p.reasons = vec![reason; 17];
    assert!(serde_json::to_value(&p).is_err());
    let mut a: HostAdmission = serde_json::from_value(admission()).unwrap();
    a.waiting_thread_ids = vec![serde_json::from_value(json!("thread-1")).unwrap(); 1001];
    assert!(serde_json::to_value(&a).is_err());
}

#[test]
fn typescript_requires_nullable_fields() {
    let generated = codegen::render_typescript().unwrap();
    let p = &generated["packages/contracts-rs/src/generated/HostPressure.ts"];
    assert!(p.contains("loadPerCore: number | null"));
    assert!(p.contains("eventLoopDelayMs: number | null"));
    let a = &generated["packages/contracts-rs/src/generated/HostAdmission.ts"];
    assert!(a.contains("maxRuns: number | null"));
}

#[test]
fn built_in_skills_are_canonical_and_absent_only() {
    use goat2_contracts::HostFrame;
    let legacy: HostFrame =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    assert_eq!(
        serde_json::to_string(&legacy).unwrap(),
        include_str!("fixtures/c542_old_status_compact.txt")
    );
    let legacy_json = serde_json::to_value(&legacy).unwrap();
    assert!(legacy_json.get("builtInSkills").is_none());
    let mut trimmed_duplicate = legacy_json.clone();
    trimmed_duplicate["builtInSkills"] = json!(["a", " a "]);
    assert!(schema::<HostFrame>(&trimmed_duplicate));
    assert!(serde_json::from_value::<HostFrame>(trimmed_duplicate).is_err());
    let mut value = legacy_json.clone();
    value["builtInSkills"] = json!([" zeta ", "alpha"]);
    let decoded: HostFrame = serde_json::from_value(value).unwrap();
    assert_eq!(
        serde_json::to_value(decoded).unwrap()["builtInSkills"],
        json!(["alpha", "zeta"])
    );
    for invalid in [
        json!(null),
        json!([" "]),
        json!(["a", " a "]),
        json!(["😀".repeat(65)]),
        json!(vec!["a"; 65]),
    ] {
        let mut value = legacy_json.clone();
        value["builtInSkills"] = invalid;
        assert!(serde_json::from_value::<HostFrame>(value).is_err());
    }
    let mut empty = legacy_json;
    empty["builtInSkills"] = json!([]);
    assert!(
        serde_json::to_value(serde_json::from_value::<HostFrame>(empty).unwrap())
            .unwrap()
            .get("builtInSkills")
            .is_none()
    );
}
