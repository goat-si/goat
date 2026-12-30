use goat2_contracts::{limits::*, *};
use serde_json::json;

#[test]
fn old_subagent_bytes_remain_unchanged() {
    let old = r#"{"type":"subagent","subagentId":"s","origin":"provider_native","driver":"d","providerInstanceId":"p","childThreadId":null,"prompt":"go","result":null}"#;
    let item: TurnItemBody = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_string(&item).unwrap(), old);
}

#[test]
fn serde_checks_utf16_bytes_and_writes() {
    let mut step = json!({"kind":"input", "model":"x"});
    step["model"] = "😀".repeat(101).into();
    assert!(serde_json::from_value::<SubagentStep>(step).is_err());
    let step: SubagentStep = serde_json::from_value(json!({"kind":"input", "text":"x"})).unwrap();
    let mut bad = step.clone();
    bad.model = Some("\n".into());
    assert!(serde_json::to_vec(&bad).is_err());
    bad = step.clone();
    bad.error = Some(false);
    assert!(serde_json::to_vec(&bad).is_err());
    let mut huge = SubagentActivity {
        steps: vec![step; 100],
        truncated: false,
    };
    for step in &mut huge.steps {
        step.text = Some("x".repeat(SUBAGENT_STEP_TEXT_MAX_UTF16));
    }
    assert!(serde_json::to_vec(&huge).is_err());
    let raw =
        json!({"steps":vec![json!({"kind":"input","text":"x".repeat(4096)});100],"truncated":true});
    assert!(serde_json::from_value::<SubagentActivity>(raw).is_err());
}

#[test]
fn detail_and_activity_fit_frame_even_when_detail_escapes() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/host_frame/command_result_subagent_activity.json"
    ))
    .unwrap();
    let mut frame: HostFrame = serde_json::from_value(fixture).unwrap();
    let HostFrame::CommandResult {
        value: Some(ref mut value),
        ..
    } = frame
    else {
        panic!()
    };
    let item = value.turn_item.as_mut().unwrap();
    if let TurnItemBody::Subagent { result, .. } = &mut item.body {
        *result = Some("\u{1}".repeat(TOOL_OUTPUT_BLOB_MAX_BYTES));
    } else {
        panic!()
    }
    let activity = value.subagent_activity.as_mut().unwrap();
    let step = SubagentStep {
        kind: SubagentStepKind::Input,
        at: None,
        model: None,
        text: Some("x".repeat(SUBAGENT_STEP_TEXT_MAX_UTF16)),
        tools: None,
        error: None,
    };
    activity.steps = vec![step; 64];
    activity.steps.last_mut().unwrap().text = Some(String::new());
    let base = serde_json::to_vec(activity).unwrap().len();
    activity.steps.last_mut().unwrap().text = Some("x".repeat(SUBAGENT_ACTIVITY_MAX_BYTES - base));
    let activity_bytes = serde_json::to_vec(activity).unwrap().len();
    assert_eq!(activity_bytes, SUBAGENT_ACTIVITY_MAX_BYTES);
    assert!(
        serde_json::from_slice::<SubagentActivity>(&serde_json::to_vec(activity).unwrap()).is_ok()
    );
    activity
        .steps
        .last_mut()
        .unwrap()
        .text
        .as_mut()
        .unwrap()
        .push('x');
    assert!(serde_json::to_vec(activity).is_err());
    activity
        .steps
        .last_mut()
        .unwrap()
        .text
        .as_mut()
        .unwrap()
        .pop();
    let frame_bytes = serde_json::to_vec(&frame).unwrap().len();
    assert!(frame_bytes < HOST_FRAME_MAX_BYTES / 2, "{frame_bytes}");
}

#[test]
fn subagent_bounds_refuse_invalid_writes_and_count_utf16() {
    let old = r#"{"type":"subagent","subagentId":"s","origin":"provider_native","driver":"d","providerInstanceId":"p","childThreadId":null,"prompt":"go","result":null}"#;
    let mut item: TurnItemBody = serde_json::from_str(old).unwrap();
    if let TurnItemBody::Subagent {
        child_session_id,
        model,
        duration_ms,
        ..
    } = &mut item
    {
        *child_session_id = Some("😀".repeat(128));
        *model = Some("m".into());
        *duration_ms = Some(MAX_SAFE_WIRE_INTEGER);
    } else {
        panic!()
    }
    assert!(serde_json::to_vec(&item).is_ok());
    if let TurnItemBody::Subagent {
        child_session_id, ..
    } = &mut item
    {
        *child_session_id = Some(format!("{}a", "😀".repeat(128)));
    }
    assert!(serde_json::to_vec(&item).is_err());
    let mut value: serde_json::Value = serde_json::from_str(old).unwrap();
    value["childSessionId"] = format!("{}a", "😀".repeat(128)).into();
    assert!(serde_json::from_value::<TurnItemBody>(value).is_err());
    if let TurnItemBody::Subagent {
        child_session_id,
        duration_ms,
        ..
    } = &mut item
    {
        *child_session_id = None;
        *duration_ms = Some(MAX_SAFE_WIRE_INTEGER + 1);
    }
    assert!(serde_json::to_vec(&item).is_err());
    let ok = json!({"kind":"input", "text":"😀".repeat(2048)});
    assert!(serde_json::from_value::<SubagentStep>(ok).is_ok());
    let bad = json!({"kind":"input", "text":format!("{}a", "😀".repeat(2048))});
    assert!(serde_json::from_value::<SubagentStep>(bad).is_err());
}

#[test]
fn command_result_limits_activity_to_200_steps() {
    let mut frame: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/host_frame/command_result_subagent_activity.json"
    ))
    .unwrap();
    let schema = jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap();
    for n in [200, 201] {
        frame["value"]["subagentActivity"]["steps"] = json!(vec![json!({"kind":"input"}); n]);
        assert_eq!(schema.is_valid(&frame), n == 200);
        assert_eq!(
            serde_json::from_value::<HostFrame>(frame.clone()).is_ok(),
            n == 200
        );
    }
}
