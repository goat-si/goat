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
fn thermal_is_known_and_roundtrips_as_an_open_reason() {
    let value = json!({"signal":"thermal","level":"critical","message":"hot"});
    let reason: HostPressureReason = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(reason.signal, goat2_contracts::HostPressureSignal::Thermal);
    assert!(schema::<HostPressureReason>(&value));
    assert_eq!(serde_json::to_value(reason).unwrap(), value);
}

#[test]
fn older_open_reader_preserves_thermal_and_future_signals() {
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum OldKnown {
        Load,
        Cpu,
        Memory,
        Disk,
        EventLoop,
    }
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    #[serde(untagged)]
    enum OldSignal {
        Known(OldKnown),
        Unknown(String),
    }
    for signal in ["thermal", "future_signal"] {
        let encoded = serde_json::to_string(signal).unwrap();
        let old: OldSignal = serde_json::from_str(&encoded).unwrap();
        assert_eq!(old, OldSignal::Unknown(signal.to_owned()));
        assert_eq!(serde_json::to_string(&old).unwrap(), encoded);
        let current: goat2_contracts::HostPressureSignal = serde_json::from_str(&encoded).unwrap();
        assert_eq!(serde_json::to_string(&current).unwrap(), encoded);
    }
    assert!(serde_json::from_str::<goat2_contracts::HostPressureSignal>("42").is_err());
}

#[test]
fn hard_hold_is_optional_and_roundtrips() {
    let legacy = pressure();
    let parsed: HostPressure = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), legacy);
    let mut marked = legacy.clone();
    marked["hardHold"] = json!(true);
    let parsed: HostPressure = serde_json::from_value(marked.clone()).unwrap();
    assert_eq!(parsed.hard_hold, Some(true));
    assert!(schema::<HostPressure>(&legacy));
    assert!(schema::<HostPressure>(&marked));
    assert_eq!(serde_json::to_value(parsed).unwrap(), marked);
    #[derive(serde::Deserialize, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct OldPressure {
        level: goat2_contracts::HostPressureLevel,
        since: String,
        reasons: Vec<HostPressureReason>,
        load_per_core: Option<f64>,
        event_loop_delay_ms: Option<u32>,
    }
    let old: OldPressure = serde_json::from_value(marked.clone()).unwrap();
    assert_eq!(serde_json::to_value(old).unwrap(), legacy);
    for invalid in [json!("true"), json!(1)] {
        marked["hardHold"] = invalid;
        assert!(!schema::<HostPressure>(&marked));
        assert!(serde_json::from_value::<HostPressure>(marked.clone()).is_err());
    }
}

#[test]
fn host_sample_custom_reader_preserves_optional_hard_hold() {
    let mut sample: Value =
        serde_json::from_str(include_str!("fixtures/host_sample/example.json")).unwrap();
    let old: goat2_contracts::HostSample = serde_json::from_value(sample.clone()).unwrap();
    assert_eq!(old.pressure.hard_hold, None);
    sample["pressure"]["hardHold"] = json!(true);
    let current: goat2_contracts::HostSample = serde_json::from_value(sample.clone()).unwrap();
    assert_eq!(current.pressure.hard_hold, Some(true));
    assert_eq!(serde_json::to_value(current).unwrap(), sample);
}

// P15-9: a host sample from a host before `availability` reads as absent and is written back without it; a known
// class round-trips; a value a newer host sends is kept as unknown, never taken for a known class.
#[test]
fn host_sample_availability_is_optional_and_forward_compatible() {
    use goat2_contracts::{HostAvailability, HostSample};
    let mut sample: Value =
        serde_json::from_str(include_str!("fixtures/host_sample/example.json")).unwrap();
    let older: HostSample = serde_json::from_value(sample.clone()).unwrap();
    assert_eq!(older.availability, None);
    assert_eq!(serde_json::to_value(&older).unwrap(), sample);

    sample["availability"] = json!("always_on");
    let current: HostSample = serde_json::from_value(sample.clone()).unwrap();
    assert_eq!(current.availability, Some(HostAvailability::AlwaysOn));
    assert_eq!(serde_json::to_value(current).unwrap(), sample);

    sample["availability"] = json!("hibernates");
    let newer: HostSample = serde_json::from_value(sample.clone()).unwrap();
    assert_eq!(
        newer.availability,
        Some(HostAvailability::Unknown("hibernates".into()))
    );

    sample["availability"] = Value::Null;
    assert!(serde_json::from_value::<HostSample>(sample).is_err());
}
