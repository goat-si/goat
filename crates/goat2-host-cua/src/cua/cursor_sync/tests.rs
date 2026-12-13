use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;

struct FakeCursorPort {
    calls: Mutex<Vec<(String, Value, tokio::time::Instant)>>,
    replies: Mutex<VecDeque<Value>>,
}

impl FakeCursorPort {
    fn new(replies: Vec<Value>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            replies: Mutex::new(replies.into()),
        }
    }

    fn recorded(&self) -> Vec<(String, Value)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(tool, args, _)| (tool.clone(), args.clone()))
            .collect()
    }

    fn recorded_deadlines(&self) -> Vec<(String, tokio::time::Instant)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(tool, _, deadline)| (tool.clone(), *deadline))
            .collect()
    }
}

#[async_trait]
impl DriverCursorPort for FakeCursorPort {
    async fn call_cursor_tool(
        &self,
        tool: &str,
        args: Value,
        deadline: tokio::time::Instant,
    ) -> EnvelopeReply {
        self.calls
            .lock()
            .unwrap()
            .push((tool.to_owned(), args, deadline));
        let envelope = self.replies.lock().unwrap().pop_front().unwrap_or_else(|| {
            json!({
                "status": "settled",
                "result": {
                    "isError": false,
                    "structuredContent": {}
                }
            })
        });
        EnvelopeReply {
            envelope,
            images: Vec::new(),
        }
    }
}

fn settled(structured: Value) -> Value {
    json!({
        "status": "settled",
        "result": {
            "isError": false,
            "structuredContent": structured
        }
    })
}

#[tokio::test]
async fn capture_proceeds_only_after_hide_confirmed_and_restores_when_enabled() {
    let port = FakeCursorPort::new(vec![
        settled(json!({"session": HOST_CURSOR_SESSION, "enabled": false})),
        settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
    ]);
    let captured = AtomicUsize::new(0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

    let result = capture_with_hidden_cursor(&port, true, deadline, || async {
        captured.fetch_add(1, Ordering::SeqCst);
        Ok("frame-ok")
    })
    .await
    .unwrap();

    assert_eq!(result.value, "frame-ok");
    assert!(!result.restore_transport_lost);
    assert_eq!(captured.load(Ordering::SeqCst), 1);
    assert_eq!(
        port.recorded(),
        vec![
            (
                "set_agent_cursor_enabled".to_owned(),
                json!({"session": HOST_CURSOR_SESSION, "enabled": false})
            ),
            (
                "set_agent_cursor_enabled".to_owned(),
                json!({"session": HOST_CURSOR_SESSION, "enabled": true})
            ),
        ]
    );
}

#[tokio::test]
async fn capture_does_not_reenable_cursor_when_disabled_in_settings() {
    let port = FakeCursorPort::new(vec![settled(
        json!({"session": HOST_CURSOR_SESSION, "enabled": false}),
    )]);
    let captured = AtomicUsize::new(0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

    let result = capture_with_hidden_cursor(&port, false, deadline, || async {
        captured.fetch_add(1, Ordering::SeqCst);
        Ok("frame-ok")
    })
    .await
    .unwrap();

    assert_eq!(result.value, "frame-ok");
    assert_eq!(captured.load(Ordering::SeqCst), 1);
    assert_eq!(
        port.recorded(),
        vec![(
            "set_agent_cursor_enabled".to_owned(),
            json!({"session": HOST_CURSOR_SESSION, "enabled": false})
        )]
    );
}

#[tokio::test]
async fn capture_fails_closed_when_hide_errors_times_out_or_is_unconfirmed() {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let cases = [
        // Driver returned an error.
        (
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {"code": "overlay_error"}
                }
            }),
            false,
        ),
        // Driver timed out without transport loss.
        (
            json!({
                "status": "unknown_outcome",
                "error": {"code": -32000, "message": "no answer before deadline", "transportLost": false}
            }),
            false,
        ),
        // Driver crashed / closed transport.
        (
            json!({
                "status": "unknown_outcome",
                "error": {"code": -32000, "message": "transport closed", "transportLost": true}
            }),
            true,
        ),
        // Tool refused before starting.
        (
            json!({
                "status": "not_started",
                "result": {"isError": true}
            }),
            false,
        ),
        // Driver settled but still reports enabled: true.
        (
            settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
            false,
        ),
        // Driver settled without confirming enabled state.
        (settled(json!({"session": HOST_CURSOR_SESSION})), false),
        // Driver settled without required session field on SetAgentCursorEnabledOutput.
        (settled(json!({"enabled": false})), false),
        // facility_unavailable for a DIFFERENT facility must still fail closed.
        (
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "status": "refused",
                        "refusal": {
                            "code": "facility_unavailable",
                            "facility": "screen_capture"
                        }
                    }
                }
            }),
            false,
        ),
        // facility_unavailable without facility field must fail closed.
        (
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "status": "refused",
                        "refusal": {"code": "facility_unavailable"}
                    }
                }
            }),
            false,
        ),
        // facility_unavailable with status != "refused" must fail closed.
        (
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "status": "error",
                        "refusal": {
                            "code": "facility_unavailable",
                            "facility": "macos_cursor_overlay"
                        }
                    }
                }
            }),
            false,
        ),
        // Local not_started refusal must fail closed even if payload mentions macos_cursor_overlay.
        (
            json!({
                "status": "not_started",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "status": "refused",
                        "refusal": {
                            "code": "facility_unavailable",
                            "facility": "macos_cursor_overlay"
                        }
                    }
                }
            }),
            false,
        ),
        // Freeform text content without structured JSON must fail closed.
        (
            json!({
                "status": "settled",
                "result": {
                    "isError": false,
                    "content": [{"type": "text", "text": "Agent cursor disabled."}]
                }
            }),
            false,
        ),
        // Text JSON content confirming enabled: true must fail closed.
        (
            json!({
                "status": "settled",
                "result": {
                    "isError": false,
                    "content": [{"type": "text", "text": "{\"session\":\"goat-host\",\"enabled\":true}"}]
                }
            }),
            false,
        ),
        // Text JSON content with unrelated {ok: true} must fail closed.
        (
            json!({
                "status": "settled",
                "result": {
                    "isError": false,
                    "content": [{"type": "text", "text": "{\"ok\":true}"}]
                }
            }),
            false,
        ),
    ];

    for (reply, expect_lost) in cases {
        let port = FakeCursorPort::new(vec![reply.clone()]);
        let captured = AtomicUsize::new(0);
        let err = capture_with_hidden_cursor(&port, true, deadline, || async {
            captured.fetch_add(1, Ordering::SeqCst);
            Ok("must-not-capture")
        })
        .await
        .unwrap_err();
        assert_eq!(err.error.code(), "cursor_hide_unconfirmed", "{reply}");
        assert_eq!(err.error.effect(), Effect::NotSent, "{reply}");
        assert_eq!(err.transport_lost, expect_lost, "{reply}");
        assert_eq!(
            captured.load(Ordering::SeqCst),
            0,
            "screenshot must never run when hide is unconfirmed: {reply}"
        );
        assert_eq!(
            port.recorded().len(),
            1,
            "restore must not run after failed hide: {reply}"
        );
    }
}

#[tokio::test]
async fn cursor_restore_deadline_is_strictly_bounded_to_restore_timeout() {
    let port = FakeCursorPort::new(vec![
        settled(json!({"session": HOST_CURSOR_SESSION, "enabled": false})),
        settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
    ]);
    let long_capture_deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let before = tokio::time::Instant::now();

    let _ = capture_with_hidden_cursor(&port, true, long_capture_deadline, || async {
        Ok("frame-ok")
    })
    .await
    .unwrap();

    let after = tokio::time::Instant::now();
    let deadlines = port.recorded_deadlines();
    assert_eq!(deadlines.len(), 2);
    assert_eq!(deadlines[0].0, "set_agent_cursor_enabled");
    assert_eq!(deadlines[1].0, "set_agent_cursor_enabled");
    let restore_deadline = deadlines[1].1;
    assert!(
        restore_deadline <= after + CURSOR_RESTORE_TIMEOUT + Duration::from_millis(50),
        "restore deadline must be strictly bounded to CURSOR_RESTORE_TIMEOUT"
    );
    assert!(
        restore_deadline < long_capture_deadline - Duration::from_secs(50),
        "restore deadline must never inherit a long capture deadline"
    );
    assert!(restore_deadline >= before + CURSOR_RESTORE_TIMEOUT - Duration::from_millis(50));
}

#[tokio::test]
async fn cursor_restores_even_when_capture_returns_error() {
    let port = FakeCursorPort::new(vec![
        settled(json!({"session": HOST_CURSOR_SESSION, "enabled": false})),
        settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
    ]);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

    let err = capture_with_hidden_cursor(&port, true, deadline, || async {
        Err::<(), AppError>(AppError::new(
            "downstream_failure",
            "capture failed",
            Effect::NotSent,
        ))
    })
    .await
    .unwrap_err();

    assert_eq!(err.error.code(), "downstream_failure");
    assert_eq!(
        port.recorded(),
        vec![
            (
                "set_agent_cursor_enabled".to_owned(),
                json!({"session": HOST_CURSOR_SESSION, "enabled": false})
            ),
            (
                "set_agent_cursor_enabled".to_owned(),
                json!({"session": HOST_CURSOR_SESSION, "enabled": true})
            ),
        ]
    );
}

#[tokio::test]
async fn sync_pins_host_theme_and_motion_and_respects_badge_and_enabled_settings() {
    let port = FakeCursorPort::new(vec![
        settled(json!({"session": HOST_CURSOR_SESSION, "theme": {"id": "goat.default"}})),
        settled(
            json!({"session": HOST_CURSOR_SESSION, "motion": {"style": "signature_arc", "timing": "steady"}}),
        ),
        settled(json!({"session": HOST_CURSOR_SESSION, "badge": {"show_session_label": false}})),
        settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
    ]);
    let mut config = HostCursorConfig::default();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

    let out = sync_driver_cursor(&port, &config, deadline).await;
    assert!(out.all_ok());
    assert_eq!(
        port.recorded(),
        vec![
            (
                "set_agent_cursor_theme".to_owned(),
                json!({
                    "session": HOST_CURSOR_SESSION,
                    "theme_id": "goat.default",
                    "reduced_motion": "auto"
                })
            ),
            (
                "set_agent_cursor_motion".to_owned(),
                json!({
                    "session": HOST_CURSOR_SESSION,
                    "style": "signature_arc",
                    "timing": "steady"
                })
            ),
            (
                "set_agent_cursor_badge".to_owned(),
                json!({
                    "session": HOST_CURSOR_SESSION,
                    "show_session_label": false
                })
            ),
            (
                "set_agent_cursor_enabled".to_owned(),
                json!({
                    "session": HOST_CURSOR_SESSION,
                    "enabled": true
                })
            ),
        ]
    );

    // Minimal mode shows the badge when 2+ bots are active or waiting for user.
    assert!(!config.show_session_label());
    config.active_bots = 2;
    assert!(config.show_session_label());
    config.active_bots = 1;
    config.waiting_for_user = true;
    assert!(config.show_session_label());
    config.waiting_for_user = false;
    assert!(!config.show_session_label());

    // Always mode shows the badge even for a single active bot.
    config.cursor_name_label = CursorNameLabel::Always;
    assert!(config.show_session_label());

    // Host show_agent_cursor=false overrides agent_cursor_enabled=true.
    config.show_agent_cursor = false;
    config.agent_cursor_enabled = true;
    assert!(!config.effective_enabled());
}

#[test]
fn typed_cursor_payloads_and_fixture_outputs_validate_against_driver_contracts() {
    let config = HostCursorConfig::default();
    let start_val = serde_json::to_value(start_session_input(&config)).unwrap();
    let theme_val = serde_json::to_value(cursor_theme_input(&config)).unwrap();
    let motion_val = serde_json::to_value(cursor_motion_input(&config)).unwrap();
    let badge_val = serde_json::to_value(cursor_badge_input(&config)).unwrap();
    let enabled_val = serde_json::to_value(cursor_enabled_input(false)).unwrap();

    // Round-trip every payload through the strict `deny_unknown_fields` contract inputs.
    assert_eq!(
        serde_json::from_value::<StartSessionInput>(start_val.clone()).unwrap(),
        start_session_input(&config)
    );
    assert_eq!(
        serde_json::from_value::<SetAgentCursorThemeInput>(theme_val.clone()).unwrap(),
        cursor_theme_input(&config)
    );
    assert_eq!(
        serde_json::from_value::<SetAgentCursorMotionInput>(motion_val.clone()).unwrap(),
        cursor_motion_input(&config)
    );
    assert_eq!(
        serde_json::from_value::<SetAgentCursorBadgeInput>(badge_val.clone()).unwrap(),
        cursor_badge_input(&config)
    );
    assert_eq!(
        serde_json::from_value::<SetAgentCursorEnabledInput>(enabled_val.clone()).unwrap(),
        cursor_enabled_input(false)
    );

    // Validate every tool payload against `cua_driver_contract::tool_contract` required fields
    // and allowed input field sets.
    let inputs = [
        (StartSessionInput::TOOL_NAME, start_val),
        (SetAgentCursorThemeInput::TOOL_NAME, theme_val),
        (SetAgentCursorMotionInput::TOOL_NAME, motion_val),
        (SetAgentCursorBadgeInput::TOOL_NAME, badge_val),
        (SetAgentCursorEnabledInput::TOOL_NAME, enabled_val),
    ];
    for (tool_name, payload) in inputs {
        let contract = cua_driver_contract::tool_contract(tool_name)
            .unwrap_or_else(|| panic!("missing contract for {tool_name}"));
        let allowed_fields = cua_driver_contract::tool_input_fields(tool_name)
            .unwrap_or_else(|| panic!("missing input fields for {tool_name}"));
        let obj = payload.as_object().expect("object payload");
        for key in obj.keys() {
            assert!(
                allowed_fields.contains(key),
                "{tool_name} sent unknown field {key}"
            );
        }
        if let Some(required) = contract
            .input_schema
            .get("required")
            .and_then(Value::as_array)
        {
            for req in required {
                let req_key = req.as_str().expect("string required key");
                assert!(
                    obj.contains_key(req_key),
                    "{tool_name} missing required field {req_key} in {payload}"
                );
            }
        }
    }

    // Validate canonical success outputs for all cursor tools against the driver contract.
    let outputs = [
        (
            "set_agent_cursor_enabled",
            json!({"session": HOST_CURSOR_SESSION, "enabled": false}),
        ),
        (
            "set_agent_cursor_badge",
            json!({
                "session": HOST_CURSOR_SESSION,
                "badge": {"show_session_label": false}
            }),
        ),
        (
            "set_agent_cursor_theme",
            json!({
                "session": HOST_CURSOR_SESSION,
                "theme": {
                    "id": HOST_CURSOR_THEME_ID,
                    "version": "1",
                    "profile": "default",
                    "reduced_motion": "auto",
                    "fallback": null
                }
            }),
        ),
        (
            "set_agent_cursor_motion",
            json!({
                "session": HOST_CURSOR_SESSION,
                "motion": {
                    "style": "signature_arc",
                    "timing": "steady",
                    "start_handle": 0.3,
                    "end_handle": 0.3,
                    "arc_size": 0.25,
                    "arc_flow": 0.0,
                    "spring": 0.72,
                    "glide_duration_ms": 0.0,
                    "dwell_after_click_ms": 80.0,
                    "idle_hide_ms": 15000.0,
                    "turn_radius": 80.0
                }
            }),
        ),
    ];
    for (tool_name, output) in outputs {
        let valid = cua_driver_contract::validate_success_output(tool_name, output.clone())
            .unwrap_or_else(|err| panic!("{tool_name} output rejected: {err}"));
        assert!(valid, "{tool_name} output must validate");
    }
    assert!(is_cursor_hide_confirmed(&settled(json!({
        "session": HOST_CURSOR_SESSION,
        "enabled": false
    }))));
}

#[test]
fn with_cursor_session_injects_host_session_only_when_absent_on_objects() {
    assert_eq!(
        with_cursor_session(json!({"x": 10, "y": 20})),
        json!({"x": 10, "y": 20, "session": HOST_CURSOR_SESSION})
    );
    assert_eq!(
        with_cursor_session(json!({"x": 10, "session": "custom"})),
        json!({"x": 10, "session": "custom"})
    );
    assert_eq!(with_cursor_session(json!(null)), json!(null));
    assert_eq!(with_cursor_session(json!([1, 2])), json!([1, 2]));
}

#[tokio::test]
async fn capture_proceeds_without_restore_when_macos_cursor_overlay_facility_unavailable() {
    let refusal = json!({
        "status": "settled",
        "result": {
            "content": [{
                "type": "text",
                "text": "macOS agent cursor overlay is unavailable: this runtime owner has no certified AppKit main-thread host adapter"
            }],
            "isError": true,
            "structuredContent": {
                "status": "refused",
                "refusal": {
                    "code": "facility_unavailable",
                    "facility": "macos_cursor_overlay",
                    "message": "macOS agent cursor overlay is unavailable"
                },
                "safety": {
                    "possibleCommit": false,
                    "retryClass": "none",
                    "writeStatus": "refused",
                    "code": "facility_unavailable"
                }
            }
        }
    });
    let port = FakeCursorPort::new(vec![refusal]);
    let captured = AtomicUsize::new(0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

    let result = capture_with_hidden_cursor(&port, true, deadline, || async {
        captured.fetch_add(1, Ordering::SeqCst);
        Ok("frame-ok")
    })
    .await
    .expect("macos_cursor_overlay facility_unavailable proves no native cursor exists");

    assert_eq!(result.value, "frame-ok");
    assert!(result.restore_ok);
    assert!(!result.restore_transport_lost);
    assert_eq!(captured.load(Ordering::SeqCst), 1);
    assert_eq!(
        port.recorded(),
        vec![(
            "set_agent_cursor_enabled".to_owned(),
            json!({"session": HOST_CURSOR_SESSION, "enabled": false})
        )],
        "must skip redundant restore when overlay facility is unavailable"
    );
}

#[test]
fn classify_cursor_hide_supports_content_text_json_and_mark_unverified_safety_field() {
    let with_safety = settled(json!({
        "session": HOST_CURSOR_SESSION,
        "enabled": false,
        "safety": {"possibleCommit": false, "writeStatus": "settled"}
    }));
    assert_eq!(
        classify_cursor_hide(&with_safety),
        CursorHideConfirmation::Hidden
    );
    assert!(is_cursor_hide_confirmed(&with_safety));

    let content_json_hidden = json!({
        "status": "settled",
        "result": {
            "isError": false,
            "content": [{
                "type": "text",
                "text": "{\"session\":\"goat-host\",\"enabled\":false}"
            }]
        }
    });
    assert_eq!(
        classify_cursor_hide(&content_json_hidden),
        CursorHideConfirmation::Hidden
    );

    let content_json_unavail = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "content": [{
                "type": "text",
                "text": "{\"status\":\"refused\",\"refusal\":{\"code\":\"facility_unavailable\",\"facility\":\"macos_cursor_overlay\"}}"
            }]
        }
    });
    assert_eq!(
        classify_cursor_hide(&content_json_unavail),
        CursorHideConfirmation::OverlayUnavailable
    );
}

#[tokio::test]
async fn sync_driver_cursor_short_circuits_on_macos_cursor_overlay_unavailable() {
    let refusal = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "status": "refused",
                "refusal": {
                    "code": "facility_unavailable",
                    "facility": "macos_cursor_overlay"
                }
            }
        }
    });
    let port = FakeCursorPort::new(vec![refusal]);
    let config = HostCursorConfig::default();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

    let out = sync_driver_cursor(&port, &config, deadline).await;
    assert!(out.overlay_unavailable);
    assert!(!out.transport_lost);
    assert!(out.settled_for_cache());
    assert_eq!(
        port.recorded().len(),
        1,
        "must short-circuit after theme refusal instead of sending 3 redundant failing RPCs"
    );
}

struct FakeHostCursorTransport {
    outcomes: Mutex<VecDeque<FrameOutcome>>,
    sent_frames: Mutex<Vec<HostCursorFrame>>,
    forgotten: Mutex<Vec<String>>,
}

impl FakeHostCursorTransport {
    fn new(outcomes: Vec<FrameOutcome>) -> Self {
        Self {
            outcomes: Mutex::new(outcomes.into()),
            sent_frames: Mutex::new(Vec::new()),
            forgotten: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl HostCursorTransport for FakeHostCursorTransport {
    async fn send_cursor_frame(&self, frame: &HostCursorFrame) -> FrameOutcome {
        self.sent_frames.lock().unwrap().push(frame.clone());
        self.outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(FrameOutcome::Applied)
    }

    async fn send_cursor_forget(&self, key: &str) -> bool {
        self.forgotten.lock().unwrap().push(key.to_owned());
        true
    }
}

#[tokio::test]
async fn host_cursor_emitter_enforces_monotonic_generations_reconnect_epoch_and_non_finite_rejection()
 {
    let transport = FakeHostCursorTransport::new(vec![
        FrameOutcome::Applied,
        FrameOutcome::NotDelivered,
        FrameOutcome::Applied,
        FrameOutcome::Applied,
    ]);
    let mut emitter = HostCursorEmitter::new();
    assert_eq!(emitter.epoch(), 1);

    // Non-finite coordinates and empty keys are rejected without touching transport.
    for (k, x, y) in [
        ("t1:win:7", f64::NAN, 10.0),
        ("t1:win:7", 10.0, f64::INFINITY),
        ("t1:win:7", f64::NEG_INFINITY, 10.0),
        ("", 10.0, 20.0),
        ("   ", 10.0, 20.0),
    ] {
        assert!(
            emit_host_cursor_frame(&transport, &mut emitter, k, x, y, true, false)
                .await
                .is_none(),
            "invalid frame ({k:?}, {x}, {y}) must be rejected"
        );
    }
    assert!(transport.sent_frames.lock().unwrap().is_empty());

    // First valid frame -> (epoch 1, gen 1) applied -> acked advances.
    let (f1, o1) = emit_host_cursor_frame(
        &transport,
        &mut emitter,
        "t1:win:7",
        100.0,
        200.0,
        true,
        false,
    )
    .await
    .unwrap();
    assert_eq!((f1.epoch, f1.generation, o1), (1, 1, FrameOutcome::Applied));
    assert_eq!(emitter.acked_generation("t1:win:7"), Some((1, 1)));

    // Second frame returns NotDelivered -> acked generation MUST NOT advance.
    let (f2, o2) = emit_host_cursor_frame(
        &transport,
        &mut emitter,
        "t1:win:7",
        120.0,
        220.0,
        true,
        true,
    )
    .await
    .unwrap();
    assert_eq!(
        (f2.epoch, f2.generation, o2),
        (1, 2, FrameOutcome::NotDelivered)
    );
    assert_eq!(
        emitter.acked_generation("t1:win:7"),
        Some((1, 1)),
        "NotDelivered must never advance acked generation"
    );

    // Third frame succeeds -> (epoch 1, gen 3) applied -> acked advances to (1, 3).
    let (f3, o3) = emit_host_cursor_frame(
        &transport,
        &mut emitter,
        "t1:win:7",
        120.0,
        220.0,
        true,
        true,
    )
    .await
    .unwrap();
    assert_eq!((f3.epoch, f3.generation, o3), (1, 3, FrameOutcome::Applied));
    assert_eq!(emitter.acked_generation("t1:win:7"), Some((1, 3)));

    // Reconnect bumps epoch to 2 and restarts per-key generation at 1.
    assert_eq!(emitter.on_reconnect(), 2);
    assert_eq!(emitter.acked_generation("t1:win:7"), None);
    let (f4, o4) = emit_host_cursor_frame(
        &transport,
        &mut emitter,
        "t1:win:7",
        150.0,
        250.0,
        true,
        false,
    )
    .await
    .unwrap();
    assert_eq!((f4.epoch, f4.generation, o4), (2, 1, FrameOutcome::Applied));
    assert_eq!(emitter.acked_generation("t1:win:7"), Some((2, 1)));

    // Forget clears local tracking and emits host_cursor_forget.
    assert!(forget_host_cursor(&transport, &mut emitter, "t1:win:7").await);
    assert_eq!(emitter.acked_generation("t1:win:7"), None);
    assert_eq!(
        *transport.forgotten.lock().unwrap(),
        vec!["t1:win:7".to_owned()]
    );
}

#[test]
fn df704_session_dead_codes_and_generation_scoped_session_labels() {
    assert_eq!(host_cursor_session_for_generation(0), "goat-host");
    assert_eq!(host_cursor_session_for_generation(1), "goat-host-1");
    assert_eq!(host_cursor_session_for_generation(42), "goat-host-42");

    for dead in [
        "session_ended",
        "session_not_started",
        "session_unavailable",
        "SESSION_ENDED",
    ] {
        assert!(
            is_session_dead_code(dead),
            "{dead} must be dead-session code"
        );
        let env = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "status": "refused",
                    "refusal": {"code": dead}
                }
            }
        });
        assert!(is_session_dead_envelope(&env), "{dead} envelope must match");
    }

    // Step 3: protocol errors and security revocations must NEVER be classified as dead sessions.
    for excluded in [
        "session_required",
        "transport_lease_required",
        "session_revoked",
        "pointer_busy",
    ] {
        assert!(
            !is_session_dead_code(excluded),
            "{excluded} must be excluded from SESSION_DEAD_CODES"
        );
        let env = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "status": "refused",
                    "refusal": {"code": excluded}
                }
            }
        });
        assert!(
            !is_session_dead_envelope(&env),
            "{excluded} envelope must NOT match is_session_dead_envelope"
        );
    }

    // Non-error settled envelope must never match even if payload mentions code.
    let ok_env = settled(json!({"code": "session_ended"}));
    assert!(!is_session_dead_envelope(&ok_env));
}

struct UnserializableInput;

impl Serialize for UnserializableInput {
    fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("refuses to serialize"))
    }
}

#[tokio::test]
async fn an_input_that_does_not_serialize_is_not_sent_and_reads_as_not_settled() {
    let port = FakeCursorPort::new(Vec::new());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    let reply = call_serialized(
        &port,
        "unserializable_test_tool",
        &UnserializableInput,
        deadline,
    )
    .await;
    assert!(port.recorded().is_empty(), "nothing reaches the driver");
    assert!(!is_settled_ok(&reply.envelope));
    assert!(!is_driver_connection_lost(&reply.envelope));
    assert_eq!(reply.envelope["error"]["code"], "invalid_arguments");
}

#[test]
fn host_cursor_frame_extended_metadata_projects_cleanly_for_daemon_and_contract() {
    let mut emitter = HostCursorEmitter::new();
    let frame = emitter
        .next_frame("t1:win:7", 140.0, 220.0, true, true)
        .unwrap()
        .with_metadata(
            Some("  GOAT  ".into()),
            Some(HostCursorCue::Click),
            Some(HostCursorTargetBounds {
                x: 100.0,
                y: 200.0,
                width: 80.0,
                height: 36.0,
            }),
            Some(HostCursorTone::Accent),
        );
    assert!(frame.is_valid());
    assert_eq!(frame.label.as_deref(), Some("GOAT"));
    assert_eq!(frame.cue, Some(HostCursorCue::Click));
    assert_eq!(frame.tone, Some(HostCursorTone::Accent));

    // Daemon wire projection stays strictly on the 7 core fields accepted by cua-driver.
    let wire = frame.to_daemon_wire_value();
    let wire_obj = wire.as_object().unwrap();
    assert_eq!(wire_obj.len(), 7);
    assert!(wire_obj.get("label").is_none());
    assert!(wire_obj.get("cue").is_none());
    assert!(wire_obj.get("target_bounds").is_none());
    assert!(wire_obj.get("tone").is_none());

    // Contract projection preserves all optional metadata fields.
    let contract = frame.to_contract();
    assert!(contract.is_valid());
    assert_eq!(contract.label.as_deref(), Some("GOAT"));
    assert_eq!(contract.cue, Some(HostCursorCue::Click));
    assert_eq!(contract.target_bounds, frame.target_bounds);
    assert_eq!(contract.tone, Some(HostCursorTone::Accent));

    // Invalid target bounds fail validation.
    let mut bad = frame;
    bad.target_bounds = Some(HostCursorTargetBounds {
        x: 0.0,
        y: 0.0,
        width: -1.0,
        height: 10.0,
    });
    assert!(!bad.is_valid());
}
