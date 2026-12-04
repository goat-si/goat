//! Add a machine over SSH (lane goat2_ssh_fleet_connect): `ssh_hosts_list`, `ssh_connect`, `ssh_forget`, their
//! results and the `sshConnect` host capability. GOAT 1 parity: SshDeviceAdd.ts:60-110 @ 916b5ccc1b2.

use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, MachineRef, SshConnectFailure, SshConnectOutcome,
    SshConnectResult, SshConnectStep, SshForgetResult, SshHostEntry, SshHostKey, SshHostList,
    SshHostSource,
};
use serde_json::{Value, json};

fn client_validator() -> jsonschema::Validator {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

#[test]
fn ssh_frames_are_closed_and_roundtrip() {
    let validator = client_validator();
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
            "trustFingerprint": "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU"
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

#[test]
fn ssh_connect_refuses_null_and_out_of_range_fields() {
    let validator = client_validator();
    for bad in [
        json!({"type": "ssh_connect", "reqId": "r", "clientRequestId": "c", "target": "h", "user": null}),
        json!({"type": "ssh_connect", "reqId": "r", "clientRequestId": "c", "target": "h", "port": 0}),
        json!({"type": "ssh_connect", "reqId": "r", "clientRequestId": "c", "target": "h", "port": 70000}),
        json!({"type": "ssh_connect", "reqId": "r", "clientRequestId": "c"}),
        json!({"type": "ssh_forget", "reqId": "r", "clientRequestId": "c"}),
    ] {
        assert!(!validator.is_valid(&bad), "schema accepted {bad}");
        let decoded = serde_json::from_value::<ClientFrame>(bad.clone());
        // Port 0 is a u16 serde accepts; the schema bound refuses it and the host refuses it too.
        if bad.get("port") != Some(&json!(0)) {
            assert!(decoded.is_err(), "serde accepted {bad}");
        }
    }
}

#[test]
fn ssh_results_have_exact_wire_shapes() {
    let needs_trust = SshConnectResult {
        target: "jun@devbox.example.com:2222".into(),
        alias: Some("goat2-devbox-example-com-1a2b3c4d".into()),
        outcome: SshConnectOutcome::NeedsTrust,
        step: SshConnectStep::HostKey,
        host_key: Some(SshHostKey {
            fingerprint: "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU".into(),
            algorithm: "ssh-ed25519".into(),
        }),
        failure: None,
        message: Some("Check that this is the key of the machine you meant.".into()),
        fix: None,
        machine: None,
        prepare: None,
    };
    let failed = SshConnectResult {
        target: "build".into(),
        alias: Some("build".into()),
        outcome: SshConnectOutcome::Failed,
        step: SshConnectStep::SignIn,
        host_key: None,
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
                    alias: "build".into(),
                    source: SshHostSource::SshConfig,
                },
                SshHostEntry {
                    alias: "goat2-pen-mini".into(),
                    source: SshHostSource::Pen,
                },
                SshHostEntry {
                    alias: "goat2-devbox-1a2b3c4d".into(),
                    source: SshHostSource::Goat,
                },
                SshHostEntry {
                    alias: "10.0.0.7".into(),
                    source: SshHostSource::KnownHosts,
                },
            ],
        })),
        ssh_connect: Some(Box::new(needs_trust)),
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
                {"alias": "build", "source": "ssh_config"},
                {"alias": "goat2-pen-mini", "source": "pen"},
                {"alias": "goat2-devbox-1a2b3c4d", "source": "goat"},
                {"alias": "10.0.0.7", "source": "known_hosts"}
            ]},
            "sshConnect": {
                "target": "jun@devbox.example.com:2222",
                "alias": "goat2-devbox-example-com-1a2b3c4d",
                "outcome": "needs_trust",
                "step": "host_key",
                "hostKey": {"fingerprint": "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU", "algorithm": "ssh-ed25519"},
                "message": "Check that this is the key of the machine you meant."
            },
            "sshForget": {"alias": "goat2-devbox-1a2b3c4d", "removed": true}
        })
    );
    let back: CommandValue = serde_json::from_value(wire).unwrap();
    assert_eq!(back, value);

    for result in [failed, connected] {
        let v = serde_json::to_value(&result).unwrap();
        assert_eq!(
            serde_json::from_value::<SshConnectResult>(v.clone()).unwrap(),
            result
        );
        assert!(
            v.get("hostKey").is_none(),
            "no key outside needs_trust: {v}"
        );
    }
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
