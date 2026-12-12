use goat2_contracts::{FleetSummary, HostJsonFile, MachineRef, MachineState, MeshHello, codegen};
use serde_json::json;

#[test]
fn nested_engine_group_preserves_future_fields() {
    let input = json!({"pgid": 17, "identity": "engine", "future": {"enabled":true}});
    let group: goat2_contracts::HostEngineGroup = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(serde_json::to_value(group).unwrap(), input);
}

#[test]
fn pgid_i32_bounds_match_schema_and_serde() {
    use goat2_contracts::HostEngineGroup;
    let schema = codegen::schema_value::<HostJsonFile>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let group_schema = codegen::schema_value::<HostEngineGroup>();
    let group_validator = jsonschema::validator_for(&group_schema).unwrap();
    for n in [-2147483649_i64, 2147483648_i64] {
        let group = json!({"pgid": n, "identity": "i"});
        assert!(serde_json::from_value::<HostEngineGroup>(group.clone()).is_err());
        assert!(!group_validator.is_valid(&group));
        let top = json!({"pid":1,"pgid":n,"port":1,"generation":1});
        assert!(serde_json::from_value::<HostJsonFile>(top.clone()).is_err());
        assert!(!validator.is_valid(&top));
        let nested = json!({"pid":1,"pgid":1,"port":1,"generation":1,"engineGroups":[group]});
        assert!(serde_json::from_value::<HostJsonFile>(nested.clone()).is_err());
        assert!(!validator.is_valid(&nested));
    }
}

#[test]
fn fleet_alert_keeps_v1_label_and_action() {
    let alert = json!({"kind":"connection","tone":"warning","machine":{"nodeId":"node-1","name":"Mac"},"key":"node-1:connection","label":"Mac","detail":"Disconnected","action":{"kind":"retry","environmentId":"local"},"lines":["Offline"]});
    let parsed: goat2_contracts::FleetAlert = serde_json::from_value(alert.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), alert);
}

#[test]
fn machine_ref_normalizes_and_rejects_unsafe_values() {
    let m: MachineRef = serde_json::from_value(json!({"nodeId":"node","name":" Mac "})).unwrap();
    assert_eq!(
        serde_json::to_value(m).unwrap(),
        json!({"nodeId":"node","name":"Mac"})
    );
    for v in [
        json!({"nodeId":"","name":"x"}),
        json!({"nodeId":"x\ny","name":"x"}),
        json!({"nodeId":"x","name":"x".repeat(257)}),
    ] {
        assert!(serde_json::from_value::<MachineRef>(v).is_err());
    }
}
#[test]
fn open_state_and_forward_compatible_hello() {
    let s: MachineState = serde_json::from_value(json!("future")).unwrap();
    assert!(matches!(s, MachineState::Unknown(_)));
    assert_eq!(serde_json::to_value(s).unwrap(), json!("future"));
    let good = json!({"protocolVersion":1,"minProtocolVersion":1,"capabilities":["fleet"],"hostVersion":"1.0"});
    let schema = codegen::schema_value::<MeshHello>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&good));
    assert!(serde_json::from_value::<MeshHello>(good.clone()).is_ok());
    let mut bad = good;
    bad["secret-marker"] = json!(1);
    assert!(validator.is_valid(&bad));
    assert!(serde_json::from_value::<MeshHello>(bad).is_ok());
}
#[test]
fn host_file_redacts_and_summary_is_compact() {
    let v = json!({"pid":12,"pgid":12,"port":1234,"generation":1,"token":"token-marker","instance":"i","owner":"app","version":"1","engineGroups":[],"startedAtMs":1,"dataDir":"/tmp/goat"});
    let host: HostJsonFile = serde_json::from_value(v).unwrap();
    assert!(!format!("{host:?}").contains("token-marker"));
    let summary: FleetSummary =
        serde_json::from_value(json!({"waiting":0,"running":0,"goatRunning":true})).unwrap();
    assert!(serde_json::to_vec(&summary).unwrap().len() <= 256);
}

#[test]
fn status_wire_shape_and_validation() {
    use goat2_contracts::{FleetMachine, MachineStatus};
    let status = json!({"machine":{"nodeId":"n1","name":" Mac "},"state":"update_needed","lastSeenAt":"2026-11-29T00:00:00Z","version":"1"});
    let parsed: MachineStatus = serde_json::from_value(status.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(parsed).unwrap()["state"],
        "update_needed"
    );
    assert!(serde_json::from_value::<FleetMachine>(json!({"status":status})).is_ok());
    // #5550/#5551: a remote row names the Pen node it is bound to; only a Pen node id is read, and it round-trips.
    let pen = "tr4fov2pz7xxeexv3efjtt35ou";
    let row: FleetMachine =
        serde_json::from_value(json!({"status":status,"penNodeId":pen})).unwrap();
    assert_eq!(row.pen_node_id.as_deref(), Some(pen));
    assert_eq!(serde_json::to_value(&row).unwrap()["penNodeId"], pen);
    let schema = codegen::schema_value::<FleetMachine>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&json!({"status":status,"penNodeId":pen})));
    for bad in [
        "n1",
        "TR4FOV2PZ7XXEEXV3EFJTT35OU",
        "tr4fov2pz7xxeexv3efjtt35o1",
        "",
    ] {
        let row = json!({"status":status,"penNodeId":bad});
        assert!(
            serde_json::from_value::<FleetMachine>(row.clone()).is_err(),
            "{bad}"
        );
        assert!(!validator.is_valid(&row), "{bad}");
    }
    let absent = serde_json::to_value(
        serde_json::from_value::<FleetMachine>(json!({"status":status})).unwrap(),
    )
    .unwrap();
    assert!(absent.get("penNodeId").is_none());
    assert!(serde_json::from_value::<MachineStatus>(json!({"state":"online"})).is_err());
    assert!(
        serde_json::from_value::<MachineStatus>(
            json!({"machine":{"nodeId":"n1","name":"x"},"state":"online","lastSeenAt":"bad"})
        )
        .is_err()
    );
    assert!(serde_json::from_value::<MachineRef>(json!({"nodeId":"a/b","name":"x"})).is_err());
    assert!(
        serde_json::from_value::<MachineRef>(json!({"nodeId":"n","name":"😀".repeat(129)}))
            .is_err()
    );
}

#[test]
fn machine_enabled_is_optional_but_never_null() {
    use goat2_contracts::MachineStatus;
    let schema = codegen::schema_value::<MachineStatus>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let base = json!({"machine":{"nodeId":"n1","name":"Mac"},"state":"offline"});
    assert!(validator.is_valid(&base));
    let old: MachineStatus = serde_json::from_value(base.clone()).unwrap();
    assert!(serde_json::to_value(old).unwrap().get("enabled").is_none());
    for enabled in [true, false] {
        let mut value = base.clone();
        value["enabled"] = json!(enabled);
        assert!(validator.is_valid(&value));
        let status: MachineStatus = serde_json::from_value(value).unwrap();
        assert_eq!(serde_json::to_value(status).unwrap()["enabled"], enabled);
    }
    let mut invalid = base;
    invalid["enabled"] = serde_json::Value::Null;
    assert!(!validator.is_valid(&invalid));
    assert!(serde_json::from_value::<MachineStatus>(invalid).is_err());
}

#[test]
fn hello_text_schema_rejects_invalid_values() {
    let schema = codegen::schema_value::<MeshHello>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for text in [
        "",
        "   ",
        "\u{feff}",
        "bad\ntext",
        "bad\u{0085}text",
        "\nhello\n",
    ] {
        for key in ["hostVersion", "capabilities"] {
            let mut v = json!({"protocolVersion":2,"minProtocolVersion":1,"capabilities":["fleet"],"hostVersion":"1"});
            v[key] = if key == "capabilities" {
                json!([text])
            } else {
                json!(text)
            };
            assert!(!validator.is_valid(&v), "{key}: {text:?}");
            assert!(serde_json::from_value::<MeshHello>(v).is_err());
        }
    }
}

#[test]
fn hello_errors_do_not_echo_and_versions_are_checked() {
    for v in [
        json!({"protocolVersion":0,"minProtocolVersion":1,"capabilities":[],"hostVersion":"x"}),
        json!({"protocolVersion":1,"minProtocolVersion":2,"capabilities":[],"hostVersion":"x"}),
        json!({"protocolVersion":1,"minProtocolVersion":1,"capabilities":[{"secret-marker":1}],"hostVersion":"x"}),
    ] {
        let error = serde_json::from_value::<MeshHello>(v)
            .unwrap_err()
            .to_string();
        assert_eq!(error, "invalid mesh hello");
    }
    let mut hello = MeshHello {
        protocol_version: 1,
        min_protocol_version: 1,
        capabilities: vec![],
        host_version: "ok".into(),
    };
    hello.min_protocol_version = 2;
    assert_eq!(
        serde_json::to_value(&hello).unwrap_err().to_string(),
        "invalid mesh hello"
    );
    hello.min_protocol_version = 1;
    hello.capabilities = vec!["bad\n".into()];
    assert_eq!(
        serde_json::to_value(&hello).unwrap_err().to_string(),
        "invalid mesh hello"
    );
}

#[test]
fn mesh_hello_allows_up_to_256_capabilities() {
    let schema = codegen::schema_value::<MeshHello>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for count in [65usize, 256usize] {
        let caps: Vec<String> = (0..count).map(|i| format!("cap.{i}/1")).collect();
        let value = json!({
            "protocolVersion": 1,
            "minProtocolVersion": 1,
            "capabilities": caps,
            "hostVersion": "0.1.0",
        });
        assert!(
            validator.is_valid(&value),
            "schema must accept {count} capabilities"
        );
        let parsed: MeshHello = serde_json::from_value(value.clone())
            .unwrap_or_else(|e| panic!("deserialize must accept {count} capabilities: {e}"));
        assert_eq!(parsed.capabilities.len(), count);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
    }
    let too_many: Vec<String> = (0..257).map(|i| format!("cap.{i}/1")).collect();
    let over = json!({
        "protocolVersion": 1,
        "minProtocolVersion": 1,
        "capabilities": too_many,
        "hostVersion": "0.1.0",
    });
    assert!(
        !validator.is_valid(&over),
        "schema must reject 257 capabilities"
    );
    assert!(serde_json::from_value::<MeshHello>(over).is_err());
    let constructed = MeshHello {
        protocol_version: 1,
        min_protocol_version: 1,
        capabilities: (0..257).map(|i| format!("cap.{i}/1")).collect(),
        host_version: "0.1.0".into(),
    };
    assert_eq!(
        serde_json::to_value(&constructed).unwrap_err().to_string(),
        "invalid mesh hello"
    );
}

#[test]
fn host_sample_boundaries_and_nested_closed_inputs() {
    use goat2_contracts::{HostSample, MachineStatus};
    let schema = codegen::schema_value::<HostSample>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let good = json!({"cpuPercent":10,"memoryUsedBytes":9007199254740991u64,"memoryTotalBytes":9007199254740991u64,"loadPerCore":null,"disk":{"level":"ok","since":"2026-11-29T00:00:00Z","availableBytes":1,"totalBytes":2},"maxThreads":null,"heavySlots":1,"pressure":{"level":"ok","since":"2026-11-29T00:00:00Z","reasons":[],"loadPerCore":null,"eventLoopDelayMs":null},"admission":{"running":0,"waiting":0,"waitingThreadIds":[],"maxRuns":null}});
    assert!(validator.is_valid(&good));
    let parsed: HostSample = serde_json::from_value(good.clone()).unwrap();
    assert!(serde_json::to_value(&parsed).is_ok());
    for key in ["memoryUsedBytes", "memoryTotalBytes"] {
        let mut v = good.clone();
        v[key] = json!(9007199254740992u64);
        assert!(!validator.is_valid(&v));
        assert!(serde_json::from_value::<HostSample>(v).is_err());
    }
    for key in ["loadPerCore", "maxThreads"] {
        let mut v = good.clone();
        v.as_object_mut().unwrap().remove(key);
        assert!(!validator.is_valid(&v));
        assert!(serde_json::from_value::<HostSample>(v).is_err());
    }
    let mut v = good.clone();
    v["loadPerCore"] = json!(-1);
    assert!(!validator.is_valid(&v));
    assert!(serde_json::from_value::<HostSample>(v).is_err());
    for load in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
        let mut s = parsed.clone();
        s.load_per_core = Some(load);
        assert!(serde_json::to_value(s).is_err());
    }
    let status =
        json!({"machine":{"nodeId":"demo-local","name":"x","secret-marker":1},"state":"online"});
    assert!(serde_json::from_value::<MachineStatus>(status.clone()).is_ok());
    let schema = codegen::schema_value::<MachineStatus>();
    assert!(
        jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&status)
    );
}

#[test]
fn host_sample_from_a_peer_without_heavy_slots_reads_as_zero_and_is_written_back() {
    use goat2_contracts::{FleetMachine, HostSample};
    let mut older = json!({"cpuPercent":10,"memoryUsedBytes":1,"memoryTotalBytes":2,"loadPerCore":null,"disk":{"level":"ok","since":"2026-11-29T00:00:00Z","availableBytes":1,"totalBytes":2},"maxThreads":null,"heavySlots":3,"pressure":{"level":"ok","since":"2026-11-29T00:00:00Z","reasons":[],"loadPerCore":null,"eventLoopDelayMs":null},"admission":{"running":0,"waiting":0,"waitingThreadIds":[],"maxRuns":null}});
    older.as_object_mut().unwrap().remove("heavySlots");
    let parsed: HostSample = serde_json::from_value(older.clone()).unwrap();
    assert_eq!(parsed.heavy_slots, 0);
    // Written back with the field, so newer readers and the generated schema see it.
    assert_eq!(serde_json::to_value(&parsed).unwrap()["heavySlots"], 0);
    // A machine row carrying that sample keeps its sample instead of failing whole.
    let machine = json!({"status":{"machine":{"nodeId":"older-peer","name":"Older"},"state":"online"},"sample":older});
    let row: FleetMachine = serde_json::from_value(machine).unwrap();
    assert_eq!(row.sample.map(|s| s.heavy_slots), Some(0));
    // A present value is read as sent; a wrong type is still refused.
    let mut v = serde_json::to_value(&parsed).unwrap();
    v["heavySlots"] = json!(5);
    assert_eq!(
        serde_json::from_value::<HostSample>(v.clone())
            .unwrap()
            .heavy_slots,
        5
    );
    v["heavySlots"] = json!(-1);
    assert!(serde_json::from_value::<HostSample>(v.clone()).is_err());
    v["heavySlots"] = json!(null);
    assert!(serde_json::from_value::<HostSample>(v).is_err());
}

#[test]
fn hello_normalizes_both_directions() {
    let raw = json!({"protocolVersion":2,"minProtocolVersion":1,"capabilities":[" fleet "],"hostVersion":" 1 "});
    let parsed: MeshHello = serde_json::from_value(raw).unwrap();
    assert_eq!(parsed.capabilities, ["fleet"]);
    assert_eq!(parsed.host_version, "1");
    let constructed = MeshHello {
        capabilities: vec![" fleet ".into()],
        host_version: " 1 ".into(),
        ..parsed
    };
    assert_eq!(
        serde_json::to_value(constructed).unwrap()["hostVersion"],
        "1"
    );
}

#[test]
fn id_type_errors_do_not_echo_input() {
    let err =
        serde_json::from_value::<MachineRef>(json!({"nodeId":"demo-local","name":"Mac"})).unwrap();
    assert_eq!(err.node_id, "demo-local");
    let err =
        serde_json::from_value::<MachineRef>(json!({"nodeId":{"secret-marker":1},"name":"Mac"}))
            .unwrap_err()
            .to_string();
    assert!(!err.contains("secret-marker"));
    let err = serde_json::from_value::<MachineRef>(json!({"nodeId":true,"name":"Mac"}))
        .unwrap_err()
        .to_string();
    assert_eq!(err, "invalid MachineRef");
}

#[test]
fn summary_maximum_is_bounded() {
    let s = FleetSummary {
        waiting: u32::MAX,
        running: u32::MAX,
        goat_running: false,
    };
    assert_eq!(serde_json::to_vec(&s).unwrap().len(), 63);
}

#[test]
fn review_host_file_mirrors_writer() {
    let v = json!({"pid":12,"pgid":-12,"port":1234,"generation":1,"token":"token-marker","instance":"i","owner":"app","version":"1","identity":"id","engineGroups":[{"pgid":-42,"identity":"engine"}],"startedAtMs":1,"dataDir":"/tmp/goat","future":{"token":"secret-marker"}});
    let parsed: HostJsonFile = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), v);
    let mut invalid = v;
    invalid["pid"] = json!("token-marker");
    assert!(
        !serde_json::from_value::<HostJsonFile>(invalid)
            .unwrap_err()
            .to_string()
            .contains("token-marker")
    );
}

#[test]
fn review_direct_route_open_and_roundtrips() {
    for route in ["lan", "tailscale", "future"] {
        let v = json!({"machine":{"nodeId":"n","name":"Mac"},"state":"online","directRoute":route});
        let parsed: goat2_contracts::MachineStatus = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), v);
    }
}

#[test]
fn review_closed_record_errors_do_not_echo() {
    let v = json!({"machine":{"nodeId":true,"name":"Mac","sentinel-field":"sentinel-value"},"state":"online"});
    let e = serde_json::from_value::<goat2_contracts::MachineStatus>(v)
        .unwrap_err()
        .to_string();
    assert!(
        !e.contains("sentinel-field") && !e.contains("sentinel-value"),
        "{e}"
    );
}

#[test]
fn review_machine_name_schema_rejects_c1_controls() {
    let v = json!({"nodeId":"n","name":"a\u{0085}b"});
    assert!(serde_json::from_value::<MachineRef>(v.clone()).is_err());
    assert!(
        !jsonschema::validator_for(&codegen::schema_value::<MachineRef>())
            .unwrap()
            .is_valid(&v)
    );
}

#[test]
fn disk_records_are_not_frame_schema_dependencies() {
    for schema in [
        codegen::schema_value::<goat2_contracts::ClientFrame>(),
        codegen::schema_value::<goat2_contracts::HostFrame>(),
    ] {
        let text = schema.to_string();
        assert!(!text.contains("HostJsonFile"));
        assert!(!text.contains("ServerOwnerLogLine"));
    }
}

#[test]
fn owner_log_is_snake_case_and_safe() {
    use goat2_contracts::ServerOwnerLogLine;
    for owner in ["app", "app:install", "service"] {
        let v = json!({"generation":1,"owner":owner,"instance":"i","pid":12,"started_at_ms":2});
        let parsed: ServerOwnerLogLine = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), v);
        assert!(
            jsonschema::validator_for(&codegen::schema_value::<ServerOwnerLogLine>())
                .unwrap()
                .is_valid(&v)
        );
    }
    let v = json!({"generation":9007199254740992u64,"owner":"app","instance":"i","pid":12,"started_at_ms":2});
    assert!(serde_json::from_value::<ServerOwnerLogLine>(v).is_err());
}

#[test]
fn host_old_record_and_bad_nested_values_are_safe() {
    let old = json!({"pid":1,"pgid":1,"port":42,"generation":1});
    let parsed: HostJsonFile = serde_json::from_value(old).unwrap();
    assert!(parsed.token.is_none());
    let bad = json!({"pid":1,"pgid":1,"port":42,"generation":1,"token":"sentinel-value","engineGroups":[{"pgid":"sentinel-value","identity":"i","sentinel-field":1}]});
    let error = serde_json::from_value::<HostJsonFile>(bad)
        .unwrap_err()
        .to_string();
    assert!(!error.contains("sentinel-field") && !error.contains("sentinel-value"));
}

#[test]
fn fleet_closed_boundaries_redact_nested_failures() {
    fn check<T: serde::de::DeserializeOwned>(v: serde_json::Value) {
        let error = match serde_json::from_value::<T>(v) {
            Ok(_) => panic!("expected failure"),
            Err(e) => e.to_string(),
        };
        assert!(
            !error.contains("sentinel-field") && !error.contains("sentinel-value"),
            "{error}"
        );
    }
    let bad = json!({"sentinel-field":"sentinel-value"});
    check::<goat2_contracts::MachineRef>(bad.clone());
    check::<goat2_contracts::MachineStatus>(bad.clone());
    check::<goat2_contracts::HostSample>(bad.clone());
    check::<goat2_contracts::FleetMachine>(bad.clone());
    check::<goat2_contracts::FleetSnapshot>(bad.clone());
    check::<goat2_contracts::FleetAlert>(bad.clone());
    check::<goat2_contracts::FleetAlertAction>(bad.clone());
    check::<goat2_contracts::FleetSummary>(bad.clone());
    check::<goat2_contracts::HostEngineGroup>(bad.clone());
    check::<goat2_contracts::ServerOwnerLogLine>(bad);
    check::<goat2_contracts::FleetSnapshot>(
        json!({"machines":[{"status":{"machine":{"nodeId":"n","name":"Mac"},"state":{"sentinel-field":"sentinel-value"}}}]}),
    );
}
