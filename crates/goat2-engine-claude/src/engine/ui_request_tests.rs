//! Focused tests for the fail-closed `ui_request` interactive bridge.

use super::tool_redaction_tests::{drain_events, test_inner_with_events};
use super::*;
use goat2_engine_api::{InteractiveUiEligibility, InteractiveUiPolicy};

struct FixedUiPolicy(InteractiveUiEligibility);

impl InteractiveUiPolicy for FixedUiPolicy {
    fn check_thread(&self, _thread_id: &ThreadId) -> InteractiveUiEligibility {
        self.0
    }
}

fn setup_session(
    policy: Option<InteractiveUiEligibility>,
    timeout: Duration,
    with_turn: bool,
) -> (
    ClaudeSession,
    mpsc::UnboundedReceiver<EngineEvent>,
    mpsc::UnboundedReceiver<Value>,
) {
    let (mut inner, events_rx) = test_inner_with_events("tok-ui-bridge", &["super-secret-value"]);
    inner.options.ui_request_timeout = timeout;
    if let Some(decision) = policy {
        *inner.options.interactive_ui_policy.write().unwrap() =
            Some(Arc::new(FixedUiPolicy(decision)));
    }
    let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<Outgoing>();
    let (frames_tx, frames_rx) = mpsc::unbounded_channel::<Value>();
    *inner.writer.lock().unwrap() = Some(writer_tx);
    tokio::spawn(async move {
        while let Some(out) = writer_rx.recv().await {
            if let Ok(val) = serde_json::from_str::<Value>(&out.line) {
                let _ = frames_tx.send(val);
            }
            if let Some(ack) = out.ack {
                let _ = ack.send(Ok(()));
            }
        }
    });
    if with_turn {
        let mut state = inner.state.lock().unwrap();
        state.turn = Some(Turn::new("turn-ui".into(), None, None, None));
        state.permission_mode = PermissionMode::Default;
    }
    (
        ClaudeSession {
            inner: Arc::new(inner),
        },
        events_rx,
        frames_rx,
    )
}

async fn next_frame(rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("control_response frame arrives")
        .expect("frame channel open")
}

#[tokio::test]
async fn eligible_owner_confirm_and_handoff_bridge_interactively_with_secret_redaction() {
    let (session, mut events_rx, mut writer_rx) = setup_session(
        Some(InteractiveUiEligibility::Allowed),
        Duration::from_secs(30),
        true,
    );

    session.inner.on_control_request(
        "ui-confirm-1",
        &json!({
            "subtype": "ui_request",
            "kind": "confirm",
            "title": "Deploy release",
            "message": "Proceed with token super-secret-value?"
        }),
    );

    assert!(
        writer_rx.try_recv().is_err(),
        "eligible confirm must wait for user answer instead of auto-declining"
    );
    let evs = drain_events(&mut events_rx);
    let opened = evs.iter().find_map(|ev| match ev {
        EngineEvent::RequestOpened {
            key,
            kind,
            summary,
            item,
            ..
        } => Some((key.clone(), kind.clone(), summary.clone(), item.clone())),
        _ => None,
    });
    let (key, kind, summary, item) = opened.expect("RequestOpened for confirm");
    assert_eq!(key, "ui-confirm-1");
    assert_eq!(kind, RequestKind::Approval);
    assert!(
        !summary.contains("super-secret-value"),
        "secret leaked: {summary}"
    );
    let item = item.expect("approval item");
    assert!(matches!(
        item.body,
        TurnItemBody::ApprovalRequest {
            request_kind: goat2_contracts::ProviderRequestKind::Permission,
            ..
        }
    ));

    session
        .answer_request(
            "ui-confirm-1",
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("answer_request accept");
    let frame = next_frame(&mut writer_rx).await;
    assert_eq!(frame["response"]["response"]["action"], "accept");
    assert_eq!(frame["response"]["response"]["confirmed"], true);

    // Handoff with valid HTTPS URL opens as approval; invalid javascript: URL fails closed.
    session.inner.on_control_request(
        "ui-handoff-bad",
        &json!({
            "subtype": "ui_request",
            "kind": "handoff",
            "title": "Open",
            "url": "javascript:alert(1)"
        }),
    );
    let bad_frame = next_frame(&mut writer_rx).await;
    assert_eq!(bad_frame["response"]["response"]["action"], "decline");
    assert_eq!(
        bad_frame["response"]["response"]["error"],
        "ui_request_invalid_url"
    );
    assert!(drain_events(&mut events_rx).is_empty());

    session.inner.on_control_request(
        "ui-handoff-ok",
        &json!({
            "subtype": "ui_request",
            "kind": "handoff",
            "title": "Finish OAuth",
            "message": "Sign in on browser",
            "url": "https://auth.example.com/device"
        }),
    );
    assert!(writer_rx.try_recv().is_err());
    session
        .answer_request(
            "ui-handoff-ok",
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("answer_request decline");
    let dec_frame = next_frame(&mut writer_rx).await;
    assert_eq!(dec_frame["response"]["response"]["action"], "decline");
    assert_eq!(dec_frame["response"]["response"]["confirmed"], false);
}

#[tokio::test]
async fn eligible_owner_select_and_form_encode_answers_and_set_restart_ineligible() {
    let (session, mut events_rx, mut writer_rx) = setup_session(
        Some(InteractiveUiEligibility::Allowed),
        Duration::from_secs(30),
        true,
    );

    session.inner.on_control_request(
        "ui-select-1",
        &json!({
            "subtype": "ui_request",
            "kind": "select",
            "title": "Environment",
            "message": "Choose target",
            "options": ["staging", {"label": "Production", "value": "prod"}]
        }),
    );
    let evs = drain_events(&mut events_rx);
    let opened_item = evs.iter().find_map(|ev| match ev {
        EngineEvent::RequestOpened {
            kind: RequestKind::Question,
            item: Some(item),
            ..
        } => Some(item.clone()),
        _ => None,
    });
    let opened_item = opened_item.expect("Question item");
    match &opened_item.body {
        TurnItemBody::UserInputRequest {
            restart_message_eligible,
            questions,
            ..
        } => {
            assert_eq!(*restart_message_eligible, Some(false));
            assert_eq!(questions.len(), 1);
            assert_eq!(questions[0].options.len(), 2);
        }
        other => panic!("expected UserInputRequest, got {other:?}"),
    }

    let mut answers = serde_json::Map::new();
    answers.insert("value".into(), json!("prod"));
    session
        .answer_request(
            "ui-select-1",
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: None,
                answers: Some(answers),
            },
        )
        .await
        .expect("answer select");
    let frame = next_frame(&mut writer_rx).await;
    assert_eq!(frame["response"]["response"]["action"], "accept");
    assert_eq!(frame["response"]["response"]["value"], "prod");

    // Form kind strips control chars and caps option count at 20.
    let big_enum: Vec<Value> = (0..30).map(|i| json!(format!("opt-{i}\x07"))).collect();
    session.inner.on_control_request(
        "ui-form-1",
        &json!({
            "subtype": "ui_request",
            "kind": "form",
            "title": "Form\x00Title",
            "requested_schema": {
                "type": "object",
                "properties": {
                    "choice": {
                        "type": "string",
                        "title": "Choice\x07",
                        "enum": big_enum
                    }
                }
            }
        }),
    );
    let form_evs = drain_events(&mut events_rx);
    let form_item = form_evs
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::RequestOpened {
                key,
                item: Some(item),
                ..
            } if key == "ui-form-1" => Some(item.clone()),
            _ => None,
        })
        .expect("form RequestOpened");
    match &form_item.body {
        TurnItemBody::UserInputRequest { questions, .. } => {
            assert_eq!(questions.len(), 1);
            assert_eq!(questions[0].header, "Choice");
            assert_eq!(questions[0].options.len(), 20);
            assert_eq!(questions[0].options[0].label, "opt-0");
        }
        other => panic!("expected UserInputRequest, got {other:?}"),
    }
}

#[tokio::test]
async fn ineligible_restricted_headless_non_owner_and_strict_mcp_fail_closed() {
    let cases = [
        (None, "headless"),
        (Some(InteractiveUiEligibility::Headless), "headless"),
        (
            Some(InteractiveUiEligibility::NonOwnerThread),
            "non_owner_thread",
        ),
        (
            Some(InteractiveUiEligibility::RestrictedOrExternal),
            "restricted_or_external",
        ),
        (
            Some(InteractiveUiEligibility::UnknownThread),
            "unknown_thread",
        ),
    ];
    for (policy, expected_reason) in cases {
        let (session, mut events_rx, mut writer_rx) =
            setup_session(policy, Duration::from_secs(30), true);
        session.inner.on_control_request(
            "ui-denied",
            &json!({
                "subtype": "ui_request",
                "kind": "confirm",
                "title": "Should never pop"
            }),
        );
        let frame = next_frame(&mut writer_rx).await;
        assert_eq!(frame["response"]["response"]["action"], "decline");
        assert_eq!(
            frame["response"]["response"]["error"],
            "ui_request_ineligible"
        );
        assert_eq!(frame["response"]["response"]["reason"], expected_reason);
        assert!(
            drain_events(&mut events_rx).is_empty(),
            "ineligible session must never emit RequestOpened"
        );
    }

    // Strict MCP sandbox must also fail closed even if policy says Allowed.
    let (mut inner, mut events_rx) = test_inner_with_events("tok-strict", &[]);
    inner.strict_mcp_only_tools = Some(vec!["memory_read".into()]);
    *inner.options.interactive_ui_policy.write().unwrap() =
        Some(Arc::new(FixedUiPolicy(InteractiveUiEligibility::Allowed)));
    let (writer_tx, mut writer_rx) = mpsc::unbounded_channel();
    *inner.writer.lock().unwrap() = Some(writer_tx);
    inner.state.lock().unwrap().turn = Some(Turn::new("turn-strict".into(), None, None, None));
    let inner = Arc::new(inner);
    inner.on_control_request(
        "ui-strict",
        &json!({ "subtype": "ui_request", "kind": "confirm", "title": "Blocked" }),
    );
    let frame: Value = serde_json::from_str(&writer_rx.try_recv().unwrap().line).unwrap();
    assert_eq!(frame["response"]["response"]["action"], "decline");
    assert_eq!(
        frame["response"]["response"]["error"],
        "ui_request_restricted"
    );
    assert!(drain_events(&mut events_rx).is_empty());
}

#[tokio::test]
async fn ui_request_times_out_cleanly_and_enforces_pending_cap_and_unknown_kind_rejection() {
    let (session, mut events_rx, mut writer_rx) = setup_session(
        Some(InteractiveUiEligibility::Allowed),
        Duration::from_millis(25),
        true,
    );

    // Unknown kind rejected fail-closed immediately.
    session.inner.on_control_request(
        "ui-unknown",
        &json!({ "subtype": "ui_request", "kind": "arbitrary_widget", "title": "Nope" }),
    );
    let frame = next_frame(&mut writer_rx).await;
    assert_eq!(frame["response"]["response"]["action"], "decline");
    assert_eq!(
        frame["response"]["response"]["error"],
        "ui_request_unsupported_kind"
    );

    // Bounded timeout expires and closes the open request + replies typed decline.
    session.inner.on_control_request(
        "ui-timeout-1",
        &json!({ "subtype": "ui_request", "kind": "confirm", "title": "Will expire" }),
    );
    let frame = next_frame(&mut writer_rx).await;
    assert_eq!(frame["response"]["request_id"], "ui-timeout-1");
    assert_eq!(frame["response"]["response"]["action"], "decline");
    assert_eq!(frame["response"]["response"]["error"], "ui_request_timeout");
    assert_eq!(frame["response"]["response"]["reason"], "timeout");
    assert!(session.inner.state.lock().unwrap().pending.is_empty());
    let evs = drain_events(&mut events_rx);
    assert!(evs.iter().any(|ev| matches!(
        ev,
        EngineEvent::RequestClosed { key } if key == "ui-timeout-1"
    )));

    // Pending cap (8) rejects the 9th concurrent request fail-closed.
    let (cap_session, _cap_evs, mut cap_writer) = setup_session(
        Some(InteractiveUiEligibility::Allowed),
        Duration::from_secs(60),
        true,
    );
    for idx in 0..ui_request::MAX_PENDING_UI_REQUESTS {
        cap_session.inner.on_control_request(
            &format!("ui-cap-{idx}"),
            &json!({ "subtype": "ui_request", "kind": "confirm", "title": format!("Item {idx}") }),
        );
    }
    assert!(cap_writer.try_recv().is_err());
    cap_session.inner.on_control_request(
        "ui-cap-overflow",
        &json!({ "subtype": "ui_request", "kind": "confirm", "title": "Overflow" }),
    );
    let overflow = next_frame(&mut cap_writer).await;
    assert_eq!(overflow["response"]["response"]["action"], "decline");
    assert_eq!(
        overflow["response"]["response"]["error"],
        "ui_request_limit_exceeded"
    );
}
