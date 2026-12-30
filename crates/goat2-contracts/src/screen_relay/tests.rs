//! Screen relay contract tests.
use super::*;
use serde_json::json;

fn tab() -> serde_json::Value {
    json!({"threadId":"t","tabId":"a","generation":1})
}

fn target_ref() -> serde_json::Value {
    json!({"kind":"ref","elementRef":{"frameId":"f1","backendNodeId":42}})
}

fn target_selector() -> serde_json::Value {
    json!({"kind":"selector","selector":"button.submit"})
}

fn target_point() -> serde_json::Value {
    json!({"kind":"point","point":{"x":10,"y":20}})
}

/// The hand-kept KNOWN_OPS / KNOWN_OUTCOMES lists match the variants' wire tags, and the
/// Unknown / Other fallbacks refuse every one of them.
#[test]
fn known_lists_match_the_variants_and_fallbacks_refuse_them() {
    let ops = [
        json!({"op":"open","url":"u"}),
        json!({"op":"close","tabRef":tab(),"byPerson":true}),
        json!({"op":"navigate","tabRef":tab(),"url":"u"}),
        json!({"op":"history","tabRef":tab(),"direction":"forward"}),
        json!({"op":"observe","tabRef":tab(),"interactiveOnly":true,"fullPage":false,"scope":"#main","compact":true}),
        json!({"op":"logs","tabRef":tab(),"sinceTimestampMs":1700000000000u64}),
        json!({"op":"receipt","requestId":"0123456789abcdef0123456789abcdef.host0123456789abcdef-1:1"}),
        json!({"op":"click","tabRef":tab(),"target":target_ref(),"button":"left","count":2,"modifiers":["ctrl","shift"],"checked":true,"timeoutMs":5000}),
        json!({"op":"hover","tabRef":tab(),"target":target_selector(),"timeoutMs":3000}),
        json!({"op":"type_text","tabRef":tab(),"text":"hello\nworld","target":target_ref(),"replace":true}),
        json!({"op":"press_key","tabRef":tab(),"key":"Enter","modifiers":["meta","alt"]}),
        json!({"op":"scroll","tabRef":tab(),"target":target_point(),"deltaX":0,"deltaY":300}),
        json!({"op":"set_value","tabRef":tab(),"target":target_selector(),"text":""}),
        json!({"op":"drag","tabRef":tab(),"from":target_ref(),"to":target_point()}),
        json!({"op":"select_text","tabRef":tab(),"target":target_ref(),"text":"foo","occurrence":1,"prefix":"pre","suffix":"suf","selection":"cursor_after"}),
        json!({"op":"verify_state","tabRef":tab(),"condition":{"text":"ready","loadState":"networkIdle","value":"ok","enabled":true}}),
        json!({"op":"screenshot","tabRef":tab(),"region":{"x":1,"y":2,"width":100,"height":50},"format":"jpeg","quality":85,"target":target_ref(),"restore":true}),
        json!({"op":"list_tabs"}),
        json!({"op":"select_tab","tabId":"tab-1","url":"https://example.com","mentionId":"m-1","identity":"target-1"}),
        json!({"op":"claim","tabRef":tab()}),
        json!({"op":"keep","tabRef":tab(),"reason":"deliverable"}),
        json!({"op":"reload","tabRef":tab(),"ignoreCache":true}),
        json!({"op":"status","tabRef":tab()}),
        json!({"op":"read_page","tabRef":tab(),"maxChars":4000,"format":"markdown","offset":10,"revision":"rev-1","maxBytes":8192,"settleMs":200,"timeoutMs":5000,"scope":"article"}),
        json!({"op":"select","tabRef":tab(),"target":target_selector(),"value":"v","label":"L","values":["v","w"],"index":0}),
        json!({"op":"wait_for","tabRef":tab(),"condition":{"urlIncludes":"example","loadState":"domContentLoaded","target":target_selector(),"checked":false,"selected":true,"state":"visible"},"timeoutMs":5000}),
        json!({"op":"evaluate","tabRef":tab(),"expression":"1 + 1"}),
        json!({"op":"dialog","tabRef":tab(),"accept":true,"promptText":"ok"}),
        json!({"op":"upload","tabRef":tab(),"target":target_selector(),"files":["/tmp/a.txt"]}),
        json!({"op":"fetch","tabRef":tab(),"url":"https://example.com/api","format":"text","maxChars":2048}),
        json!({"op":"fill_secret","tabRef":tab(),"target":target_selector(),"origin":"https://example.com","kind":"one_time_code","value":"123456"}),
        json!({"op":"fill_login","tabRef":tab(),"origin":"https://example.com","username":"alice","password":"secret-password"}),
        json!({"op":"fill_card","tabRef":tab(),"origin":"https://example.com","number":"4111111111111111","expiryMonth":"12","expiryYear":"2030","cvc":"123","name":"Alice"}),
        json!({"op":"live_frame","tabRef":tab(),"maxWidth":960,"quality":72,"allowHumanOwner":false}),
        json!({"op":"human_take_control","tabRef":tab()}),
        json!({"op":"human_release_control","tabRef":tab()}),
        json!({"op":"human_input","tabRef":tab(),"event":{"type":"probe","x":120,"y":240}}),
        json!({"op":"human_navigate","tabRef":tab(),"url":"https://example.com"}),
        json!({"op":"emulate","tabRef":tab(),"emulation":{"viewport":{"width":390,"height":844},"colorScheme":"dark"}}),
        json!({"op":"network","tabRef":tab(),"query":{"failedOnly":true}}),
        json!({"op":"ws_frames","tabRef":tab(),"query":{"direction":"sent"}}),
        json!({"op":"analyze","tabRef":tab()}),
        json!({"op":"open_with_profile","url":"u","profile":{"incognito":true}}),
        json!({"op":"open_in_engine","url":"https://example.com","engine":"chrome","profile":"Work"}),
        json!({"op":"list_engine_tabs","engine":"chrome","profile":"Work"}),
        json!({"op":"wait_for_function","tabRef":tab(),"expression":"window.ready","timeoutMs":5000,"pollingMs":100}),
        json!({"op":"wait_for_download","tabRef":tab(),"filename":"report.csv"}),
        json!({"op":"pdf","tabRef":tab(),"pdf":{"paper":"letter"}}),
        json!({"op":"export_har","tabRef":tab(),"query":{"limit":50}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*/api/*","action":{"kind":"abort","errorReason":"blocked_by_client"}}}),
        json!({"op":"unroute","tabRef":tab()}),
        json!({"op":"clear_storage","tabRef":tab()}),
        json!({"op":"claim_external_tab","engine":"builtin","tabId":"tab-1","expectedOrigin":"https://example.com","mentionId":"m-1"}),
        json!({"op":"release_claimed_tabs","through":"0123456789abcdef0123456789abcdef.host0123456789abcdef-1:7"}),
        json!({"op":"dom_settle","tabRef":tab(),"quietMs":80,"noisyCeilingMs":600,"timeoutMs":1500}),
        json!({"op":"paste","tabRef":tab(),"text":"<b>x</b>","target":target_ref(),"html":true}),
        json!({"op":"extract","tabRef":tab(),"items":"li","fields":{"title":"h2","url":"a@href"},"limit":500}),
        json!({"op":"collect","tabRef":tab(),"items":"li","fields":{"title":"h2"},"limit":2000,"scrolls":100}),
        json!({"op":"read_inbox","limit":50,"clear":true}),
        json!({"op":"clear_inbox","ids":["item-1"]}),
    ];
    assert_eq!(ops.len(), KNOWN_OPS.len());
    for op in ops {
        let request: ScreenTabRequest = serde_json::from_value(op.clone()).unwrap();
        assert!(!matches!(request, ScreenTabRequest::Unknown(_)), "{op}");
        let serialized = serde_json::to_value(&request).unwrap();
        assert_eq!(serialized, op);
        let tag = serialized["op"].clone();
        assert!(KNOWN_OPS.contains(&tag.as_str().unwrap()), "{tag}");
        assert!(serde_json::from_value::<ScreenTabRequestUnknown>(json!({"op": tag})).is_err());
    }
    let outcomes = [
        json!({"kind":"ok"}),
        json!({"kind":"refused","reason":"tab_limit"}),
        json!({"kind":"unknown","reason":"lost_channel"}),
    ];
    assert_eq!(outcomes.len(), KNOWN_OUTCOMES.len());
    for outcome in outcomes {
        let parsed: ScreenTabOutcome = serde_json::from_value(outcome.clone()).unwrap();
        assert!(!matches!(parsed, ScreenTabOutcome::Other(_)), "{outcome}");
        let tag = serde_json::to_value(&parsed).unwrap()["kind"].clone();
        assert!(KNOWN_OUTCOMES.contains(&tag.as_str().unwrap()), "{tag}");
        assert!(serde_json::from_value::<ScreenTabOutcomeOther>(json!({"kind": tag})).is_err());
    }
}

#[test]
fn relay_text_types_enforce_bounds_and_control_rules() {
    // ScreenRelayText allows empty and multiline (\n, \r, \t) up to 65536 chars, rejects other controls.
    assert!(ScreenRelayText::new("").is_some());
    assert!(ScreenRelayText::new("a\nb\rc\td").is_some());
    assert!(ScreenRelayText::new("a".repeat(65_536)).is_some());
    assert!(ScreenRelayText::new("a".repeat(65_537)).is_none());
    assert!(ScreenRelayText::new("bad\x00null").is_none());
    assert!(ScreenRelayText::new("bad\x1besc").is_none());

    // Single-line no-controls text types reject empty and controls including \n.
    assert!(ScreenRelaySelector::new("").is_none());
    assert!(ScreenRelaySelector::new("a\nb").is_none());
    assert!(ScreenRelaySelector::new("a".repeat(2048)).is_some());
    assert!(ScreenRelaySelector::new("a".repeat(2049)).is_none());

    assert!(ScreenRelayKey::new("").is_none());
    assert!(ScreenRelayKey::new("Enter").is_some());
    assert!(ScreenRelayKey::new("a".repeat(65)).is_none());

    assert!(ScreenRelayShortText::new("").is_none());
    assert!(ScreenRelayShortText::new("a".repeat(256)).is_some());
    assert!(ScreenRelayShortText::new("a".repeat(257)).is_none());

    assert!(ScreenRelayFilePath::new("").is_none());
    assert!(ScreenRelayFilePath::new("/tmp/a.png").is_some());
    assert!(ScreenRelayFilePath::new("a".repeat(4096)).is_some());
    assert!(ScreenRelayFilePath::new("a".repeat(4097)).is_none());
}

#[test]
fn values_print_only_their_size_and_thread_keys_refuse_feff() {
    let value = ScreenRelayValue::new(json!({"secret page text": "hunter2"})).unwrap();
    let printed = format!("{value:?}");
    assert!(
        !printed.contains("hunter2") && printed.contains("bytes"),
        "{printed}"
    );
    let text = ScreenRelayText::new("typed-secret-hunter2").unwrap();
    let printed_text = format!("{text:?}");
    assert!(
        !printed_text.contains("hunter2") && printed_text.contains("bytes"),
        "{printed_text}"
    );
    let secret = ScreenRelaySecretValue::new("super-secret-hunter2").unwrap();
    let printed_secret = format!("{secret:?}");
    assert_eq!(printed_secret, "ScreenRelaySecretValue(<redacted>)");
    assert!(ScreenRelaySecretValue::new("").is_none());
    assert!(ScreenRelaySecretValue::new("a".repeat(8192)).is_some());
    assert!(ScreenRelaySecretValue::new("a".repeat(8193)).is_none());
    assert!(ScreenRelaySecretValue::new("bad\x00null").is_none());
    assert!(ScreenRelayThreadKey::new("a:\u{feff}b").is_none());
    assert!(ScreenRelayThreadKey::new("a:b").is_some());
    assert!(
        serde_json::from_value::<ScreenTabScreenshotRegion>(
            json!({"x": -1, "y": 0, "width": 10, "height": 10})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ScreenTabScreenshotRegion>(
            json!({"x": 0, "y": -1, "width": 10, "height": 10})
        )
        .is_err()
    );
}
