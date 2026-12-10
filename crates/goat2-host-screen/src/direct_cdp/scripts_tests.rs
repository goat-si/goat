use super::*;

#[test]
fn wait_result_rejects_invalid_and_accepts_valid() {
    assert!(parse_page_wait_result(&serde_json::json!({"met": true, "elapsedMs": 1})).is_some());
    assert!(parse_page_wait_result(&serde_json::json!({"met": "true", "elapsedMs": 1})).is_none());
}

#[test]
fn javascript_functions_parse_when_node_available() {
    use std::process::Command;
    let scripts = [
        OBSERVE_FN,
        QUERY_SELECTOR_FN,
        CENTER_BY_ID_FN,
        CENTER_BY_SELECTOR_FN,
        FOCUS_EDITABLE_BY_ID_FN,
        SELECT_OPTION_BY_ID_FN,
        SELECT_TEXT_BY_ID_FN,
        CHECK_FILE_INPUT_BY_ID_FN,
        GET_ELEMENT_BY_ID_FN,
        PAGE_WAIT_FN,
        PAGE_WITNESS_FN,
        COLLECT_REDACTION_FN,
        SET_VALUE_BY_ID_FN,
        SCROLL_FN,
    ];
    for script in scripts {
        match Command::new("node")
            .args([
                "-e",
                "new Function('return (' + process.argv[1] + ')')",
                script,
            ])
            .status()
        {
            Ok(status) => assert!(status.success()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("node unavailable; JS syntax check skipped");
                return;
            }
            Err(e) => panic!("node failed: {e}"),
        }
    }
}

#[test]
fn call_arguments_keep_user_text_out_of_script() {
    let args = PageWaitArgs {
        text: Some("'); throw Error() //".into()),
        timeout_ms: 17,
        ..Default::default()
    };
    let (source, arguments) = page_wait_call(&args);
    assert!(!source.contains("throw Error()"));
    assert_eq!(arguments[0]["value"]["text"], "'); throw Error() //");
    assert_eq!(arguments[0]["value"]["timeoutMs"], 17);
}

#[test]
fn witness_evidence_requires_quiet_and_typing_value() {
    let before = parse_page_action_witness(&serde_json::json!({"docId":"x", "mutSeq":0,"eventSeq":0,"quietMs":200, "activeElement":{"focusId":1,"filled":false}})).unwrap();
    let after = parse_page_action_witness(&serde_json::json!({"docId":"x", "mutSeq":1,"eventSeq":1,"quietMs":0, "activeElement":{"focusId":1,"filled":true}})).unwrap();
    assert_eq!(
        witness_mutation_evidence("click", &before, &after),
        ["observed:input_event", "observed:dom_mutated"]
    );
    assert!(witness_mutation_evidence("type_text", &before, &after).is_empty());
    assert_eq!(
        witness_active_evidence("type_text", &before, &after),
        ["observed:value_changed"]
    );
}

#[test]
fn selector_guard_decodes_escapes_and_blocks_partial_matches() {
    assert!(wait_selector_reads_attribute_text(r#"[data-token^="x"]"#));
    assert!(wait_selector_reads_attribute_text(r#"[\76 alue="x"]"#));
    assert!(!wait_selector_reads_attribute_text(r#"[data-testid="x"]"#));
}

#[test]
fn evidence_only_changes_success_and_deduplicates() {
    let evidence = vec![
        "observed:input_event".to_string(),
        "observed:input_event".to_string(),
    ];
    let mut ok = serde_json::json!({"kind":"ok", "value":{"existing":true}});
    attach_evidence(&mut ok, &evidence);
    assert_eq!(ok["value"]["existing"], true);
    assert_eq!(
        ok["value"]["_verification"]["evidence"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let mut refused = serde_json::json!({"kind":"refused"});
    attach_evidence(&mut refused, &evidence);
    assert!(refused.get("value").is_none());
}

#[test]
fn wait_condition_maps_only_page_eligible_targets() {
    let css: ScreenTabCondition = serde_json::from_value(serde_json::json!({"target":{"kind":"selector","selector":"#save"},"state":"visible","enabled":true})).unwrap();
    let args = wait_args_from_condition(&css).unwrap();
    assert_eq!(args.selector.as_deref(), Some("#save"));
    assert_eq!(args.state.as_deref(), Some("visible"));
    assert_eq!(args.enabled, Some(true));
    let role: ScreenTabCondition = serde_json::from_value(
        serde_json::json!({"target":{"kind":"selector","selector":"role=button"}}),
    )
    .unwrap();
    assert!(wait_args_from_condition(&role).is_none());
}

#[test]
fn redaction_collection_validation_and_layout() {
    let mut v = serde_json::json!({"ok":true,"dpr":2,"viewportWidth":800,"viewportHeight":600,"scrollX":0,"scrollY":10,"docWidth":800,"docHeight":1200,"overflow":false,
       "fields":[{"index":0,"type":"password","autocomplete":null,"name":null,"id":null,"ariaLabel":null,"placeholder":null,"title":null,"labelTexts":["Password"],"value":"abc","maskedByCss":false,"rects":[{"x":1,"y":2,"width":30,"height":20}]}],
       "texts":[{"index":0,"text":"hello","rects":[{"x":1,"y":3,"width":20,"height":5}]}],"opaque":[{"reason":"iframe","rect":{"x":2,"y":2,"width":50,"height":50}}]});
    let a = parse_redaction_collection(&v).unwrap();
    let frame = to_collected_frame(&a);
    assert_eq!(frame.fields[0].type_.as_deref(), Some("password"));
    assert_eq!(frame.fields[0].label_texts, ["Password"]);
    assert_eq!(frame.texts[0].text, "hello");
    assert!(!frame.overflow);
    assert!(same_layout(&a, &parse_redaction_collection(&v).unwrap()));
    v["fields"][0]["rects"][0]["x"] = serde_json::json!(4);
    assert!(!same_layout(&a, &parse_redaction_collection(&v).unwrap()));
    v["dpr"] = serde_json::json!(f64::NAN);
    assert!(parse_redaction_collection(&v).is_none());
    v["dpr"] = serde_json::json!(2);
    v["fields"][0].as_object_mut().unwrap().remove("name");
    assert!(parse_redaction_collection(&v).is_none());
}
