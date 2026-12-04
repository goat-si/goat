use goat2_contracts::{ClientFrame, HostFrame, phone_codec::*};
use serde_json::json;

#[test]
fn envelopes_and_refusals() {
    let bytes = encode_phone_envelope(1, 0x12345678, &[0xab, 0xcd]);
    assert_eq!(bytes, [1, 1, 0x12, 0x34, 0x56, 0x78, 0xab, 0xcd]);
    assert_eq!(
        decode_phone_envelope(&bytes),
        Ok(PhoneEnvelope {
            kind: 1,
            dictionary: 0x12345678,
            payload: &[0xab, 0xcd]
        })
    );
    assert_eq!(
        decode_phone_envelope(&[]),
        Err(PhoneEnvelopeError::ShortHeader)
    );
    assert_eq!(
        decode_phone_envelope(&[2, 1, 0, 0, 0, 0, 1]),
        Err(PhoneEnvelopeError::UnknownVersion)
    );
    assert_eq!(
        decode_phone_envelope(&[1, 2, 0, 0, 0, 0, 1]),
        Err(PhoneEnvelopeError::UnknownKind)
    );
    assert_eq!(
        decode_phone_envelope(&[1, 1, 0, 0, 0, 0]),
        Err(PhoneEnvelopeError::EmptyPayload)
    );
}

#[test]
fn frames_round_trip_and_command_is_closed() {
    let select = r#"{"type":"select_phone_codec","reqId":"r","clientRequestId":"c","codec":"zstd_json","dictionaries":[0,1]}"#;
    let command: ClientFrame = serde_json::from_str(select).unwrap();
    assert_eq!(command.client_request_id(), Some("c"));
    assert_eq!(serde_json::to_string(&command).unwrap(), select);
    let subscribe = r#"{"type":"subscribe_terminal","subId":"s","terminalId":"t","cols":80,"rows":24,"patches":true}"#;
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<ClientFrame>(subscribe).unwrap()).unwrap(),
        subscribe
    );
    let selected = r#"{"type":"phone_codec_selected","codec":"zstd_json","dictionary":1}"#;
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<HostFrame>(selected).unwrap()).unwrap(),
        selected
    );
    let patch = r#"{"type":"terminal_patch","subId":"s","terminalId":"t","cursor":{"epoch":1,"position":2},"cols":2,"rows":1,"cursorRow":0,"cursorCol":1,"cursorVisible":true,"full":true,"styles":[{}],"lines":[{"row":0,"runs":[{"text":"hi","style":0}]}]}"#;
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<HostFrame>(patch).unwrap()).unwrap(),
        patch
    );
    for dictionaries in [
        json!([1, 1]),
        json!([0, 1, 2, 3, 4, 5, 6, 7, 8]),
        json!("SECRET"),
    ] {
        let e = serde_json::from_value::<ClientFrame>(json!({"type":"select_phone_codec", "reqId":"r", "clientRequestId":"c", "codec":"zstd_json", "dictionaries":dictionaries})).unwrap_err().to_string();
        assert!(
            e.contains("invalid client frame") && !e.contains("SECRET"),
            "{e}"
        );
    }
    let e = serde_json::from_value::<ClientFrame>(json!({"type":"select_phone_codec", "reqId":"r", "clientRequestId":"c", "codec":"zstd_json", "dictionaries":[], "SECRET":"SECRET"})).unwrap_err().to_string();
    assert!(
        e.contains("invalid client frame") && !e.contains("SECRET"),
        "{e}"
    );
}

#[test]
fn schema_matches_dictionary_and_color_bounds() {
    let schema = goat2_contracts::codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema)
        .unwrap();
    for dictionaries in [
        json!([]),
        json!([0, 1]),
        json!([1, 1]),
        json!([0, 1, 2, 3, 4, 5, 6, 7, 8]),
        json!([4294967296_u64]),
    ] {
        let value = json!({"type":"select_phone_codec", "reqId":"r", "clientRequestId":"c", "codec":"zstd_json", "dictionaries":dictionaries});
        assert_eq!(
            validator.is_valid(&value),
            serde_json::from_value::<ClientFrame>(value.clone()).is_ok(),
            "{value}"
        );
    }
    let schema = goat2_contracts::codegen::schema_value::<TerminalStyle>();
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema)
        .unwrap();
    for color in [
        json!(0),
        json!(255),
        json!(256),
        json!(16777216),
        json!(33554431),
        json!(33554432),
    ] {
        let value = json!({"fg":color});
        assert_eq!(
            validator.is_valid(&value),
            serde_json::from_value::<TerminalStyle>(value.clone()).is_ok(),
            "{value}"
        );
    }
}

#[test]
fn patch_check_rejects_invalid_geometry() {
    let base = TerminalPatch {
        cols: 2,
        rows: 2,
        cursor_row: 0,
        cursor_col: 1,
        cursor_visible: true,
        full: false,
        styles: vec![TerminalStyle::default()],
        lines: vec![TerminalPatchLine {
            row: 1,
            runs: vec![TerminalRun {
                text: "hi".into(),
                style: 0,
            }],
        }],
    };
    assert!(base.check());
    for patch in [
        TerminalPatch {
            cols: 0,
            ..base.clone()
        },
        TerminalPatch {
            cols: 1001,
            ..base.clone()
        },
        TerminalPatch {
            rows: 501,
            ..base.clone()
        },
        TerminalPatch {
            cursor_row: 2,
            ..base.clone()
        },
        TerminalPatch {
            cursor_col: 2,
            ..base.clone()
        },
        TerminalPatch {
            styles: vec![TerminalStyle::default(); 257],
            ..base.clone()
        },
        TerminalPatch {
            styles: vec![],
            ..base.clone()
        },
        TerminalPatch {
            lines: vec![TerminalPatchLine {
                row: 2,
                runs: vec![],
            }],
            ..base.clone()
        },
        TerminalPatch {
            lines: vec![base.lines[0].clone(), base.lines[0].clone()],
            ..base.clone()
        },
        TerminalPatch {
            cols: 1,
            cursor_col: 0,
            lines: vec![TerminalPatchLine {
                row: 1,
                runs: vec![TerminalRun {
                    text: "abc".into(),
                    style: 0,
                }],
            }],
            ..base.clone()
        },
        TerminalPatch {
            full: true,
            ..base.clone()
        },
    ] {
        assert!(!patch.check(), "{patch:?}");
    }
}

#[test]
fn actual_patch_frame_checks_cells_and_preserves_flat_wire() {
    let wire = r#"{"type":"terminal_patch","subId":"s","terminalId":"t","cursor":{"epoch":1,"position":2},"cols":2,"rows":1,"cursorRow":0,"cursorCol":1,"cursorVisible":true,"full":true,"styles":[{}],"lines":[{"row":0,"runs":[{"text":"漢漢","style":0}]}]}"#;
    let frame: HostFrame = serde_json::from_str(wire).unwrap();
    assert_eq!(serde_json::to_string(&frame).unwrap(), wire);
    let HostFrame::TerminalPatch { mut patch, .. } = frame else {
        panic!("wrong frame")
    };
    assert!(patch.check());
    patch.lines[0].runs.clear();
    assert!(patch.check());
    for text in ["a\u{0}b", "a\u{7f}b", "a\u{80}b", "abcde"] {
        patch.lines[0].runs = vec![TerminalRun {
            text: text.into(),
            style: 0,
        }];
        assert!(!patch.check(), "{text:?}");
    }
}
