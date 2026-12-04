//! Add a machine over SSH (lane goat2_ssh_fleet_connect): `ssh_hosts_list`, `ssh_connect`, `ssh_forget`, their
//! results and the `sshConnect` host capability. GOAT 1 parity: SshDeviceAdd.ts:60-110, sshHost.ts:283-286 @ 916b5ccc1b2.

use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, MachineRef, SshConnectFailure, SshConnectOutcome,
    SshConnectResult, SshConnectStep, SshForgetResult, SshHostEntry, SshHostKey, SshHostList,
    SshHostSource,
};
use serde_json::{Value, json};

fn validator_for<T: schemars::JsonSchema>() -> jsonschema::Validator {
    let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn connect(extra: Value) -> Value {
    let mut frame =
        json!({"type": "ssh_connect", "reqId": "r", "clientRequestId": "c", "target": "h"});
    for (k, v) in extra.as_object().unwrap() {
        if v.is_null() && k.starts_with('-') {
            frame.as_object_mut().unwrap().remove(&k[1..]);
        } else {
            frame[k] = v.clone();
        }
    }
    frame
}

#[test]
fn ssh_frames_are_closed_and_roundtrip() {
    let validator = validator_for::<ClientFrame>();
    let frames = vec![
        json!({"type": "ssh_hosts_list", "reqId": "r1", "clientRequestId": "c1"}),
        json!({"type": "ssh_connect", "reqId": "r2", "clientRequestId": "c2", "target": "build-linux-1"}),
        json!({
            "type": "ssh_connect",
            "reqId": "r3",
            "clientRequestId": "c3",
            "target": "devbox.example.com",
            "user": "jun",
            "port": 2222,
            "trustToken": TOKEN
        }),
        json!({"type": "ssh_forget", "reqId": "r4", "clientRequestId": "c4", "alias": "goat2-devbox-1a2b3c4d"}),
    ];
    for mut frame in frames {
        assert!(validator.is_valid(&frame), "schema rejected {frame}");
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).expect("decode");
        assert!(parsed.client_request_id().is_some(), "{frame} is a command");
        assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);

        frame["unknown_sentinel"] = json!("secret_sentinel");
        assert!(!validator.is_valid(&frame));
        let err = serde_json::from_value::<ClientFrame>(frame)
            .unwrap_err()
            .to_string();
        assert_eq!(err, "invalid client frame");
    }
}

/// Serde and the schema agree on every bound, at both ends.
#[test]
fn ssh_frame_bounds_agree_in_serde_and_schema() {
    let validator = validator_for::<ClientFrame>();
    let accepted = [
        connect(json!({"target": "h"})),
        connect(json!({"target": "x".repeat(256)})),
        connect(json!({"user": "j"})),
        connect(json!({"user": "u".repeat(64)})),
        connect(json!({"port": 1})),
        connect(json!({"port": 65535})),
        connect(json!({"trustToken": "a".repeat(16)})),
        connect(json!({"trustToken": "A_-9".repeat(32)})),
        json!({"type": "ssh_forget", "reqId": "r", "clientRequestId": "c", "alias": "a"}),
        json!({"type": "ssh_forget", "reqId": "r", "clientRequestId": "c", "alias": "a".repeat(256)}),
    ];
    for frame in accepted {
        assert!(validator.is_valid(&frame), "schema refused {frame}");
        assert!(
            serde_json::from_value::<ClientFrame>(frame.clone()).is_ok(),
            "serde refused {frame}"
        );
    }
    let refused = [
        connect(json!({"target": ""})),
        connect(json!({"target": "x".repeat(257)})),
        connect(json!({"target": "a\nb"})),
        connect(json!({"-target": null})),
        connect(json!({"user": ""})),
        connect(json!({"user": "u".repeat(65)})),
        connect(json!({"user": null})),
        connect(json!({"port": 0})),
        connect(json!({"port": 65536})),
        connect(json!({"port": null})),
        connect(json!({"trustToken": "a".repeat(15)})),
        connect(json!({"trustToken": "a".repeat(129)})),
        connect(json!({"trustToken": "SHA256:not+a/token=="})),
        connect(json!({"trustToken": null})),
        json!({"type": "ssh_forget", "reqId": "r", "clientRequestId": "c", "alias": ""}),
        json!({"type": "ssh_forget", "reqId": "r", "clientRequestId": "c", "alias": "a".repeat(257)}),
        json!({"type": "ssh_forget", "reqId": "r", "clientRequestId": "c"}),
    ];
    for frame in refused {
        assert!(!validator.is_valid(&frame), "schema accepted {frame}");
        assert!(
            serde_json::from_value::<ClientFrame>(frame.clone()).is_err(),
            "serde accepted {frame}"
        );
    }
}

fn needs_trust() -> SshConnectResult {
    SshConnectResult {
        target: "jun@devbox.example.com:2222".into(),
        alias: Some("goat2-devbox-example-com-1a2b3c4d".into()),
        outcome: SshConnectOutcome::NeedsTrust,
        step: SshConnectStep::HostKey,
        host_key: Some(SshHostKey {
            fingerprint: "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU".into(),
            algorithm: "ssh-ed25519".into(),
        }),
        trust_token: Some(TOKEN.into()),
        failure: None,
        message: Some("Check that this is the key of the machine you meant.".into()),
        fix: None,
        machine: None,
        prepare: None,
    }
}

#[test]
fn ssh_results_have_exact_wire_shapes() {
    let failed = SshConnectResult {
        target: "build".into(),
        alias: Some("build".into()),
        outcome: SshConnectOutcome::Failed,
        step: SshConnectStep::SignIn,
        host_key: None,
        trust_token: None,
        failure: Some(SshConnectFailure::AuthFailed),
        message: Some("build refused this computer's SSH key.".into()),
        fix: Some("ssh-copy-id build".into()),
        machine: None,
        prepare: None,
    };
    let connected = SshConnectResult {
        target: "build".into(),
        alias: Some("build".into()),
        outcome: SshConnectOutcome::Connected,
        step: SshConnectStep::Done,
        host_key: None,
        trust_token: None,
        failure: None,
        message: None,
        fix: None,
        machine: Some(
            serde_json::from_value::<MachineRef>(json!({"nodeId": "dev-9", "name": "build"}))
                .unwrap(),
        ),
        prepare: None,
    };
    let value = CommandValue {
        ssh_hosts: Some(Box::new(SshHostList {
            hosts: vec![
                SshHostEntry {
                    target: "build".into(),
                    source: SshHostSource::SshConfig,
                },
                SshHostEntry {
                    target: "goat2-pen-mini".into(),
                    source: SshHostSource::Pen,
                },
                SshHostEntry {
                    target: "goat2-devbox-1a2b3c4d".into(),
                    source: SshHostSource::Goat,
                },
                SshHostEntry {
                    target: "jump.example".into(),
                    source: SshHostSource::KnownHosts,
                },
                SshHostEntry {
                    target: "jump.example:2200".into(),
                    source: SshHostSource::KnownHosts,
                },
            ],
        })),
        ssh_connect: Some(Box::new(needs_trust())),
        ssh_forget: Some(Box::new(SshForgetResult {
            alias: "goat2-devbox-1a2b3c4d".into(),
            removed: true,
        })),
        ..CommandValue::default()
    };
    let wire = serde_json::to_value(&value).unwrap();
    assert_eq!(
        wire,
        json!({
            "sshHosts": {"hosts": [
                {"target": "build", "source": "ssh_config"},
                {"target": "goat2-pen-mini", "source": "pen"},
                {"target": "goat2-devbox-1a2b3c4d", "source": "goat"},
                {"target": "jump.example", "source": "known_hosts"},
                {"target": "jump.example:2200", "source": "known_hosts"}
            ]},
            "sshConnect": {
                "target": "jun@devbox.example.com:2222",
                "alias": "goat2-devbox-example-com-1a2b3c4d",
                "outcome": "needs_trust",
                "step": "host_key",
                "hostKey": {"fingerprint": "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU", "algorithm": "ssh-ed25519"},
                "trustToken": TOKEN,
                "message": "Check that this is the key of the machine you meant."
            },
            "sshForget": {"alias": "goat2-devbox-1a2b3c4d", "removed": true}
        })
    );
    let back: CommandValue = serde_json::from_value(wire).unwrap();
    assert_eq!(back, value);

    let validator = validator_for::<SshConnectResult>();
    for result in [failed, connected, needs_trust()] {
        let v = serde_json::to_value(&result).unwrap();
        assert!(validator.is_valid(&v), "schema refused {v}");
        assert_eq!(
            serde_json::from_value::<SshConnectResult>(v.clone()).unwrap(),
            result
        );
        if result.outcome != SshConnectOutcome::NeedsTrust {
            assert!(
                v.get("hostKey").is_none() && v.get("trustToken").is_none(),
                "no review outside needs_trust: {v}"
            );
        }
    }
}

#[test]
fn ssh_results_are_closed_absent_only_and_fit_their_outcome() {
    let base = serde_json::to_value(needs_trust()).unwrap();
    let validator = validator_for::<SshConnectResult>();
    let with = |patch: Value| {
        let mut v = base.clone();
        for (k, val) in patch.as_object().unwrap() {
            if let Some(field) = k.strip_prefix('-') {
                v.as_object_mut().unwrap().remove(field);
            } else {
                v[k] = val.clone();
            }
        }
        v
    };
    // Schema and serde both refuse: unknown member, explicit null.
    for bad in [
        with(json!({"extra": 1})),
        with(json!({"alias": null})),
        with(json!({"fix": null})),
    ] {
        assert!(!validator.is_valid(&bad), "schema accepted {bad}");
        assert!(
            serde_json::from_value::<SshConnectResult>(bad.clone()).is_err(),
            "serde accepted {bad}"
        );
    }
    // Serde refuses members that do not fit the outcome.
    for bad in [
        with(json!({"-hostKey": null})),
        with(json!({"-trustToken": null})),
        with(json!({"failure": "auth_failed"})),
        with(json!({"outcome": "failed"})),
        with(json!({"outcome": "connected", "-hostKey": null, "-trustToken": null})),
        with(json!({"outcome": "failed", "-hostKey": null, "-trustToken": null})),
        with(
            json!({"outcome": "connected", "-hostKey": null, "-trustToken": null, "failure": "unreachable", "machine": {"nodeId": "d", "name": "n"}}),
        ),
    ] {
        assert!(
            serde_json::from_value::<SshConnectResult>(bad.clone()).is_err(),
            "serde accepted {bad}"
        );
    }
    for bad in [
        json!({"target": "t", "source": "pen", "x": 1}),
        json!({"target": "t"}),
    ] {
        assert!(serde_json::from_value::<SshHostEntry>(bad).is_err());
    }
    assert!(
        serde_json::from_value::<SshForgetResult>(json!({"alias": "a", "removed": true, "x": 1}))
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(SshConnectFailure::HostKeyChanged).unwrap(),
        json!("host_key_changed")
    );
}

#[test]
fn host_status_advertises_ssh_connect_only_when_true() {
    let mut base: Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let off: HostFrame = serde_json::from_value(base.clone()).unwrap();
    assert!(
        serde_json::to_value(&off)
            .unwrap()
            .get("sshConnect")
            .is_none()
    );
    base["sshConnect"] = json!(true);
    let on: HostFrame = serde_json::from_value(base).unwrap();
    assert_eq!(
        serde_json::to_value(&on).unwrap()["sshConnect"],
        json!(true)
    );
}

/// The schema states the same outcome rules serde enforces, and both refuse an unusable trust token.
#[test]
fn schema_and_serde_agree_on_outcome_rules_and_token_bounds() {
    let validator = validator_for::<SshConnectResult>();
    let base = serde_json::to_value(needs_trust()).unwrap();
    let mut cases = vec![];
    let mut v = base.clone();
    v.as_object_mut().unwrap().remove("hostKey");
    cases.push(v);
    let mut v = base.clone();
    v.as_object_mut().unwrap().remove("trustToken");
    cases.push(v);
    let mut v = base.clone();
    v["trustToken"] = json!("x");
    cases.push(v);
    let mut v = base.clone();
    v["outcome"] = json!("failed");
    v["failure"] = json!("unreachable");
    cases.push(v);
    cases.push(json!({"target": "h", "outcome": "connected", "step": "done"}));
    cases.push(json!({"target": "h", "outcome": "failed", "step": "address"}));
    cases.push(json!({"target": "h", "outcome": "connected", "step": "done", "machine": {"nodeId": "d", "name": "n"}, "failure": "unreachable"}));
    for bad in cases {
        assert!(!validator.is_valid(&bad), "schema accepted {bad}");
        assert!(
            serde_json::from_value::<SshConnectResult>(bad.clone()).is_err(),
            "serde accepted {bad}"
        );
    }
    assert!(validator.is_valid(&base));
}
