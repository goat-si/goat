//! P4-15: FleetSnapshot.controlPlane and FleetSnapshot.home, additive and absent-only. An older
//! snapshot reads unchanged, an older reader still reads a newer snapshot, and the bounds hold on
//! read (serde and schema) and on write.

use goat2_contracts::{
    FleetControlPlane, FleetControlPlaneState, FleetControlRole, FleetHome, FleetSnapshot,
    MAX_FLEET_CONTROL_VOTERS, codegen,
};
use serde::Deserialize;
use serde_json::{Value, json};

fn machine() -> Value {
    json!({"status":{"machine":{"nodeId":"m1","name":"Mac"},"state":"online"}})
}

fn control_plane() -> Value {
    json!({
        "state": "healthy",
        "term": 7,
        "leaderNodeId": "m2",
        "homeNodeId": "m1",
        "voterNodeIds": ["m1", "m2", "m3"],
        "hasQuorum": true,
        "raftServiceHealthy": true
    })
}

fn home() -> Value {
    json!({"nodeId": "m1", "voterCount": 3, "voterNodeIds": ["m1", "m2", "m3"], "healthy": true})
}

#[test]
fn a_snapshot_without_control_plane_reads_and_writes_unchanged() {
    let text =
        r#"{"machines":[{"status":{"machine":{"nodeId":"m1","name":"Mac"},"state":"online"}}]}"#;
    let parsed: FleetSnapshot = serde_json::from_str(text).unwrap();
    assert_eq!(parsed.control_plane, None);
    assert_eq!(parsed.home, None);
    assert_eq!(serde_json::to_string(&parsed).unwrap(), text);
}

#[test]
fn control_plane_and_home_roundtrip_and_match_the_schema() {
    let snapshot = json!({"machines":[machine()],"controlPlane":control_plane(),"home":home()});
    let parsed: FleetSnapshot = serde_json::from_value(snapshot.clone()).unwrap();
    let cp = parsed.control_plane.as_ref().unwrap();
    assert_eq!(cp.state, FleetControlPlaneState::Healthy);
    assert_eq!(cp.term, Some(7));
    assert_eq!(cp.leader_node_id.as_deref(), Some("m2"));
    assert_eq!(cp.home_node_id.as_deref(), Some("m1"));
    assert_eq!(cp.voter_node_ids, ["m1", "m2", "m3"]);
    assert_eq!(cp.has_quorum, Some(true));
    assert!(!cp.superseded);
    assert_eq!(
        parsed.home,
        Some(FleetHome {
            node_id: "m1".into(),
            voter_count: 3,
            voter_node_ids: vec!["m1".into(), "m2".into(), "m3".into()],
            healthy: Some(true),
        })
    );
    assert_eq!(serde_json::to_value(&parsed).unwrap(), snapshot);
    let schema = codegen::schema_value::<FleetSnapshot>();
    assert!(
        jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&snapshot)
    );
}

/// What a reader built before P4-15 holds: the fields it knew. It must still read a new snapshot.
#[test]
fn an_older_reader_reads_a_snapshot_with_control_plane() {
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct OlderSnapshot {
        machines: Vec<Value>,
        #[serde(default)]
        relay: Option<Value>,
        #[serde(default)]
        alerts: Option<Vec<Value>>,
    }
    let snapshot = json!({"machines":[machine()],"controlPlane":control_plane(),"home":home()});
    let older: OlderSnapshot = serde_json::from_value(snapshot).unwrap();
    assert_eq!(older.machines.len(), 1);
}

/// A state a newer build adds reads as Unknown and is written back as it came.
#[test]
fn an_unknown_state_is_kept_and_unknown_fields_are_ignored() {
    let mut cp = control_plane();
    cp["state"] = json!("electing_carefully");
    cp["futureField"] = json!({"x": 1});
    let parsed: FleetControlPlane = serde_json::from_value(cp).unwrap();
    assert_eq!(
        parsed.state,
        FleetControlPlaneState::Unknown("electing_carefully".into())
    );
    assert_eq!(
        serde_json::to_value(&parsed).unwrap()["state"],
        json!("electing_carefully")
    );
}

#[test]
fn bounds_are_checked_on_read_and_on_write() {
    let schema = codegen::schema_value::<FleetSnapshot>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let with = |cp: Value| json!({"machines":[machine()],"controlPlane":cp});
    let mut bad = Vec::new();
    // null is invalid where the field is absent-only
    bad.push(json!({"machines":[machine()],"controlPlane":null}));
    bad.push(json!({"machines":[machine()],"home":null}));
    // unsorted voter ids: serde refuses them (JSON Schema cannot express order)
    let mut unsorted = control_plane();
    unsorted["voterNodeIds"] = json!(["m2", "m1"]);
    assert!(serde_json::from_value::<FleetSnapshot>(with(unsorted)).is_err());
    // duplicate / empty voter ids
    let mut cp = control_plane();
    cp["voterNodeIds"] = json!(["m1", "m1"]);
    bad.push(with(cp.clone()));
    cp["voterNodeIds"] = json!([""]);
    bad.push(with(cp.clone()));
    // too many voters
    let ids: Vec<String> = (0..=MAX_FLEET_CONTROL_VOTERS)
        .map(|i| format!("m{i:03}"))
        .collect();
    cp["voterNodeIds"] = json!(ids);
    bad.push(with(cp));
    // an empty leader id, an over-long error
    let mut cp = control_plane();
    cp["leaderNodeId"] = json!("");
    bad.push(with(cp));
    let mut cp = control_plane();
    cp["error"] = json!("e".repeat(513));
    bad.push(with(cp));
    // Home without a node id
    bad.push(json!({"machines":[machine()],"home":{"voterCount":0}}));
    // Home without a voter count, or with one over the cap
    bad.push(json!({"machines":[machine()],"home":{"nodeId":"m1"}}));
    bad.push(json!({"machines":[machine()],"home":{"nodeId":"m1","voterCount":65}}));
    for value in bad {
        assert!(!validator.is_valid(&value), "schema accepted {value}");
        assert!(
            serde_json::from_value::<FleetSnapshot>(value.clone()).is_err(),
            "serde accepted {value}"
        );
    }
    // the largest valid voter set reads
    let ids: Vec<String> = (0..MAX_FLEET_CONTROL_VOTERS)
        .map(|i| format!("m{i:03}"))
        .collect();
    let mut cp = control_plane();
    cp["voterNodeIds"] = json!(ids);
    let ok = with(cp);
    assert!(validator.is_valid(&ok));
    let parsed: FleetSnapshot = serde_json::from_value(ok).unwrap();
    // a host cannot write what every reader would refuse
    let mut unsorted = parsed.clone();
    unsorted
        .control_plane
        .as_mut()
        .unwrap()
        .voter_node_ids
        .reverse();
    assert!(serde_json::to_string(&unsorted).is_err());
    // a count that disagrees with its ids is not expressible in JSON Schema: serde accepts it
    // too, so one odd Home never drops the machines with it
    let mut odd_count = home();
    odd_count["voterCount"] = json!(2);
    let odd = json!({"machines":[machine()],"home":odd_count});
    assert!(validator.is_valid(&odd));
    assert!(serde_json::from_value::<FleetSnapshot>(odd).is_ok());
    // the web's own Home fixture shape (bot-home tests) reads
    let web = json!({"machines":[machine()],"home":{"nodeId":"m1","voterCount":3}});
    assert!(validator.is_valid(&web));
    let parsed: FleetSnapshot = serde_json::from_value(web.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), web);
}

/// The host's own role and the members that receive the record without a vote (spokes holding a
/// replica) read, write back unchanged and match the schema.
#[test]
fn role_and_learners_roundtrip_and_match_the_schema() {
    let schema = codegen::schema_value::<FleetSnapshot>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for (word, role) in [
        ("voter", FleetControlRole::Voter),
        ("witness", FleetControlRole::Witness),
        ("learner", FleetControlRole::Learner),
    ] {
        let mut cp = control_plane();
        cp["role"] = json!(word);
        cp["learnerNodeIds"] = json!(["m4", "m5"]);
        let snapshot = json!({"machines":[machine()],"controlPlane":cp});
        assert!(validator.is_valid(&snapshot), "{snapshot}");
        let parsed: FleetSnapshot = serde_json::from_value(snapshot.clone()).unwrap();
        let cp = parsed.control_plane.as_ref().unwrap();
        assert_eq!(cp.role, Some(role));
        assert_eq!(cp.learner_node_ids, ["m4", "m5"]);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), snapshot);
    }
    // absent stays absent: no role and no learners are written as nothing at all
    let parsed: FleetControlPlane = serde_json::from_value(control_plane()).unwrap();
    assert_eq!(
        (parsed.role.clone(), parsed.learner_node_ids.len()),
        (None, 0)
    );
    let written = serde_json::to_value(&parsed).unwrap();
    assert!(written.get("role").is_none() && written.get("learnerNodeIds").is_none());
}

/// A role a newer build adds reads as Unknown and is written back as it came.
#[test]
fn an_unknown_role_is_kept() {
    let mut cp = control_plane();
    cp["role"] = json!("observer");
    let parsed: FleetControlPlane = serde_json::from_value(cp).unwrap();
    assert_eq!(
        parsed.role,
        Some(FleetControlRole::Unknown("observer".into()))
    );
    assert_eq!(
        serde_json::to_value(&parsed).unwrap()["role"],
        json!("observer")
    );
}

/// `role` is absent-only: null is refused by serde and the schema alike.
#[test]
fn a_null_role_is_refused() {
    let schema = codegen::schema_value::<FleetSnapshot>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut cp = control_plane();
    cp["role"] = json!(null);
    let snapshot = json!({"machines":[machine()],"controlPlane":cp});
    assert!(!validator.is_valid(&snapshot), "schema accepted {snapshot}");
    assert!(serde_json::from_value::<FleetSnapshot>(snapshot).is_err());
}

#[test]
fn learner_bounds_are_checked_on_read_and_on_write() {
    let schema = codegen::schema_value::<FleetSnapshot>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let with = |learners: Value| {
        let mut cp = control_plane();
        cp["learnerNodeIds"] = learners;
        json!({"machines":[machine()],"controlPlane":cp})
    };
    let too_many: Vec<String> = (0..=MAX_FLEET_CONTROL_VOTERS)
        .map(|i| format!("l{i:03}"))
        .collect();
    for value in [
        with(json!(["m4", "m4"])),
        with(json!([""])),
        with(json!(too_many)),
        with(json!(null)),
    ] {
        assert!(!validator.is_valid(&value), "schema accepted {value}");
        assert!(
            serde_json::from_value::<FleetSnapshot>(value.clone()).is_err(),
            "serde accepted {value}"
        );
    }
    // unsorted ids: serde refuses them (JSON Schema cannot express order)
    assert!(serde_json::from_value::<FleetSnapshot>(with(json!(["m5", "m4"]))).is_err());
    // the largest valid learner set reads, and a host cannot write an unsorted one
    let ids: Vec<String> = (0..MAX_FLEET_CONTROL_VOTERS)
        .map(|i| format!("l{i:03}"))
        .collect();
    let ok = with(json!(ids));
    assert!(validator.is_valid(&ok));
    let mut parsed: FleetSnapshot = serde_json::from_value(ok).unwrap();
    parsed
        .control_plane
        .as_mut()
        .unwrap()
        .learner_node_ids
        .reverse();
    assert!(serde_json::to_string(&parsed).is_err());
}

#[test]
fn auto_hub_switch_targets_are_explicit_bounded_and_absent_by_default() {
    let mut cp = control_plane();
    cp["learnerNodeIds"] = json!(["m4", "m5"]);
    let legacy: FleetControlPlane = serde_json::from_value(cp.clone()).unwrap();
    assert_eq!(serde_json::to_value(legacy).unwrap(), cp);
    cp["switchableNodeIds"] = json!([]);
    let blocked: FleetControlPlane = serde_json::from_value(cp.clone()).unwrap();
    assert_eq!(serde_json::to_value(blocked).unwrap(), cp);
    cp["switchableNodeIds"] = json!(["m3", "m4"]);
    let mut parsed: FleetControlPlane = serde_json::from_value(cp.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), cp);
    parsed.switchable_node_ids.as_mut().unwrap().reverse();
    assert!(serde_json::to_value(parsed).is_err());
    let schema = codegen::schema_value::<FleetControlPlane>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&cp));
    for invalid in [
        Value::Null,
        json!([""]),
        json!(["m4", "m4"]),
        json!(
            (0..=MAX_FLEET_CONTROL_VOTERS)
                .map(|n| format!("m{n:03}"))
                .collect::<Vec<_>>()
        ),
    ] {
        cp["switchableNodeIds"] = invalid;
        assert!(serde_json::from_value::<FleetControlPlane>(cp.clone()).is_err());
        assert!(!validator.is_valid(&cp));
    }
}
