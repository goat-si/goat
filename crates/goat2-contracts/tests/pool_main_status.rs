//! `host_status.poolMain` (W2-Pool multi-desktop Bot home) is additive: a host with the Pool off or
//! holding the main writes today's bytes, an older status reads as no Pool main, and an id a
//! `MachineRef` refuses is refused here too, on read and on write.
use goat2_contracts::*;

fn status(pool_main: Option<serde_json::Value>) -> serde_json::Value {
    let mut value: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    if let Some(main) = pool_main {
        value["poolMain"] = main;
    }
    value
}

fn pool_main_of(frame: &HostFrame) -> Option<PoolMainBot> {
    let HostFrame::HostStatus { pool_main, .. } = frame else {
        panic!("host_status")
    };
    pool_main.clone()
}

#[test]
fn a_status_without_the_field_has_no_pool_main_and_writes_none() {
    let frame: HostFrame = serde_json::from_value(status(None)).unwrap();
    assert_eq!(pool_main_of(&frame), None);
    assert!(
        serde_json::to_value(&frame)
            .unwrap()
            .get("poolMain")
            .is_none()
    );
}

#[test]
fn the_pool_main_round_trips_and_validates_against_the_schema() {
    let input = status(Some(
        serde_json::json!({ "botId": "goat", "nodeId": "m-home.1" }),
    ));
    let frame: HostFrame = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(
        pool_main_of(&frame),
        Some(PoolMainBot::new("goat", "m-home.1").unwrap())
    );
    assert_eq!(
        serde_json::to_value(&frame).unwrap()["poolMain"],
        input["poolMain"]
    );
    let schema = codegen::schema_value::<HostFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&input));
    assert!(!validator.is_valid(&status(Some(serde_json::json!({ "botId": "goat" })))));
}

#[test]
fn ids_a_machine_ref_refuses_are_refused() {
    for main in [
        serde_json::json!({ "botId": "goat", "nodeId": "" }),
        serde_json::json!({ "botId": "goat", "nodeId": "bad id" }),
        serde_json::json!({ "botId": "goat", "nodeId": "m", "extra": 1 }),
        serde_json::Value::Null,
    ] {
        assert!(
            serde_json::from_value::<HostFrame>(status(Some(main.clone()))).is_err(),
            "{main}"
        );
    }
    assert_eq!(PoolMainBot::new("goat", "bad id"), None);
    assert_eq!(PoolMainBot::new(" ", "m-home"), None);
    let unsendable = PoolMainBot {
        bot_id: BotId::new("goat"),
        node_id: "bad id".into(),
    };
    assert!(serde_json::to_value(unsendable).is_err());
}

#[test]
fn auto_hub_owner_round_trips_with_remapped_main_and_full_precision() {
    let mut input = status(Some(serde_json::json!({"botId":"goat-2","nodeId":"hub"})));
    input["poolOwner"] = serde_json::json!({
        "v":1, "clusterId":"0531f674-e63c-46ca-97ec-c80bbde81c3a",
        "generation":"18446744073709551615", "rosterRevision":"9007199254740993",
        "nodeId":"hub", "phase":"ready", "roster":{"origin/goat":"goat-2"}
    });
    let schema = codegen::schema_value::<HostFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for phase in ["ready", "preparing", "unavailable"] {
        input["poolOwner"]["phase"] = phase.into();
        let frame: HostFrame = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&frame).unwrap()["poolOwner"],
            input["poolOwner"]
        );
        assert!(validator.is_valid(&input));
    }
    for (key, value) in [
        ("v", serde_json::json!(2)),
        ("phase", "unknown".into()),
        ("nodeId", "bad id".into()),
        ("generation", "-1".into()),
        ("rosterRevision", 1.into()),
        ("roster", serde_json::json!({})),
    ] {
        let mut invalid = input.clone();
        invalid["poolOwner"][key] = value;
        assert!(
            serde_json::from_value::<HostFrame>(invalid.clone()).is_err(),
            "{key}"
        );
        assert!(!validator.is_valid(&invalid), "{key}");
    }
    input["poolOwner"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<HostFrame>(input).is_err());
    let legacy: HostFrame = serde_json::from_value(status(None)).unwrap();
    assert!(
        serde_json::to_value(legacy)
            .unwrap()
            .get("poolOwner")
            .is_none()
    );
}

#[test]
fn auto_hub_roster_and_counters_reject_ambiguous_destinations() {
    let mut owner = PoolOwner {
        v: 1,
        cluster_id: "0531f674-e63c-46ca-97ec-c80bbde81c3a".into(),
        generation: 1,
        roster_revision: 1,
        node_id: "hub".into(),
        phase: PoolOwnerPhase::Ready,
        roster: [("a/goat".into(), "mapped".into())].into(),
    };
    let wire = serde_json::to_value(&owner).unwrap();
    for text in ["0", "01", "+1", "18446744073709551616"] {
        let mut invalid = wire.clone();
        invalid["generation"] = text.into();
        assert!(serde_json::from_value::<PoolOwner>(invalid).is_err());
    }
    for (logical, physical) in [
        ("b/goat", "mapped"),
        ("missing-origin", "member"),
        ("b/goat/extra", "member"),
        ("b/goat", ".."),
    ] {
        let mut invalid = owner.clone();
        invalid.roster.insert(logical.into(), physical.into());
        assert!(serde_json::to_value(invalid).is_err());
        let mut input = wire.clone();
        input["roster"][logical] = physical.into();
        assert!(serde_json::from_value::<PoolOwner>(input).is_err());
    }
    owner.roster = (0..256)
        .map(|n| (format!("a/id{n}"), format!("id{n}")))
        .collect();
    let mut full = serde_json::to_value(&owner).unwrap();
    let schema = codegen::schema_value::<PoolOwner>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&full));
    full["roster"]["a/extra"] = "extra".into();
    assert!(!validator.is_valid(&full));
    assert!(serde_json::from_value::<PoolOwner>(full).is_err());
    owner.v = 2;
    assert!(serde_json::to_value(owner).is_err());
}

#[test]
fn chat_tab_target_and_owner_round_trip_without_opening_the_frame() {
    use goat2_contracts::ClientFrame;
    let frame = serde_json::json!({"type":"bot_chat_tab","reqId":"r","clientRequestId":"c","botId":"goat",
        "action":{"op":"open"},"machine":{"nodeId":"home","name":"Hub"},
        "expectedPoolOwner":{"clusterId":"pool","generation":"1","rosterRevision":"2","nodeId":"home"}});
    let decoded = serde_json::from_value::<ClientFrame>(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
    for field in ["machine", "expectedPoolOwner", "unknown"] {
        let mut bad = frame.clone();
        bad[field] = serde_json::Value::Null;
        assert!(serde_json::from_value::<ClientFrame>(bad).is_err());
    }
}
