use goat2_contracts::{
    ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN as CONTRACT_MAX_CLIENT_REQ_ID_LEN,
    ARTIFACT_MAX_PINNED_VERSIONS as CONTRACT_MAX_PINNED,
    ARTIFACT_MAX_TEXT_BYTES as CONTRACT_MAX_TEXT_BYTES,
    ARTIFACT_MAX_TITLE_CHARS as CONTRACT_MAX_TITLE_CHARS, ClientFrame,
};

use crate::contract_verify::validate_phone_client_frame;

use super::*;

fn art_id(hex_char: char) -> String {
    format!("art_{}", hex_char.to_string().repeat(32))
}

#[test]
fn contract_constants_match_goat2_contracts_exactly() {
    assert_eq!(ARTIFACT_MAX_TEXT_BYTES as u64, CONTRACT_MAX_TEXT_BYTES);
    assert_eq!(ARTIFACT_MAX_PINNED_VERSIONS as u32, CONTRACT_MAX_PINNED);
    assert_eq!(ARTIFACT_MAX_TITLE_CHARS, CONTRACT_MAX_TITLE_CHARS);
    assert_eq!(
        ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN,
        CONTRACT_MAX_CLIENT_REQ_ID_LEN
    );
}

#[test]
fn all_ws_wire_frames_round_trip_through_goat2_contracts_client_frame() {
    let aid = art_id('a');
    let frames = vec![
        build_subscribe_artifacts_frame("artifacts").expect("subscribe"),
        build_artifact_list_frame(
            "r1",
            "c1",
            &ArtifactListInput {
                project_id: Some("proj_1".to_owned()),
                thread_id: Some("thr_1".to_owned()),
                kind: Some("html".to_owned()),
                limit: Some(50),
                cursor: Some("next-1".to_owned()),
            },
        )
        .expect("list"),
        build_artifact_get_frame("r2", "c2", &aid).expect("get"),
        build_artifact_read_text_frame(
            "r3",
            "c3",
            &ArtifactReadTextInput {
                artifact_id: aid.clone(),
                version: Some(1),
            },
        )
        .expect("read_text"),
        build_artifact_create_frame(
            "r4",
            "c4",
            &ArtifactCreateInput {
                title: "Page".to_owned(),
                kind: "html".to_owned(),
                text: "<p>hello</p>".to_owned(),
                project_id: Some("proj_1".to_owned()),
                thread_id: Some("thr_1".to_owned()),
            },
        )
        .expect("create"),
        build_artifact_update_frame(
            "r5",
            "c5",
            &ArtifactUpdateInput {
                artifact_id: aid.clone(),
                expected_version: 2,
                text: Some("# Plan".to_owned()),
                old_text: None,
                new_text: None,
            },
        )
        .expect("update"),
        build_artifact_promote_frame(
            "r6",
            "c6",
            &ArtifactPromoteInput {
                thread_id: "thr_1".to_owned(),
                path: "docs/page.html".to_owned(),
                title: Some("Page".to_owned()),
                kind: Some("html".to_owned()),
            },
        )
        .expect("promote"),
        build_artifact_set_pinned_frame(
            "r7",
            "c7",
            &ArtifactPinInput {
                artifact_id: aid.clone(),
                version: 1,
                pinned: true,
            },
        )
        .expect("pin"),
        build_artifact_set_starred_frame(
            "r8",
            "c8",
            &ArtifactStarInput {
                artifact_id: aid.clone(),
                starred: true,
            },
        )
        .expect("star"),
        build_artifact_rename_frame(
            "r9",
            "c9",
            &ArtifactRenameInput {
                artifact_id: aid.clone(),
                title: "Launch plan".to_owned(),
            },
        )
        .expect("rename"),
        build_artifact_restore_frame(
            "r10",
            "c10",
            &ArtifactRestoreInput {
                artifact_id: aid.clone(),
                version: 1,
                expected_version: 2,
            },
        )
        .expect("restore"),
        build_artifact_delete_frame(
            "r11",
            "c11",
            &ArtifactDeleteInput {
                artifact_id: aid.clone(),
                expected_version: 2,
            },
        )
        .expect("delete"),
    ];

    for built in &frames {
        let _parsed: ClientFrame = serde_json::from_str(&built.payload_json)
            .unwrap_or_else(|e| panic!("{} failed ClientFrame decode: {e}", built.method));

        let validated = validate_artifact_wire_frame(&built.payload_json, false)
            .unwrap_or_else(|e| panic!("{} failed validator: {e}", built.method));
        assert_eq!(validated.method, built.method);

        let mut params_val: serde_json::Value =
            serde_json::from_str(&built.payload_json).expect("json");
        if let Some(obj) = params_val.as_object_mut() {
            obj.remove("type");
            obj.remove("reqId");
            obj.remove("clientRequestId");
            obj.remove("subId");
        }
        let check = validate_phone_client_frame(&built.method, &params_val.to_string());
        assert_eq!(
            check.valid, built.phone_allowed,
            "phone_allowed mismatch for {}",
            built.method
        );
    }
}

#[test]
fn paged_read_rpc_and_utf8_safe_slicer_enforce_bounds() {
    let aid = art_id('f');
    let frame = build_artifact_paged_read_rpc(
        "cr-read-1",
        &ArtifactPagedReadInput {
            artifact_id: aid.clone(),
            version: Some(2),
            start_line: Some(1),
            start_byte: Some(0),
            end_line: Some(5),
            max_bytes: Some(4096),
        },
    )
    .expect("paged read rpc");
    assert_eq!(frame.method, "artifact.read");
    let v: serde_json::Value = serde_json::from_str(&frame.payload_json).expect("json");
    assert_eq!(v["args"]["startLine"], 1);
    assert_eq!(v["args"]["startByte"], 0);
    assert_eq!(v["args"]["maxBytes"], 4096);

    assert!(
        build_artifact_paged_read_rpc(
            "cr-bad-1",
            &ArtifactPagedReadInput {
                artifact_id: aid.clone(),
                version: None,
                start_line: Some(0),
                start_byte: None,
                end_line: None,
                max_bytes: None,
            }
        )
        .is_err()
    );
    assert!(
        build_artifact_paged_read_rpc(
            "cr-bad-2",
            &ArtifactPagedReadInput {
                artifact_id: aid,
                version: None,
                start_line: Some(5),
                start_byte: None,
                end_line: Some(4),
                max_bytes: None,
            }
        )
        .is_err()
    );

    let sample = "안녕하세요\n두번째줄";
    let page1 = slice_artifact_text_page(sample, Some(1), Some(0), None, Some(7)).expect("page1");
    assert_eq!(page1.text, "안녕");
    assert!(page1.truncated);
    assert_eq!(page1.next_start_line, Some(1));
    assert_eq!(page1.next_start_byte, Some(6));
    let page2 = slice_artifact_text_page(
        sample,
        page1.next_start_line,
        page1.next_start_byte,
        None,
        Some(64),
    )
    .expect("page2");
    assert_eq!(page2.text, "하세요\n두번째줄");
    assert!(!page2.truncated);

    // Regression (P1 #2a): leading empty lines must keep their newline separators.
    let leading_blanks =
        slice_artifact_text_page("\n\nhello", Some(1), Some(0), None, Some(64)).expect("blanks");
    assert_eq!(leading_blanks.text, "\n\nhello");
    assert!(!leading_blanks.truncated);

    // Regression (P1 #2b): max_bytes smaller than first UTF-8 scalar must still advance by 1 scalar.
    let tiny = slice_artifact_text_page("안녕하세요", Some(1), Some(0), None, Some(2))
        .expect("tiny budget");
    assert_eq!(tiny.text, "안");
    assert!(tiny.truncated);
    assert_eq!(tiny.next_start_line, Some(1));
    assert_eq!(tiny.next_start_byte, Some(3));
}

#[test]
fn export_descriptor_resolves_all_formats_and_sanitizes_hostile_titles() {
    let cases = [
        (
            "Release / report",
            "markdown",
            "Release_report.md",
            "text/markdown",
        ),
        ("Dashboard", "html", "Dashboard.html", "text/html"),
        ("Dashboard.html", "html", "Dashboard.html", "text/html"),
        ("Icon", "svg", "Icon.svg", "image/svg+xml"),
        ("Flow", "mermaid", "Flow.mmd", "text/plain"),
        ("Metrics", "chart_json", "Metrics.json", "application/json"),
        ("   ", "code", "artifact.txt", "text/plain"),
        ("main.rs", "code", "main.rs", "text/plain"),
        (
            "../../../etc/passwd",
            "html",
            "etc_passwd.html",
            "text/html",
        ),
        ("CON", "markdown", "artifact_CON.md", "text/markdown"),
    ];
    for (title, kind, expected_file, expected_mime) in cases {
        let spec = resolve_export_descriptor(title, kind);
        assert_eq!(spec.filename, expected_file, "title={title} kind={kind}");
        assert_eq!(spec.mime_type, expected_mime, "title={title} kind={kind}");
    }
    assert_eq!(artifact_language("code", "main.rs"), "rs");
    assert_eq!(artifact_language("code", "README"), "code");
}

#[test]
fn wire_validator_rejects_closed_schema_and_phone_policy_violations() {
    let aid = art_id('a');
    let err = validate_artifact_wire_frame(
        &serde_json::json!({
            "type": "artifact_list",
            "reqId": "r1",
            "clientRequestId": "c1",
            "bogus": 123
        })
        .to_string(),
        true,
    )
    .expect_err("unknown field must fail");
    assert!(matches!(
        err,
        ArtifactStoreError::ContractViolation { ref code, .. } if code == "closed_frame_unknown_field"
    ));

    let err_null = validate_artifact_wire_frame(
        &serde_json::json!({
            "type": "artifact_list",
            "reqId": "r1",
            "clientRequestId": "c1",
            "cursor": null
        })
        .to_string(),
        true,
    )
    .expect_err("null field must fail");
    assert!(matches!(
        err_null,
        ArtifactStoreError::ContractViolation { ref code, .. } if code == "null_field_rejected"
    ));

    let err_machine = validate_artifact_wire_frame(
        &serde_json::json!({
            "type": "artifact_get",
            "reqId": "r1",
            "clientRequestId": "c1",
            "artifactId": aid,
            "machine": { "nodeId": "env-2", "name": "Desk" }
        })
        .to_string(),
        true,
    )
    .expect_err("machine pivot must fail in phone_only mode");
    assert!(matches!(
        err_machine,
        ArtifactStoreError::ContractViolation { ref code, .. } if code == "local_ui_only"
    ));

    assert!(validate_client_request_id("has space").is_err());
    assert!(validate_artifact_title("bad\ntitle").is_err());
    assert!(validate_artifact_title(&"a".repeat(201)).is_err());
    assert!(
        build_artifact_update_frame(
            "r1",
            "c1",
            &ArtifactUpdateInput {
                artifact_id: aid.clone(),
                expected_version: 1,
                text: Some("x".into()),
                old_text: Some("a".into()),
                new_text: Some("b".into()),
            }
        )
        .is_err()
    );

    let patch = build_artifact_update_frame(
        "r2",
        "c2",
        &ArtifactUpdateInput {
            artifact_id: aid.clone(),
            expected_version: 1,
            text: None,
            old_text: Some("old".into()),
            new_text: Some("new".into()),
        },
    )
    .expect("patch mode update");
    assert_eq!(patch.method, "artifact.update");
    assert!(!patch.phone_allowed);
    assert_eq!(patch.required_scope.as_deref(), Some("mcp_thread_only"));

    // Regression (P1 #1): missing required fields, wrong JSON types, invalid versions/limits/machine.
    for bad in [
        r#"{"type":"artifact_get","reqId":"r1","clientRequestId":"c1"}"#.to_owned(),
        r#"{"type":"artifact_get","reqId":"r1","clientRequestId":"c1","artifactId":123}"#
            .to_owned(),
        format!(
            r#"{{"type":"artifact_delete","reqId":"r1","clientRequestId":"c1","artifactId":"{aid}","expectedVersion":-1}}"#
        ),
        format!(
            r#"{{"type":"artifact_set_pinned","reqId":"r1","clientRequestId":"c1","artifactId":"{aid}","version":1,"pinned":"yes"}}"#
        ),
        r#"{"type":"artifact_list","reqId":"r1","clientRequestId":"c1","limit":0}"#.to_owned(),
        r#"{"type":"artifact_list","reqId":"r1","clientRequestId":"c1","limit":101}"#.to_owned(),
        format!(
            r#"{{"type":"artifact_get","reqId":"r1","clientRequestId":"c1","artifactId":"{aid}","machine":{{"nodeId":"env-1"}}}}"#
        ),
    ] {
        assert!(
            validate_artifact_wire_frame(&bad, false).is_err(),
            "malformed frame must fail validation: {bad}"
        );
    }
}
