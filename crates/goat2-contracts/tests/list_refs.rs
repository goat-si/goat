//! `list_refs` (lane R-REF): v1 `VcsListRefsInput` rules on the client frame (git.ts:146-157).
use goat2_contracts::{ClientFrame, VcsRefKind};
use serde_json::json;

#[test]
fn list_refs_trims_like_v1_and_counts_as_a_command() {
    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "list_refs", "reqId": "r", "clientRequestId": "c",
        "cwd": "  /work/repo\t", "query": " Dev ", "refKind": "remote", "limit": 200, "cursor": 0
    }))
    .unwrap();
    let ClientFrame::ListRefs {
        cwd,
        query,
        ref_kind,
        limit,
        cursor,
        ..
    } = &frame
    else {
        panic!("not list_refs: {frame:?}");
    };
    assert_eq!(cwd.as_str(), "/work/repo");
    assert_eq!(query.as_ref().unwrap().as_str(), "Dev");
    assert_eq!(*ref_kind, Some(VcsRefKind::Remote));
    assert_eq!((*limit, *cursor), (Some(200), Some(0)));
    assert_eq!(frame.client_request_id(), Some("c"));
    // Absent optional fields stay absent on the wire.
    let minimal = json!({"type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/w"});
    let parsed: ClientFrame = serde_json::from_value(minimal.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), minimal);
    // Optional target machine round-trips cleanly.
    let remote = json!({
        "type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/remote/repo",
        "machine": {"nodeId": "studio-1", "name": "Mac Studio"}
    });
    let parsed_remote: ClientFrame = serde_json::from_value(remote.clone()).unwrap();
    let ClientFrame::ListRefs { machine, .. } = &parsed_remote else {
        panic!("not list_refs: {parsed_remote:?}");
    };
    assert_eq!(
        machine
            .as_ref()
            .map(|m| (m.node_id.as_str(), m.name.as_str())),
        Some(("studio-1", "Mac Studio"))
    );
    assert_eq!(serde_json::to_value(parsed_remote).unwrap(), remote);
}

#[test]
fn list_refs_rejections_never_echo_the_input() {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let frame = |query: String| json!({"type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/w", "query": query});
    // The documented boundary differences (VcsListRefsQuery): serde, v1's rule, is authoritative.
    let padded = frame(format!(" {} ", "a".repeat(256)));
    assert!(serde_json::from_value::<ClientFrame>(padded.clone()).is_ok());
    assert!(!validator.is_valid(&padded));
    let astral = frame("\u{1F600}".repeat(129));
    assert!(serde_json::from_value::<ClientFrame>(astral.clone()).is_err());
    assert!(validator.is_valid(&astral));
    let at_limit = frame("a".repeat(256));
    assert!(serde_json::from_value::<ClientFrame>(at_limit.clone()).is_ok());
    assert!(validator.is_valid(&at_limit));
    let remote = json!({
        "type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/remote/repo",
        "machine": {"nodeId": "studio-1", "name": "Mac Studio"}
    });
    assert!(validator.is_valid(&remote));
    assert!(!validator.is_valid(&json!({
        "type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/w", "machine": null
    })));
    assert!(!validator.is_valid(&json!({
        "type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/w",
        "machine": {"nodeId": "studio-1", "name": "Studio", "extra": "x"}
    })));

    for bad in [
        json!({"type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/w", "secretSentinel": "value_sentinel"}),
        json!({"type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/w", "refKind": "value_sentinel"}),
        json!({"type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/w", "limit": 201}),
        json!({"type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/w", "machine": null}),
        json!({"type": "list_refs", "reqId": "r", "clientRequestId": "c", "cwd": "/w", "machine": {"nodeId": "studio-1", "name": "Studio", "extra": "value_sentinel"}}),
        json!({"type": "list_refs", "reqId": "r", "cwd": "/w"}),
    ] {
        let error = serde_json::from_value::<ClientFrame>(bad.clone())
            .unwrap_err()
            .to_string();
        assert_eq!(error, "invalid client frame", "{bad}");
    }
}
