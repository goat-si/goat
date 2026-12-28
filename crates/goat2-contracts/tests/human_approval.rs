//! human_approval/1 wire types. The golden values come from a separate implementation of the documented byte format, so a
//! client can check its own against them.

use std::collections::BTreeMap;

use goat2_contracts::human_approval::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

type OfferChange = fn(&mut ActionOffer);

fn offer() -> ActionOffer {
    ActionOffer {
        offer_id: "offer_1".into(),
        target_node_id: "node_a".into(),
        target_key_id: "key_a".into(),
        boot_id: "boot_1".into(),
        action: "environment.settings_update".into(),
        canonical_args_hash: [1; 32],
        state_revision: 7,
        risk_class: ApprovalRiskClass::R2,
        display_fields: vec![ApprovalDisplayField {
            label: "Computer use".into(),
            value: "off \u{2192} on".into(),
        }],
        unverified_agent_reason: Some("I need the desktop".into()),
        sink_digest: None,
        requester: ApprovalRequester {
            machine: "node_b".into(),
            thread_id: "thr_1".into(),
            run_id: "run_1".into(),
            origin: RequestOrigin::Unknown,
        },
        nonce: [2; 16],
        expires_at_ms: 1_800_000_000_000,
        signature: vec![4; 64],
    }
}

fn approval() -> ActionApproval {
    ActionApproval {
        offer_hash: [1; 32],
        decision: HumanApprovalDecision::Approve,
        approver_key_id: "key_h".into(),
        uv_method: UvMethod::BiometryCurrentSet,
        signature: vec![5; 64],
    }
}

fn terms() -> LeaseTerms {
    let key = LeaseKey {
        node_id: "node_a".into(),
        action: "environment.settings_update".into(),
        subject: "computerUseEnabled".into(),
    };
    LeaseTerms {
        lease_id: "lease_1".into(),
        plan_hash: [3; 32],
        thread_id: "thr_1".into(),
        run_id: "run_1".into(),
        grants: BTreeMap::from([(key, 2)]),
        expires_at_ms: 1_800_000_000_000,
    }
}

#[test]
fn the_signed_bytes_match_an_independent_implementation() {
    assert_eq!(
        hex(&offer().offer_hash()),
        "754832398427d1bb5c87b4790e760715f3696e03f22382215972883c1c592f78"
    );
    assert_eq!(
        hex(&terms().terms_hash()),
        "3c94f71c6d268c5bf8221f21ddffa5147672ecccfdd5dd6e7210fdb5a40f2e33"
    );
    assert_eq!(
        hex(&Sha256::digest(approval().signing_bytes())),
        "1011dcc2442bbdcc10777fc6cdcad83af27dc21a0136db28a2c551bd540e972f"
    );
    let args = json!({"z": {}, "b": "x", "a": [1, -2, 1.5, null, true]});
    assert_eq!(
        hex(&canonical_args_hash("a.b", &args).unwrap()),
        "86ab365b6ad6d2702c22b6e0fc7031300318792f36603c5e43c9db3077a8d601"
    );
    assert_eq!(
        approval_key_id(&[9; 32]),
        "8c0cc17a04942cc4f8e0fe0b302606d3"
    );
}

#[test]
fn every_offer_field_changes_the_hash() {
    let changes: Vec<OfferChange> = vec![
        |o| o.offer_id.push('x'),
        |o| o.target_node_id.push('x'),
        |o| o.target_key_id.push('x'),
        |o| o.boot_id.push('x'),
        |o| o.action.push('x'),
        |o| o.canonical_args_hash[31] ^= 1,
        |o| o.state_revision += 1,
        |o| o.risk_class = ApprovalRiskClass::R1,
        |o| o.display_fields[0].label.push('x'),
        |o| o.display_fields[0].value.push('x'),
        |o| o.display_fields.push(o.display_fields[0].clone()),
        |o| o.unverified_agent_reason = None,
        |o| o.unverified_agent_reason = Some("x".into()),
        |o| o.sink_digest = Some([0; 32]),
        |o| o.requester.machine.push('x'),
        |o| o.requester.thread_id = "thr_2".into(),
        |o| o.requester.run_id = "run_2".into(),
        |o| o.requester.origin = RequestOrigin::PersonStarted,
        |o| o.nonce[0] ^= 1,
        |o| o.expires_at_ms += 1,
    ];
    let mut seen = std::collections::HashSet::from([offer().offer_hash()]);
    for (index, change) in changes.iter().enumerate() {
        let mut changed = offer();
        change(&mut changed);
        assert!(
            seen.insert(changed.offer_hash()),
            "change {index} kept a hash"
        );
    }
    // Text cannot move between two neighbouring fields.
    let mut moved = offer();
    moved.display_fields[0] = ApprovalDisplayField {
        label: "Computer useo".into(),
        value: "ff \u{2192} on".into(),
    };
    assert!(seen.insert(moved.offer_hash()));
}

#[test]
fn every_answer_and_lease_field_is_signed() {
    let mut seen = std::collections::HashSet::from([approval().signing_bytes()]);
    let changes: Vec<fn(&mut ActionApproval)> = vec![
        |a| a.offer_hash[0] ^= 1,
        |a| a.decision = HumanApprovalDecision::Reject,
        |a| a.approver_key_id.push('x'),
        |a| a.uv_method = UvMethod::DeviceKey,
        |a| a.uv_method = UvMethod::AndroidAuthPerUse,
    ];
    for change in changes {
        let mut changed = approval();
        change(&mut changed);
        assert!(seen.insert(changed.signing_bytes()));
    }

    let mut seen = std::collections::HashSet::from([terms().terms_hash()]);
    let changes: Vec<fn(&mut LeaseTerms)> = vec![
        |t| t.lease_id.push('x'),
        |t| t.plan_hash[0] ^= 1,
        |t| t.thread_id = "thr_2".into(),
        |t| t.run_id = "run_2".into(),
        |t| *t.grants.values_mut().next().unwrap() += 1,
        |t| {
            let (mut key, uses) = t.grants.pop_first().unwrap();
            key.subject.push('x');
            t.grants.insert(key, uses);
        },
        |t| t.expires_at_ms += 1,
    ];
    for change in changes {
        let mut changed = terms();
        change(&mut changed);
        assert!(seen.insert(changed.terms_hash()));
    }
}

#[test]
fn json_is_closed_and_has_one_spelling() {
    let wire = serde_json::to_value(offer()).unwrap();
    assert_eq!(wire["canonicalArgsHash"], "01".repeat(32));
    assert_eq!(wire["riskClass"], "R2");
    assert!(wire.get("sinkDigest").is_none());
    assert_eq!(
        serde_json::from_value::<ActionOffer>(wire.clone()).unwrap(),
        offer()
    );

    let refused: Vec<(&str, Value)> = vec![
        ("extra", json!(1)),
        ("nonce", json!("02")),
        ("canonicalArgsHash", json!("AB".repeat(32))),
        ("signature", json!("")),
        ("sinkDigest", Value::Null),
        ("riskClass", json!("R9")),
    ];
    for (field, value) in refused {
        let mut bad = wire.clone();
        bad[field] = value;
        assert!(
            serde_json::from_value::<ActionOffer>(bad).is_err(),
            "{field}"
        );
    }
    let mut newer = wire;
    newer["requester"]["origin"] = json!("someone_new");
    let read: ActionOffer = serde_json::from_value(newer).unwrap();
    assert_eq!(read.requester.origin, RequestOrigin::Unknown);
}

#[test]
fn lease_grants_are_a_list_without_repeats() {
    let lease = terms().approved_by(approval());
    let wire = serde_json::to_value(&lease).unwrap();
    assert_eq!(wire["grants"][0]["key"]["subject"], "computerUseEnabled");
    assert_eq!(wire["grants"][0]["uses"], 2);
    let read: ScopedTaskLease = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(read, lease);
    assert_eq!(read.terms(), terms());

    let mut repeated = wire.clone();
    let first = repeated["grants"][0].clone();
    repeated["grants"].as_array_mut().unwrap().push(first);
    assert!(serde_json::from_value::<ScopedTaskLease>(repeated).is_err());
    let mut unused = wire;
    unused["grants"][0]["uses"] = json!(0);
    assert!(serde_json::from_value::<ScopedTaskLease>(unused).is_err());
}

#[test]
fn bounds_and_misleading_text_are_refused() {
    assert_eq!(offer().validate(), Ok(()));
    let bad: Vec<(&str, OfferChange)> = vec![
        ("offerId", |o| o.offer_id = "a b".into()),
        ("action", |o| o.action = "x".repeat(57)),
        ("stateRevision", |o| o.state_revision = 1 << 53),
        ("expiresAtMs", |o| o.expires_at_ms = 0),
        ("displayFields", |o| o.display_fields.clear()),
        ("displayFields.value", |o| {
            o.display_fields[0].value = "safe\u{202E}gnihtemos".into()
        }),
        ("displayFields.value", |o| {
            o.display_fields[0].value = "a\nApproved by owner".into()
        }),
        ("displayFields.label", |o| {
            o.display_fields[0].label = " ".into()
        }),
        ("unverifiedAgentReason", |o| {
            o.unverified_agent_reason = Some("x".repeat(501))
        }),
    ];
    for (field, change) in bad {
        let mut changed = offer();
        change(&mut changed);
        assert_eq!(changed.validate(), Err(ApprovalFormatError(field)));
    }
}

#[test]
fn invisible_characters_are_refused() {
    assert_eq!(check_text("t", "설정 on (1)", 20), Ok(()));
    assert!(check_text("t", "read  and delete", 20).is_err());
    for hidden in [
        '\u{00A0}',
        '\u{180B}',
        '\u{200D}',
        '\u{2066}',
        '\u{2800}',
        '\u{1D173}',
        '\u{E0041}',
    ] {
        assert!(
            check_text("t", &format!("a{hidden}b"), 20).is_err(),
            "{hidden:?}"
        );
    }
}

#[test]
fn argument_hashes_ignore_key_order_and_keep_types_apart() {
    let hash = |args: &Value| canonical_args_hash("a", args).unwrap();
    let one: Value = serde_json::from_str(r#"{"a":1,"b":{"c":2,"d":3}}"#).unwrap();
    let two: Value = serde_json::from_str(r#"{"b":{"d":3,"c":2},"a":1}"#).unwrap();
    assert_eq!(hash(&one), hash(&two));
    let distinct = [
        json!(null),
        json!(false),
        json!(0),
        json!(0.0),
        json!(-0.0),
        json!("0"),
        json!([]),
        json!({}),
        json!([0]),
        json!([[0]]),
        json!({"0": 0}),
        json!(u64::MAX),
        json!(["a", "b"]),
        json!(["ab"]),
    ];
    let hashes: std::collections::HashSet<_> = distinct.iter().map(hash).collect();
    assert_eq!(hashes.len(), distinct.len());
    assert_ne!(hash(&one), canonical_args_hash("b", &one).unwrap());

    let deep = (0..40).fold(json!(1), |inner, _| json!([inner]));
    assert!(canonical_args_hash("a", &deep).is_err());
    assert!(canonical_args_hash("a", &json!("x".repeat(65 * 1024))).is_err());
    assert!(canonical_args_hash("a", &json!(vec![0; 20_000])).is_err());
}

#[test]
fn only_a_known_person_is_not_an_agent() {
    assert!(!RequestOrigin::PersonStarted.is_agent());
    assert!(RequestOrigin::Unattended.is_agent());
    assert!(RequestOrigin::Unknown.is_agent());
}
