// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Regression tests for additive upstream v0.87.0 dual-surface contracts and
//! GOAT compatibility invariants (`include_ocr`, legacy split tools, and merged tools).

use crate::{
    classify_cursor_semantics, is_action_result_tool, tool_contract, validate_success_output,
    CursorAction, DesktopMetadata, GetDesktopStateInput, GetWindowStateInput, HoverInput,
    SetAgentCursorInput, ToolInput,
};
use serde_json::json;

#[test]
fn dual_surface_exposes_both_v087_merged_and_legacy_split_tools() {
    for name in [
        "hover",
        "move_cursor",
        "set_agent_cursor",
        "set_agent_cursor_enabled",
        "set_agent_cursor_motion",
        "set_agent_cursor_theme",
        "set_agent_cursor_badge",
        "get_screen_size",
        "get_cursor_position",
        "hotkey",
        "verify_state",
    ] {
        assert!(
            tool_contract(name).is_some(),
            "dual-surface contract must advertise {name}"
        );
    }
    assert!(is_action_result_tool("hover"));
    assert!(is_action_result_tool("move_cursor"));
    assert_eq!(
        classify_cursor_semantics("hover", &json!({"x": 10, "y": 20}))
            .expect("hover semantics")
            .action,
        CursorAction::Navigate
    );
    assert!(classify_cursor_semantics("set_agent_cursor", &json!({"session": "s"})).is_none());
}

#[test]
fn hover_and_set_agent_cursor_validate_v087_wire_shapes() {
    let hover: HoverInput = serde_json::from_value(json!({
        "x": 120.5,
        "y": 48.0,
        "target": {"kind": "window", "pid": 42, "window_id": 7},
        "delivery_mode": "foreground",
        "session": "s1"
    }))
    .expect("valid HoverInput");
    assert_eq!(hover.validate(), Ok(()));
    assert_eq!(HoverInput::TOOL_NAME, "hover");

    let cursor_enabled: SetAgentCursorInput =
        serde_json::from_value(json!({"session": "s1", "enabled": false}))
            .expect("valid SetAgentCursorInput enabled");
    assert_eq!(cursor_enabled.validate(), Ok(()));

    let cursor_badge: SetAgentCursorInput = serde_json::from_value(json!({
        "session": "s1",
        "badge": {"show_session_label": false}
    }))
    .expect("valid SetAgentCursorInput badge");
    assert_eq!(cursor_badge.validate(), Ok(()));

    let cursor_empty: SetAgentCursorInput =
        serde_json::from_value(json!({"session": "s1"})).expect("parses before validate");
    assert!(cursor_empty.validate().is_err());

    let cursor_blank_session: SetAgentCursorInput =
        serde_json::from_value(json!({"session": "", "enabled": true}))
            .expect("parses before validate");
    assert!(cursor_blank_session.validate().is_err());

    assert_eq!(
        validate_success_output(
            "set_agent_cursor",
            json!({"session": "s1", "enabled": true, "badge": {"show_session_label": false}}),
        ),
        Ok(true)
    );
}

#[test]
fn get_desktop_state_supports_jpeg_and_metadata_only_and_rejects_mixed_options() {
    let jpeg: GetDesktopStateInput = serde_json::from_value(json!({
        "screenshot_format": "jpeg",
        "screenshot_quality": 80,
        "display_only": true
    }))
    .expect("valid jpeg desktop input");
    assert_eq!(jpeg.validate(), Ok(()));

    let display_meta: GetDesktopStateInput =
        serde_json::from_value(json!({"metadata_only": "display"}))
            .expect("valid metadata_only display");
    assert_eq!(display_meta.metadata_only, Some(DesktopMetadata::Display));
    assert_eq!(display_meta.validate(), Ok(()));

    let mixed: GetDesktopStateInput = serde_json::from_value(json!({
        "metadata_only": "pointer",
        "screenshot_format": "jpeg"
    }))
    .expect("parses before validate");
    assert!(mixed.validate().is_err());

    assert_eq!(
        validate_success_output(
            "get_desktop_state",
            json!({
                "platform": "macos",
                "display": "main",
                "screenshot_width": 1366,
                "screenshot_height": 888,
                "screen_width": 1512,
                "screen_height": 982,
                "scale_factor": 2.0,
                "screenshot_mime_type": "image/jpeg"
            }),
        ),
        Ok(true)
    );
    assert_eq!(
        validate_success_output(
            "get_desktop_state",
            json!({"width": 1512.0, "height": 982.0, "scale_factor": 2.0}),
        ),
        Ok(true)
    );
    assert_eq!(
        validate_success_output("get_desktop_state", json!({"x": 100.0, "y": 200.0})),
        Ok(true)
    );
    assert!(validate_success_output("get_desktop_state", json!({"available": true}),).is_err());
}

#[test]
fn get_window_state_contract_advertises_optional_include_ocr() {
    let contract = tool_contract("get_window_state").expect("get_window_state contract");
    assert_eq!(
        contract.input_schema["properties"]["include_ocr"]["type"],
        json!("boolean")
    );
    let input: GetWindowStateInput = serde_json::from_value(json!({
        "pid": 42,
        "window_id": 7,
        "include_ocr": false
    }))
    .expect("valid include_ocr input");
    assert_eq!(input.include_ocr, Some(false));
    let omitted: GetWindowStateInput =
        serde_json::from_value(json!({"pid": 42, "window_id": 7})).expect("omitted include_ocr");
    assert_eq!(omitted.include_ocr, None);
}
