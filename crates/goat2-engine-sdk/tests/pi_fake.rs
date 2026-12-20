//! Pi RPC integration tests. The fake binary uses only local stdio and dummy credentials.
use goat2_contracts::{
    ChatAttachment, ChatAttachmentType, ContentStreamKind, EngineConfig, EngineDriver, EngineRef,
    InputId, ModelSelection, ProviderInstanceId, ProviderOptionSelection,
    ProviderOptionSelectionValue, RequestKind, RequestOutcome, RuntimeMode, ThreadId, TurnItemBody,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, LaunchSpec, McpEndpoint, RequestAnswer,
    SessionSpec, SteerResult, SteerStatus, TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_sdk::pi::{PiFactory, PiProfile};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::from("pi"),
        model: "fake/fake-model".into(),
        options: None,
    }
}
fn factory(profile: PiProfile) -> PiFactory {
    PiFactory::new(profile)
        .with_cache_dir(std::env::temp_dir().join(format!("goat2-pi-fake-{}", std::process::id())))
}
fn settings() -> TurnSettings {
    TurnSettings::new(model(), RuntimeMode::FullAccess)
}
fn spec(id: &str) -> SessionSpec {
    SessionSpec {
        instance: Some(goat2_engine_api::ProviderTarget {
            instance_id: "pi".into(),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
                args: vec![],
                env: Default::default(),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            ThreadId::from(id),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from("pi"),
                model_selection: model(),
                runtime_mode: RuntimeMode::FullAccess,
                cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "test-token".into(),
            },
        )
    }
}
/// The launch settings of a spec built by [spec] (always present there).
fn launch_mut(spec: &mut SessionSpec) -> &mut LaunchSpec {
    spec.instance
        .as_mut()
        .and_then(|target| target.launch.as_mut())
        .expect("spec() sets launch settings")
}

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::classify_input(&EngineDriver::Pi, text, false),
        input_id: InputId::from("input"),
        text: text.into(),
        attachments: vec![],
    }]
}

async fn check_steer_settlement(message: &str, interrupt: bool, completed: bool) {
    let mut h = start("pi-steer-settlement").await;
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    let mut inputs = input(message);
    inputs[0].input_id = InputId::from("steer-1");
    let mut second = input("second").remove(0);
    second.input_id = InputId::from("steer-2");
    // A single input for fake command selection; interrupt case verifies multiple IDs.
    if interrupt {
        inputs.push(second);
    }
    assert_eq!(h.session.steer(&turn, inputs).await, SteerResult::Accepted);
    if interrupt {
        h.session.interrupt(&turn).await.unwrap();
    }
    let events = finished(&mut h).await;
    let ids = if interrupt {
        vec![InputId::from("steer-1"), InputId::from("steer-2")]
    } else {
        vec![InputId::from("steer-1")]
    };
    assert!(events.iter().any(|event| matches!(event, EngineEvent::SteerUpdated { turn_id, input_ids, status } if turn_id == &turn && input_ids == &ids && if completed { matches!(status, SteerStatus::Completed) } else { matches!(status, SteerStatus::Cancelled { .. }) })), "{events:?}");
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished { .. })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn steer_read_is_completed_before_finish() {
    check_steer_settlement("read-steer", false, true).await;
}
#[tokio::test]
async fn steer_unread_is_cancelled_before_interrupt_finish() {
    check_steer_settlement("queued", true, false).await;
}
#[tokio::test]
async fn steer_unread_is_cancelled_before_normal_finish() {
    check_steer_settlement("finish-unread", false, false).await;
}

#[tokio::test]
async fn compact_start_and_steer_use_rpc_and_complete() {
    let mut h = start("pi-compact").await;
    for (command, summary) in [
        ("/compact", "none"),
        (" /compact  keep decisions  ", "keep decisions"),
        ("/compact ack-first", "ack-first"),
    ] {
        accepted(h.session.start_turn(input(command), &settings()).await);
        let events = finished(&mut h).await;
        assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::Compaction { summary: Some(value), .. } if value == summary))));
        assert!(matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            })
        ));
    }
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    assert_eq!(
        h.session.steer(&turn, input("/compact steer notes")).await,
        SteerResult::Accepted
    );
    let events = finished(&mut h).await;
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::Compaction { summary: Some(value), .. } if value == "steer notes"))));
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn compact_rejection_and_interrupt_are_visible() {
    let mut h = start("pi-compact-negative").await;
    accepted(
        h.session
            .start_turn(input("/compact reject"), &settings())
            .await,
    );
    // Pi's own error text is never passed on; the reason is fixed.
    let events = finished(&mut h).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason }, .. }) if reason == "Pi compact failed."),
        "{events:?}"
    );
    assert!(!format!("{events:?}").contains("compact rejected"));
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    // A compact steer is accepted once written; Pi's later rejection settles it Cancelled.
    assert_eq!(
        h.session.steer(&turn, input("/compact reject")).await,
        SteerResult::Accepted
    );
    let mut seen = Vec::new();
    loop {
        let event = next(&mut h).await;
        assert!(
            !matches!(
                event,
                EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
            ),
            "{event:?}"
        );
        let cancelled = matches!(&event, EngineEvent::SteerUpdated { input_ids, status: SteerStatus::Cancelled { .. }, .. } if input_ids == &vec![InputId::from("input")]);
        seen.push(event);
        if cancelled {
            break;
        }
    }
    assert!(!format!("{seen:?}").contains("compact rejected"));
    h.session.interrupt(&turn).await.unwrap();
    assert!(matches!(
        finished(&mut h).await.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    h.session.shutdown().await;

    let mut h = start("pi-compact-interrupt").await;
    let turn = accepted(
        h.session
            .start_turn(input("/compact wait"), &settings())
            .await,
    );
    h.session.interrupt(&turn).await.unwrap();
    assert!(matches!(
        finished(&mut h).await.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn interrupt_compact_steer_while_ack_pending() {
    let mut h = start("pi-compact-steer-interrupt").await;
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    {
        let session = &h.session;
        // Pi took the compact at compaction_start, before its dialog opened.
        assert_eq!(
            session.steer(&turn, input("/compact wait")).await,
            SteerResult::Accepted
        );
        loop {
            match h.events.recv().await.unwrap() {
                EngineEvent::RequestOpened { key, .. } => {
                    assert_eq!(key, "compact-wait");
                    break;
                }
                EngineEvent::TurnFinished { .. } => panic!("settled before interrupt"),
                _ => {}
            }
        }
        session.interrupt(&turn).await.unwrap();
    }
    assert!(matches!(
        finished(&mut h).await.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn compact_waits_for_ack_after_settlement_and_dialog() {
    let mut h = start("pi-compact-late").await;
    accepted(
        h.session
            .start_turn(input("/compact late"), &settings())
            .await,
    );
    assert_eq!(opened(&mut h).await, "compact-ack");
    assert!(h.events.try_recv().is_err());
    reply(&h, "compact-ack", "ok").await.unwrap();
    assert!(matches!(
        finished(&mut h).await.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));

    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    {
        let session = &h.session;
        // Pi took the compact at compaction_start; the turn still waits for the compact reply.
        assert_eq!(
            session.steer(&turn, input("/compact late")).await,
            SteerResult::Accepted
        );
        loop {
            match h.events.recv().await.unwrap() {
                EngineEvent::RequestOpened { key, .. } => {
                    assert_eq!(key, "compact-ack");
                    break;
                }
                EngineEvent::TurnFinished { .. } => panic!("settled before compact ACK"),
                _ => {}
            }
        }
        session
            .answer_request(
                "compact-ack",
                RequestAnswer {
                    outcome: RequestOutcome::Answered,
                    text: Some("ok".into()),
                    answers: None,
                },
            )
            .await
            .unwrap();
    }
    assert!(matches!(
        finished(&mut h).await.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn changed_session_file_exits_before_settlement() {
    let mut h = start("pi-session-drift").await;
    accepted(
        h.session
            .start_turn(input("change-session"), &settings())
            .await,
    );
    assert!(
        matches!(finished(&mut h).await.last(), Some(EngineEvent::Exited { reason }) if reason.contains("session file"))
    );
    h.session.shutdown().await;
}
async fn start(id: &str) -> EngineHandle {
    factory(PiProfile::Pi)
        .start(spec(id))
        .await
        .expect("fake starts")
}

async fn assert_stream_kind(kind: ContentStreamKind, expected: &[&str]) {
    let mut h = start("pi-stream-kinds").await;
    let turn = accepted(
        h.session
            .start_turn(input("stream-kinds"), &settings())
            .await,
    );
    let events = finished(&mut h).await;
    let deltas: Vec<_> = events
        .iter()
        .enumerate()
        .filter_map(|(i, e)| match e {
            EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            } if *stream_kind == kind => {
                assert_eq!(turn_id, &turn);
                Some((i, item_id, text.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas.iter().map(|(_, _, text)| *text).collect::<Vec<_>>(),
        expected,
        "{events:?}"
    );
    let id = deltas[0].1;
    assert!(deltas.iter().all(|(_, other, _)| *other == id));
    assert!(events.iter().enumerate().any(|(i, e)| i > deltas.last().unwrap().0 && matches!(e, EngineEvent::ItemCompleted { turn_id, item, .. } if turn_id == &turn && &item.id == id)), "{events:?}");
    h.session.shutdown().await;
}

#[tokio::test]
async fn thinking_deltas_complete_on_same_item() {
    assert_stream_kind(ContentStreamKind::ReasoningText, &["think ", "more"]).await;
}

#[tokio::test]
async fn command_output_deltas_complete_on_same_item() {
    assert_stream_kind(ContentStreamKind::CommandOutput, &["hé", "llo", "x"]).await;
}

#[tokio::test]
async fn usage_is_emitted_before_turn_finished() {
    let mut h = start("pi-usage").await;
    let turn = accepted(h.session.start_turn(input("usage"), &settings()).await);
    let events = finished(&mut h).await;
    assert_eq!(events.iter().filter(|event| matches!(event, EngineEvent::TokenUsage { turn_id: Some(id), usage } if id == &turn && usage.used_tokens == 80 && usage.max_tokens == Some(1000) && usage.input_tokens == Some(65) && usage.cached_input_tokens == Some(10) && usage.output_tokens == Some(15))).count(), 1, "{events:?}");
    assert!(events.iter().any(|event| matches!(event, EngineEvent::TokenUsage { turn_id: Some(id), usage } if id == &turn && usage.used_tokens == 90 && usage.max_tokens == Some(1000) && usage.input_tokens == Some(65) && usage.cached_input_tokens == Some(10) && usage.output_tokens == Some(15) && usage.cost.is_none())), "{events:?}");
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished { .. })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn malformed_usage_does_not_fail_turn() {
    let mut h = start("pi-bad-usage").await;
    accepted(h.session.start_turn(input("bad-usage"), &settings()).await);
    let events = finished(&mut h).await;
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, EngineEvent::TokenUsage { .. }))
    );
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    h.session.shutdown().await;
}
async fn next(h: &mut EngineHandle) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(5), h.events.recv())
        .await
        .expect("event timeout")
        .expect("event stream closed")
}
async fn finished(h: &mut EngineHandle) -> Vec<EngineEvent> {
    let mut events = vec![];
    loop {
        let event = next(h).await;
        let done = matches!(
            event,
            EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
        );
        events.push(event);
        if done {
            return events;
        }
    }
}
fn accepted(result: TurnStartResult) -> String {
    match result {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("turn not accepted: {other:?}"),
    }
}
fn text(events: &[EngineEvent]) -> String {
    events
        .iter()
        .find_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        })
        .expect("assistant item")
}

fn attachment(id: &str, kind: ChatAttachmentType, mime: &str) -> ChatAttachment {
    ChatAttachment {
        kind,
        id: id.into(),
        name: format!("{id}.dat"),
        mime_type: mime.into(),
        size_bytes: 4,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    }
}

#[tokio::test]
async fn structured_compact_is_a_prompt_with_context_and_image() {
    let path = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".cache/goat2/scratch/pc_1535/pi-structured.png");
    tokio::fs::create_dir_all(path.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(&path, [0, 1, 2, 255]).await.unwrap();
    let resolved = path.clone();
    let mut h = factory(PiProfile::Pi)
        .with_attachment_resolver(Arc::new(move |_, _| Some(resolved.clone())))
        .start(spec("pi-structured-compact"))
        .await
        .unwrap();
    let mut inputs = input("/compact\n\n<context>chosen tab</context>");
    inputs[0].kind = goat2_engine_api::classify_input(&EngineDriver::Pi, "/compact", true);
    inputs[0]
        .attachments
        .push(attachment("image", ChatAttachmentType::Image, "image/png"));
    accepted(h.session.start_turn(inputs, &settings()).await);
    let payload: serde_json::Value = serde_json::from_str(&text(&finished(&mut h).await)).unwrap();
    assert!(
        payload["message"]
            .as_str()
            .unwrap()
            .contains("/compact\n\n<context>chosen tab</context>")
    );
    assert_eq!(
        payload["images"],
        serde_json::json!([{"type":"image","data":"AAEC/w==","mimeType":"image/png"}])
    );
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    let mut steer = input("/compact\n\n<context>chosen tab</context>");
    steer[0].kind = goat2_engine_api::classify_input(&EngineDriver::Pi, "/compact", true);
    steer[0]
        .attachments
        .push(attachment("image", ChatAttachmentType::Image, "image/png"));
    assert_eq!(h.session.steer(&turn, steer).await, SteerResult::Accepted);
    h.session.shutdown().await;
}

#[tokio::test]
async fn omo_compact_classification_preserves_native_and_structured_inputs() {
    let path = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".cache/goat2/scratch/pc_1535/omo-structured.png");
    tokio::fs::create_dir_all(path.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(&path, [0, 1, 2, 255]).await.unwrap();
    let resolved = path.clone();
    let mut h = factory(PiProfile::Omo)
        .with_attachment_resolver(Arc::new(move |_, _| Some(resolved.clone())))
        .start(spec("omo-structured-compact"))
        .await
        .unwrap();
    let mut compact = input(" /compact keep decisions ");
    compact[0].kind =
        goat2_engine_api::classify_input(&EngineDriver::Omo, " /compact keep decisions ", false);
    accepted(h.session.start_turn(compact, &settings()).await);
    let events = finished(&mut h).await;
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::Compaction { summary: Some(value), .. } if value == "keep decisions"))));
    let mut structured = input("/compact\n\n<context>chosen tab</context>");
    structured[0].kind = goat2_engine_api::classify_input(&EngineDriver::Omo, "/compact", true);
    structured[0]
        .attachments
        .push(attachment("image", ChatAttachmentType::Image, "image/png"));
    accepted(h.session.start_turn(structured, &settings()).await);
    let payload: serde_json::Value = serde_json::from_str(&text(&finished(&mut h).await)).unwrap();
    assert!(
        payload["message"]
            .as_str()
            .unwrap()
            .contains("/compact\n\n<context>chosen tab</context>")
    );
    assert_eq!(
        payload["images"],
        serde_json::json!([{"type":"image","data":"AAEC/w==","mimeType":"image/png"}])
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn attachments_round_trip_prompt_and_steer() {
    let path = std::env::temp_dir().join(format!("goat2-pi-attachment-{}", std::process::id()));
    tokio::fs::write(&path, [0, 1, 2, 255]).await.unwrap();
    let resolved = path.clone();
    let resolver = Arc::new(move |thread: &ThreadId, a: &ChatAttachment| {
        assert_eq!(thread, &ThreadId::from("pi-attachments"));
        match a.id.as_str() {
            "image" => Some(resolved.file_name().unwrap().into()),
            "file" => Some(resolved.clone()),
            _ => None,
        }
    });
    let mut h = factory(PiProfile::Pi)
        .with_attachment_resolver(resolver)
        .start(spec("pi-attachments"))
        .await
        .unwrap();
    let mut inputs = input("inspect-attachments");
    inputs[0].attachments = vec![
        attachment("image", ChatAttachmentType::Image, "image/png"),
        attachment("file", ChatAttachmentType::File, "text/plain"),
        attachment("missing", ChatAttachmentType::File, "text/plain"),
    ];
    accepted(h.session.start_turn(inputs, &settings()).await);
    let payload: serde_json::Value = serde_json::from_str(&text(&finished(&mut h).await)).unwrap();
    assert_eq!(
        payload["images"],
        serde_json::json!([{"type":"image","data":"AAEC/w==","mimeType":"image/png"}])
    );
    let message = payload["message"].as_str().unwrap();
    assert!(message.contains(&format!(
        "[Attached image \"image.dat\" is saved at: {}]",
        path.display()
    )));
    assert!(message.contains(&format!(
        "[Attached file \"file.dat\" is saved at: {}]",
        path.display()
    )));
    assert!(message.contains("[Attached file \"missing.dat\" is unavailable: could not resolve a saved path for attachment 'missing'.]"));
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    let mut steer = input("inspect-steer");
    steer[0]
        .attachments
        .push(attachment("image", ChatAttachmentType::Image, "image/png"));
    assert!(matches!(
        h.session.steer(&turn, steer).await,
        SteerResult::Accepted
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn empty_resolved_path_is_unavailable() {
    let mut h = factory(PiProfile::Pi)
        .with_attachment_resolver(Arc::new(|_, _| Some(std::path::PathBuf::new())))
        .start(spec("pi-empty-attachment"))
        .await
        .unwrap();
    let mut inputs = input("inspect-attachments");
    inputs[0]
        .attachments
        .push(attachment("empty", ChatAttachmentType::Image, "image/png"));
    accepted(h.session.start_turn(inputs, &settings()).await);
    let payload: serde_json::Value = serde_json::from_str(&text(&finished(&mut h).await)).unwrap();
    assert_eq!(payload["images"], serde_json::json!([]));
    assert!(
        payload["message"]
            .as_str()
            .unwrap()
            .contains("[Attached image \"empty.dat\" is unavailable:")
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn unreadable_image_is_declined() {
    let path = std::env::temp_dir()
        .join(format!("goat2-pi-nonexistent-{}", std::process::id()))
        .join("image.png");
    let h = factory(PiProfile::Pi)
        .with_attachment_resolver(Arc::new(move |_, _| Some(path.clone())))
        .start(spec("pi-unreadable"))
        .await
        .unwrap();
    let mut inputs = input("hello");
    inputs[0]
        .attachments
        .push(attachment("image", ChatAttachmentType::Image, "image/png"));
    assert!(
        matches!(h.session.start_turn(inputs.clone(), &settings()).await, TurnStartResult::Declined { reason } if reason.contains("Unable to read attachment"))
    );
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    assert!(
        matches!(h.session.steer(&turn, inputs).await, SteerResult::Declined { reason } if reason.contains("Unable to read attachment"))
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn plain_turn_streams_and_finishes() {
    let mut h = start("pi-plain").await;
    accepted(h.session.start_turn(input("hello"), &settings()).await);
    let events = finished(&mut h).await;
    assert_eq!(text(&events), "echo: hello");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::TextDelta { text, .. } if text == "echo: hello"))
    );
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn tool_call_is_completed() {
    let mut h = start("pi-tool").await;
    accepted(h.session.start_turn(input("tool"), &settings()).await);
    let events = finished(&mut h).await;
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(item.body, TurnItemBody::DynamicTool { .. }))));
    assert_eq!(text(&events), "tool complete");
    h.session.shutdown().await;
}

async fn dialog(prompt: &str, expected: RequestKind, answer: RequestAnswer, result: &str) {
    let mut h = start(prompt).await;
    accepted(h.session.start_turn(input(prompt), &settings()).await);
    let key = loop {
        if let EngineEvent::RequestOpened { key, kind, .. } = next(&mut h).await {
            assert_eq!(kind, expected);
            break key;
        }
    };
    h.session
        .answer_request(&key, answer)
        .await
        .expect("answer");
    assert_eq!(text(&finished(&mut h).await), result);
    h.session.shutdown().await;
}
#[tokio::test]
async fn question_and_approval_round_trip() {
    dialog(
        "question",
        RequestKind::Question,
        RequestAnswer {
            outcome: RequestOutcome::Answered,
            text: Some("blue".into()),
            answers: None,
        },
        "answer: blue",
    )
    .await;
    dialog(
        "approval",
        RequestKind::Approval,
        RequestAnswer {
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
        },
        "answer: true",
    )
    .await;
}

#[tokio::test]
async fn expired_dialog_sends_cancel_and_rejects_late_answer() {
    let mut h = start("pi-expiry").await;
    accepted(
        h.session
            .start_turn(input("approval-expire"), &settings())
            .await,
    );
    let events = finished(&mut h).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestClosed { key } if key == "dialog-1"))
    );
    assert_eq!(text(&events), "answer: cancelled");
    assert!(
        h.session
            .answer_request(
                "dialog-1",
                RequestAnswer {
                    outcome: RequestOutcome::Accept,
                    text: None,
                    answers: None
                }
            )
            .await
            .is_err()
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn structured_numeric_answer_uses_custom_followup() {
    let mut h = start("pi-structured").await;
    accepted(h.session.start_turn(input("structured"), &settings()).await);
    let key = loop {
        if let EngineEvent::RequestOpened {
            key,
            item: Some(item),
            ..
        } = next(&mut h).await
        {
            let TurnItemBody::UserInputRequest {
                questions,
                restart_message_eligible,
                ..
            } = &item.body
            else {
                panic!("expected question")
            };
            assert_eq!(*restart_message_eligible, Some(true));
            assert_eq!(questions[0].header, "H");
            assert_eq!(questions[0].options[0].label, "A");
            break key;
        }
    };
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("42".into()),
                answers: None,
            },
        )
        .await
        .unwrap();
    let events = finished(&mut h).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestOpened { key, .. } if key == "custom-1"))
    );
    assert_eq!(text(&events), "custom: 42");
    h.session.shutdown().await;
}

async fn opened(h: &mut EngineHandle) -> String {
    loop {
        match next(h).await {
            EngineEvent::RequestOpened { key, .. } => return key,
            EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. } => {
                panic!("turn ended before request")
            }
            _ => {}
        }
    }
}

async fn reply(
    h: &EngineHandle,
    key: &str,
    value: &str,
) -> Result<(), goat2_engine_api::EngineError> {
    h.session
        .answer_request(
            key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some(value.into()),
                answers: None,
            },
        )
        .await
}

#[tokio::test]
async fn identical_parallel_custom_answers_are_fifo_and_capacity_is_retryable() {
    let mut h = start("pi-custom-batch").await;
    accepted(
        h.session
            .start_turn(input("structured-batch"), &settings())
            .await,
    );
    for n in 0..9 {
        assert_eq!(opened(&mut h).await, format!("select-{n}"));
    }
    assert_eq!(opened(&mut h).await, "release");
    for n in 0..8 {
        reply(&h, &format!("select-{n}"), &format!("value-{n}"))
            .await
            .unwrap();
    }
    assert!(reply(&h, "select-8", "value-8").await.is_err());
    reply(&h, "release", "go").await.unwrap();
    for key in ["other-placeholder", "other-method", "missing-placeholder"] {
        assert_eq!(opened(&mut h).await, key);
        reply(&h, key, "unrelated").await.unwrap();
    }
    assert_eq!(opened(&mut h).await, "checkpoint");
    reply(&h, "select-8", "value-8")
        .await
        .expect("request remains open after capacity error");
    reply(&h, "checkpoint", "go").await.unwrap();
    let events = finished(&mut h).await;
    assert!(!events.iter().any(
        |e| matches!(e, EngineEvent::RequestOpened { key, .. } if key.starts_with("follow-"))
    ));
    assert_eq!(
        text(&events),
        "batch: value-0,value-1,value-2,value-3,value-4,value-5,value-6,value-7,value-8"
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn ordinary_approval_and_decline_are_not_cached_and_cache_is_session_local() {
    let mut h = start("pi-approval-ordinary").await;
    for outcome in [
        RequestOutcome::Accept,
        RequestOutcome::Decline,
        RequestOutcome::AcceptForSession,
    ] {
        accepted(h.session.start_turn(input("approval"), &settings()).await);
        let key = opened(&mut h).await;
        h.session
            .answer_request(
                &key,
                RequestAnswer {
                    outcome,
                    text: None,
                    answers: None,
                },
            )
            .await
            .unwrap();
        finished(&mut h).await;
    }
    let mut other = start("pi-approval-other-session").await;
    accepted(
        other
            .session
            .start_turn(input("approval"), &settings())
            .await,
    );
    let key = opened(&mut other).await;
    other
        .session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(text(&finished(&mut other).await), "answer: false");
    other.session.shutdown().await;
    h.session.shutdown().await;
}

#[tokio::test]
async fn approval_for_session_is_reused() {
    let mut h = start("pi-approval-cache").await;
    accepted(h.session.start_turn(input("approval"), &settings()).await);
    let key = loop {
        if let EngineEvent::RequestOpened { key, .. } = next(&mut h).await {
            break key;
        }
    };
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::AcceptForSession,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(text(&finished(&mut h).await), "answer: true");
    accepted(h.session.start_turn(input("approval"), &settings()).await);
    let events = finished(&mut h).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestOpened { .. }))
    );
    assert_eq!(text(&events), "answer: true");
    h.session.shutdown().await;
}

#[tokio::test]
async fn factory_for_driver_starts_both_profiles() {
    for driver in [EngineDriver::Pi, EngineDriver::Omo] {
        let factory = PiFactory::for_driver(driver).unwrap();
        let mut h = factory.start(spec("pi-driver-factory")).await.unwrap();
        accepted(h.session.start_turn(input("hello"), &settings()).await);
        assert_eq!(text(&finished(&mut h).await), "echo: hello");
        h.session.shutdown().await;
    }
    assert!(PiFactory::for_driver(EngineDriver::Codex).is_none());
}

#[tokio::test]
async fn steer_and_abort() {
    let mut h = start("pi-abort").await;
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    assert_eq!(
        h.session.steer(&turn, input("more")).await,
        SteerResult::Accepted
    );
    assert!(matches!(
        h.session.steer(&turn, input("decline-steer")).await,
        SteerResult::Declined { .. }
    ));
    assert!(matches!(
        h.session.steer("wrong", input("other")).await,
        SteerResult::Declined { .. }
    ));
    h.session.interrupt(&turn).await.expect("abort");
    assert!(matches!(
        finished(&mut h).await.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn steer_returns_unknown_when_process_dies_before_ack() {
    let mut h = start("pi-steer-crash").await;
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    let steer = h.session.steer(&turn, input("crash-steer"));
    tokio::pin!(steer);
    let result = tokio::select! {
        result = &mut steer => result,
        event = h.events.recv() => {
            assert!(matches!(event, Some(EngineEvent::Exited { .. })));
            std::future::poll_fn(|cx| match steer.as_mut().poll(cx) {
                std::task::Poll::Ready(result) => std::task::Poll::Ready(result),
                std::task::Poll::Pending => panic!("steer remained pending after EOF"),
            }).await
        }
    };
    assert!(matches!(result, SteerResult::Unknown { .. }));
}

#[tokio::test]
async fn resume_uses_persisted_session_path() {
    let mut s = spec("pi-resume");
    s.resume = Some(EngineRef {
        driver: EngineDriver::Pi,
        id: "/tmp/fake-resume.jsonl".into(),
    });
    let mut h = factory(PiProfile::Pi).start(s).await.expect("resume");
    assert_eq!(h.engine_ref.id, "/tmp/fake-resume.jsonl");
    accepted(h.session.start_turn(input("hello"), &settings()).await);
    assert_eq!(text(&finished(&mut h).await), "echo: hello");
    h.session.shutdown().await;
}

#[tokio::test]
async fn reserved_args_rejected_and_mcp_extension_materialized() {
    for arg in ["--mode", "--session=bad", "--no-session"] {
        let mut s = spec("pi-reserved");
        launch_mut(&mut s).args.push(arg.into());
        assert!(
            factory(PiProfile::Pi).start(s).await.is_err(),
            "accepted {arg}"
        );
    }
    let mut config = spec("pi-mcp");
    launch_mut(&mut config)
        .env
        .insert("GOAT_MCP_URL".into(), "http://wrong.invalid".into());
    launch_mut(&mut config)
        .env
        .insert("GOAT_MCP_BEARER_TOKEN".into(), "wrong".into());
    let mut h = factory(PiProfile::Pi)
        .start(config)
        .await
        .expect("fake starts");
    accepted(
        h.session
            .start_turn(input("inspect-launch"), &settings())
            .await,
    );
    assert_eq!(text(&finished(&mut h).await), "launch-ok");
    h.session.shutdown().await;
}

#[tokio::test]
async fn crash_is_isolated() {
    let mut dead = start("pi-crash").await;
    let mut live = start("pi-live").await;
    let _ = dead.session.start_turn(input("crash"), &settings()).await;
    assert!(matches!(
        finished(&mut dead).await.last(),
        Some(EngineEvent::Exited { .. })
    ));
    accepted(live.session.start_turn(input("alive"), &settings()).await);
    assert_eq!(text(&finished(&mut live).await), "echo: alive");
    dead.session.shutdown().await;
    live.session.shutdown().await;
}

#[test]
fn fake_version_probe() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_goat2-fake-pi"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "0.0.0-fake"
    );
}

#[tokio::test]
async fn omo_profile_supplies_its_rpc_environment() {
    let mut config = spec("omo-env");
    launch_mut(&mut config)
        .env
        .insert("SENPI_RPC_HOST_IDLE_EXIT_MS".into(), "999".into());
    launch_mut(&mut config)
        .env
        .insert("SENPI_RPC_HOST_EMPTY_EXIT_MS".into(), "999".into());
    let mut h = factory(PiProfile::Omo)
        .start(config)
        .await
        .expect("omo starts");
    accepted(
        h.session
            .start_turn(input("inspect-omo"), &settings())
            .await,
    );
    assert_eq!(text(&finished(&mut h).await), "omo-ok");
    h.session.shutdown().await;
}

#[tokio::test]
async fn factory_probe_uses_fake_binary() {
    let factory = PiFactory::new(PiProfile::Pi).with_binary(env!("CARGO_BIN_EXE_goat2-fake-pi"));
    let probe = factory.probe().await.expect("probe");
    assert!(probe.installed);
    assert_eq!(probe.slash_commands.unwrap()[0].name, "compact");
    assert_eq!(probe.version.as_deref(), Some("0.0.0-fake"));
    assert!(!probe.models.is_empty());
}

/// probe_instance uses the instance's own binary: a factory whose default binary is missing still
/// reports the instance's install.
#[tokio::test]
async fn probe_instance_uses_the_instance_binary() {
    let factory = PiFactory::new(PiProfile::Pi).with_binary("/nonexistent/goat2-test/pi");
    assert!(!factory.probe().await.expect("probe").installed);
    let instance = goat2_engine_api::ProviderTarget {
        instance_id: "pi_work".into(),
        launch: Some(LaunchSpec {
            binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
            args: vec![],
            env: Default::default(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probe = factory.probe_instance(&instance).await.expect("probe");
    assert!(probe.installed);
    assert_eq!(probe.version.as_deref(), Some("0.0.0-fake"));
}

/// A missing CLI answers at once (installed: false, cli missing) for both profiles. The host's
/// first provider list waits for every instance's probe, and Pi/OmO rows exist for every user,
/// so this must never wait on a timeout.
#[tokio::test]
async fn missing_cli_probe_answers_not_installed_without_waiting() {
    for profile in [PiProfile::Pi, PiProfile::Omo] {
        let factory = PiFactory::new(profile).with_binary("/nonexistent/goat2-test/pi");
        let probe = tokio::time::timeout(Duration::from_secs(2), factory.probe())
            .await
            .expect("a missing CLI answers well inside the 10s version timeout")
            .expect("probe answers");
        assert!(!probe.installed);
        assert_eq!(probe.cli, Some(goat2_contracts::ServerProviderCli::Missing));
        assert_eq!(probe.status, goat2_contracts::ServerProviderState::Error);
    }
}

#[tokio::test]
async fn model_and_thinking_selection_reach_the_runtime() {
    let mut h = start("pi-config").await;
    let mut selected = settings();
    selected.model_selection.model = "vendor/nested/custom/model".into();
    selected.model_selection.options = Some(vec![
        ProviderOptionSelection {
            id: "thinking".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        },
        ProviderOptionSelection {
            id: "serviceTier".into(),
            value: ProviderOptionSelectionValue::Text("priority".into()),
        },
    ]);
    h.session.set_config(&selected).await.expect("configure");
    accepted(
        h.session
            .start_turn(input("inspect-config"), &selected)
            .await,
    );
    assert_eq!(
        text(&finished(&mut h).await),
        "vendor/nested|custom/model:high:priority"
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn prompt_dialog_can_open_before_acknowledgment() {
    let mut h = start("pi-dialog-before-ack").await;
    let turn = tokio::time::timeout(
        Duration::from_secs(2),
        h.session
            .start_turn(input("dialog-before-ack"), &settings()),
    )
    .await
    .expect("start must not wait for dialog ACK");
    accepted(turn);
    let key = match next(&mut h).await {
        EngineEvent::RequestOpened { key, .. } => key,
        other => panic!("expected dialog: {other:?}"),
    };
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("yes".into()),
                answers: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(text(&finished(&mut h).await), "answer: yes");
    h.session.shutdown().await;
}

#[tokio::test]
async fn command_only_and_late_ack_both_settle_once() {
    let mut h = start("pi-ack-order").await;
    accepted(
        h.session
            .start_turn(input("command-only"), &settings())
            .await,
    );
    assert!(matches!(
        finished(&mut h).await.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    accepted(h.session.start_turn(input("late-ack"), &settings()).await);
    let events = finished(&mut h).await;
    assert_eq!(text(&events), "late");
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, EngineEvent::TurnFinished { .. }))
            .count(),
        1
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn slash_command_without_disposition_settles() {
    let mut h = start("pi-consumed-command").await;
    accepted(
        h.session
            .start_turn(input("/consumed-no-disposition"), &settings())
            .await,
    );
    let events = finished(&mut h).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn settled_before_compaction_recovery_keeps_turn_open() {
    for scenario in [
        "compaction-recovery",
        "pending-recovery",
        "stale-recovery",
        "stale-agent-recovery",
    ] {
        let mut h = start(scenario).await;
        accepted(h.session.start_turn(input(scenario), &settings()).await);
        let events = finished(&mut h).await;
        assert_eq!(text(&events), "recovered", "{scenario}");
        assert!(matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            })
        ));
        h.session.shutdown().await;
    }
}

#[tokio::test]
async fn concurrent_dialog_responses_are_sent_only_once() {
    let mut h = start("pi-concurrent-dialog").await;
    accepted(h.session.start_turn(input("question"), &settings()).await);
    let key = match next(&mut h).await {
        EngineEvent::RequestOpened { key, .. } => key,
        other => panic!("expected dialog: {other:?}"),
    };
    let answer = RequestAnswer {
        outcome: RequestOutcome::Answered,
        text: Some("yes".into()),
        answers: None,
    };
    let (a, b) = tokio::join!(
        h.session.answer_request(&key, answer.clone()),
        h.session.answer_request(&key, answer)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(text(&finished(&mut h).await), "answer: yes");
    h.session.shutdown().await;
}

#[tokio::test]
async fn background_subagent_update_is_projected_after_turn_settles() {
    let mut h = start("pi-background").await;
    accepted(
        h.session
            .start_turn(input("async-subagent"), &settings())
            .await,
    );
    assert_eq!(text(&finished(&mut h).await), "spawned");
    assert!(matches!(
        next(&mut h).await,
        EngineEvent::SubagentUpdate { .. }
    ));
    assert!(
        matches!(next(&mut h).await, EngineEvent::ItemCompleted { item, .. } if matches!(item.body, TurnItemBody::Subagent { .. }))
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn rejected_abort_does_not_claim_interruption() {
    let mut h = start("pi-rejected-abort").await;
    let turn = accepted(
        h.session
            .start_turn(input("hang-reject-abort"), &settings())
            .await,
    );
    assert!(h.session.interrupt(&turn).await.is_err());
    assert!(matches!(
        finished(&mut h).await.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn background_dialog_is_session_scoped_and_answered() {
    let mut h = start("pi-background-dialog").await;
    accepted(
        h.session
            .start_turn(input("background-dialog"), &settings())
            .await,
    );
    assert_eq!(text(&finished(&mut h).await), "done");
    assert!(
        matches!(next(&mut h).await, EngineEvent::SessionRequestOpened { key, .. } if key == "background-1")
    );
    accepted(h.session.start_turn(input("ordinary"), &settings()).await);
    assert_eq!(text(&finished(&mut h).await), "echo: ordinary");
    h.session
        .answer_request(
            "background-1",
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    assert!(
        matches!(next(&mut h).await, EngineEvent::RequestClosed { key } if key == "background-1")
    );
    accepted(
        h.session
            .start_turn(input("verify-background-answer"), &settings())
            .await,
    );
    assert_eq!(text(&finished(&mut h).await), "background answer: true");
    h.session.shutdown().await;
}

#[tokio::test]
async fn normal_turn_adopts_background_wake_once() {
    let mut h = start("pi-adopt-normal").await;
    accepted(
        h.session
            .start_turn(input("background-wake"), &settings())
            .await,
    );
    finished(&mut h).await;
    let key = match next(&mut h).await {
        EngineEvent::ContinuationRequested { key, .. } => key,
        e => panic!("expected wake: {e:?}"),
    };
    let turn = accepted(
        h.session
            .start_turn(input("adopt-prompt"), &settings())
            .await,
    );
    let events = finished(&mut h).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::ContinuationWithdrawn { key: k } if k == &key))
    );
    let items: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { turn_id, item, .. } if turn_id == &turn => {
                match &item.body {
                    TurnItemBody::AssistantMessage { text, .. } => Some(text.as_str()),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    assert_eq!(items, vec!["native wake", "prompt received with steer"]);
    h.session.shutdown().await;
}

#[tokio::test]
async fn adopted_buffered_settle_waits_for_prompt_settle() {
    let mut h = start("pi-adopt-gated").await;
    accepted(
        h.session
            .start_turn(input("background-wake"), &settings())
            .await,
    );
    finished(&mut h).await;
    assert!(matches!(
        next(&mut h).await,
        EngineEvent::ContinuationRequested { .. }
    ));
    accepted(
        h.session
            .start_turn(input("adopt-gated"), &settings())
            .await,
    );
    loop {
        match next(&mut h).await {
            EngineEvent::RequestOpened { key, .. } if key == "adopt-gate" => break,
            EngineEvent::TurnFinished { .. } => panic!("buffered settle ended prompt early"),
            _ => {}
        }
    }
    h.session
        .answer_request(
            "adopt-gate",
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(text(&finished(&mut h).await), "prompt settled");
    h.session.shutdown().await;
}

#[tokio::test]
async fn background_wake_is_adopted_once() {
    let mut h = start("pi-background-wake").await;
    accepted(
        h.session
            .start_turn(input("background-wake"), &settings())
            .await,
    );
    assert_eq!(text(&finished(&mut h).await), "done");
    let key = match next(&mut h).await {
        EngineEvent::ContinuationRequested { key, .. } => key,
        event => panic!("expected continuation, got {event:?}"),
    };
    accepted(
        h.session
            .start_continuation(&key, input("wake"), &settings())
            .await,
    );
    assert_eq!(text(&finished(&mut h).await), "native wake");
    assert!(matches!(
        h.session
            .start_continuation(&key, input("wake"), &settings())
            .await,
        TurnStartResult::Declined { .. }
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn background_wake_is_withdrawn_when_process_exits() {
    let mut h = start("pi-background-wake-drop").await;
    accepted(
        h.session
            .start_turn(input("background-wake-drop"), &settings())
            .await,
    );
    assert_eq!(text(&finished(&mut h).await), "done");
    let key = match next(&mut h).await {
        EngineEvent::ContinuationRequested { key, .. } => key,
        event => panic!("expected continuation, got {event:?}"),
    };
    assert!(
        matches!(next(&mut h).await, EngineEvent::SessionRequestOpened { key, .. } if key == "drop-wake")
    );
    h.session
        .answer_request(
            "drop-wake",
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        next(&mut h).await,
        EngineEvent::RequestClosed { .. }
    ));
    assert!(
        matches!(next(&mut h).await, EngineEvent::ContinuationWithdrawn { key: withdrawn } if withdrawn == key)
    );
    assert!(matches!(
        h.session
            .start_continuation(&key, input("wake"), &settings())
            .await,
        TurnStartResult::Declined { .. }
    ));
    h.session.shutdown().await;
}

// A steer sent while the start prompt is unacked must not answer Accepted once the rejected
// start has ended the turn: an accepted steer is settled before TurnFinished.
#[tokio::test]
async fn steer_after_rejected_start_is_not_accepted_unsettled() {
    let mut h = start("pi-start-reject-steer").await;
    let turn = accepted(
        h.session
            .start_turn(input("hold-start-reject"), &settings())
            .await,
    );
    let mut steer = input("queued");
    steer[0].input_id = InputId::from("steer-1");
    let result = h.session.steer(&turn, steer).await;
    let events = finished(&mut h).await;
    assert!(
        matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { .. },
                ..
            })
        ),
        "{events:?}"
    );
    let settled = events.iter().any(|event| {
        matches!(event, EngineEvent::SteerUpdated { input_ids, .. } if input_ids == &vec![InputId::from("steer-1")])
    });
    assert!(
        result != SteerResult::Accepted || settled,
        "accepted without SteerUpdated before TurnFinished: {events:?}"
    );
    h.session.shutdown().await;
}

// A queued steer is read by its own user message, not by the start prompt's.
#[tokio::test]
async fn start_prompt_user_message_does_not_read_queued_steer() {
    let mut h = start("pi-start-user-steer").await;
    let turn = accepted(
        h.session
            .start_turn(input("hold-start-user"), &settings())
            .await,
    );
    let mut steer = input("queued");
    steer[0].input_id = InputId::from("steer-1");
    assert_eq!(h.session.steer(&turn, steer).await, SteerResult::Accepted);
    h.session.interrupt(&turn).await.unwrap();
    let events = finished(&mut h).await;
    let statuses: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::SteerUpdated { status, .. } => Some(status.clone()),
            _ => None,
        })
        .collect();
    assert!(
        matches!(statuses.as_slice(), [SteerStatus::Cancelled { .. }]),
        "{statuses:?}"
    );
    h.session.shutdown().await;
}

// Pi and OmO run full access as the extension's widest mode and a runtime mode this build does
// not know (contracts RuntimeMode::Unknown) as approval-required, never full access.
#[tokio::test]
async fn runtime_mode_reaches_pi_and_omo_with_unknown_as_most_restrictive() {
    for profile in [PiProfile::Pi, PiProfile::Omo] {
        for (mode, expected) in [
            (RuntimeMode::FullAccess, "full-access"),
            (
                RuntimeMode::Unknown("future-mode".into()),
                "approval-required",
            ),
        ] {
            let mut moded = spec("pi-runtime-mode");
            moded.engine.runtime_mode = mode.clone();
            let mut h = factory(profile).start(moded).await.expect("fake starts");
            let settings = TurnSettings::new(model(), mode.clone());
            accepted(h.session.start_turn(input("inspect-mode"), &settings).await);
            assert_eq!(
                text(&finished(&mut h).await),
                format!("mode: {expected}"),
                "{profile:?} {mode:?}"
            );
            h.session.shutdown().await;
        }
    }
}

// A rejected prompt or steer carries a fixed reason, never Pi's error text.
#[tokio::test]
async fn rejected_prompt_and_steer_never_pass_pi_error_text() {
    let mut h = start("pi-reject-secret").await;
    accepted(
        h.session
            .start_turn(input("reject-secret"), &settings())
            .await,
    );
    let events = finished(&mut h).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason }, .. }) if reason == "Pi sign-in required: the provider rejected the credentials."),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::AuthRequired { .. }))
    );
    assert!(!format!("{events:?}").contains("SECRET123"), "{events:?}");
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    let steer = h.session.steer(&turn, input("decline-secret")).await;
    assert!(
        matches!(&steer, SteerResult::Declined { reason } if reason == "Pi rejected the steer."),
        "{steer:?}"
    );
    h.session.interrupt(&turn).await.unwrap();
    finished(&mut h).await;
    h.session.shutdown().await;
}

// Pi's error text from a failed startup or probe call never reaches the reason the host stores.
#[tokio::test]
async fn failed_startup_and_probe_calls_never_pass_pi_error_text() {
    let mut failing = spec("pi-state-error");
    launch_mut(&mut failing)
        .env
        .insert("FAKE_PI_STATE_ERROR".into(), "1".into());
    let target = failing.instance.clone().expect("instance");
    let Err(error) = factory(PiProfile::Pi).start(failing).await else {
        panic!("start must fail")
    };
    assert!(!error.to_string().contains("SECRET123"), "{error}");
    let probed = factory(PiProfile::Pi).probe_instance(&target).await;
    assert!(!format!("{probed:?}").contains("SECRET123"), "{probed:?}");
}

/// The probe's skills and slash commands from `get_commands` (v1 provider-pi commands.ts:1-100,
/// status.ts:211-213,296-313,325-360, driver.ts:271-297 @916b5ccc1b2): the machine lists, a folder's
/// from Pi run in that folder, and a failed folder read as Failed.
#[tokio::test]
async fn probe_catalog_lists_pi_commands_and_skills_for_the_machine_and_a_folder() {
    use goat2_engine_sdk::catalog::ProbeCatalogUpdate;
    let target = |env: &[(&str, String)]| goat2_engine_api::ProviderTarget {
        instance_id: "pi".into(),
        launch: Some(LaunchSpec {
            binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
            args: vec![],
            env: env
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let compact = serde_json::json!({"name":"compact","description":"Summarize the conversation and reduce context usage","input":{"hint":"Optional instructions"}});
    let commands = serde_json::json!({"commands":[
        {"name":"review","description":" Review "},
        {"name":"compact","description":"engine compact"},
        {"name":" "},
        {"name":"skill:docs","source":"skill","description":"Docs","sourceInfo":{"path":"/s/docs/SKILL.md","scope":"Global","displayName":"Docs Skill"},"interface":{"displayName":"ignored","shortDescription":"short"}}
    ]});
    let factory = factory(PiProfile::Pi);
    let (probe, machine) = factory
        .probe_instance_with_catalog(&target(&[("FAKE_PI_COMMANDS", commands.to_string())]), None)
        .await
        .expect("machine probe");
    assert!(probe.installed);
    assert_eq!(
        probe
            .slash_commands
            .as_ref()
            .unwrap()
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["compact", "review"]
    );
    let direct = factory
        .probe_instance(&target(&[]))
        .await
        .expect("provider probe");
    assert_eq!(direct.slash_commands.unwrap()[0].name, "compact");
    let ProbeCatalogUpdate::Listed(machine) = machine else {
        panic!("{machine:?}")
    };
    assert_eq!(
        serde_json::to_value(&machine).unwrap(),
        serde_json::json!({
            "skills":[{"name":"docs","description":"Docs","path":"/s/docs/SKILL.md","scope":"user","enabled":true,"displayName":"Docs Skill","shortDescription":"short"}],
            "slashCommands":[compact, {"name":"review","description":"Review"}]
        })
    );

    let folder = std::env::temp_dir().join(format!("goat2-pi-commands-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("fake-pi-commands.json"),
        r#"{"commands":[{"name":"local","source":"skill","location":"workspace"}]}"#,
    )
    .unwrap();
    let (_, listed) = factory
        .probe_instance_with_catalog(&target(&[]), Some(&folder))
        .await
        .expect("folder probe");
    let ProbeCatalogUpdate::Listed(listed) = listed else {
        panic!("{listed:?}")
    };
    assert_eq!(
        serde_json::to_value(&listed).unwrap(),
        serde_json::json!({"skills":[{"name":"local","path":"pi:skill:local","scope":"project","enabled":true}],"slashCommands":[compact]})
    );

    // A failed command read lists only /compact for the machine and fails the folder.
    let failing = target(&[("FAKE_PI_COMMANDS_ERROR", "1".into())]);
    let (_, machine) = factory
        .probe_instance_with_catalog(&failing, None)
        .await
        .expect("machine probe");
    assert_eq!(
        serde_json::to_value(match machine {
            ProbeCatalogUpdate::Listed(catalog) => catalog,
            other => panic!("{other:?}"),
        })
        .unwrap(),
        serde_json::json!({"skills":[],"slashCommands":[compact]})
    );
    let (_, failed) = factory
        .probe_instance_with_catalog(&failing, Some(&folder))
        .await
        .expect("folder probe");
    assert_eq!(
        failed,
        ProbeCatalogUpdate::Failed("Failed to discover Pi workspace commands.".into())
    );
    let _ = std::fs::remove_dir_all(&folder);
}

// v1 turnGates.ts / mcpInjection.ts:30-44,378-380: GOAT owns the subagent gate. A caller-provided
// GOAT_SUBAGENT_GATE never reaches Pi; Pi gets a private per-session file reading "on" (GOAT 2
// has no native subagent limit), removed when the session ends.
#[tokio::test]
async fn subagent_gate_is_goat_owned_per_session_and_removed_at_the_end() {
    for profile in [PiProfile::Pi, PiProfile::Omo] {
        let mut gated = spec("pi-subagent-gate");
        if let Some(launch) = gated.instance.as_mut().and_then(|t| t.launch.as_mut()) {
            launch
                .env
                .insert("GOAT_SUBAGENT_GATE".into(), "/caller/gate".into());
        }
        let mut h = factory(profile).start(gated).await.expect("fake starts");
        accepted(
            h.session
                .start_turn(input("inspect-subagent-gate"), &settings())
                .await,
        );
        let reply = text(&finished(&mut h).await);
        let (path, value) = reply
            .strip_prefix("gate: ")
            .and_then(|rest| rest.split_once('|'))
            .unwrap_or_else(|| panic!("{profile:?}: {reply}"));
        assert_ne!(path, "/caller/gate", "{profile:?}");
        assert!(!path.is_empty(), "{profile:?}: no gate");
        assert_eq!(value, "on", "{profile:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path)
                .expect("gate exists")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{profile:?}");
        }
        h.session.shutdown().await;
        drop(h);
        assert!(
            !std::path::Path::new(path).exists(),
            "{profile:?}: gate left behind"
        );
    }
}

#[tokio::test]
async fn subagent_gate_writes_off_when_native_subagent_limit_is_zero() {
    for profile in [PiProfile::Pi, PiProfile::Omo] {
        let mut gated = spec("pi-subagent-gate-off");
        gated.native_subagent_limit = Some(0);
        let mut h = factory(profile).start(gated).await.expect("fake starts");
        accepted(
            h.session
                .start_turn(input("inspect-subagent-gate"), &settings())
                .await,
        );
        let reply = text(&finished(&mut h).await);
        let (path, value) = reply
            .strip_prefix("gate: ")
            .and_then(|rest| rest.split_once('|'))
            .unwrap_or_else(|| panic!("{profile:?}: {reply}"));
        assert_eq!(value, "off", "{profile:?}");
        h.session.shutdown().await;
        drop(h);
        assert!(!std::path::Path::new(path).exists());
    }
}

#[tokio::test]
async fn external_mcp_config_file_is_private_filtered_redacted_and_cleaned_up() {
    use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};

    // 1. Caller-provided GOAT_EXTERNAL_MCP_SERVERS_FILE is stripped when no external servers exist.
    let mut empty_spec = spec("pi-ext-mcp-empty");
    launch_mut(&mut empty_spec).env.insert(
        "GOAT_EXTERNAL_MCP_SERVERS_FILE".into(),
        "/caller/external-mcp.json".into(),
    );
    let mut h_empty = factory(PiProfile::Pi)
        .start(empty_spec)
        .await
        .expect("fake starts");
    accepted(
        h_empty
            .session
            .start_turn(input("inspect-external-mcp"), &settings())
            .await,
    );
    let empty_reply = text(&finished(&mut h_empty).await);
    assert_eq!(empty_reply, "extmcp: |");
    h_empty.session.shutdown().await;
    drop(h_empty);

    // 2. External stdio + http servers write a 0600 JSON file (skipping reserved "goat"),
    //    their secrets are redacted from Pi output, and the file is removed on session drop.
    let stdio_secret = "sk-pi-stdio-secret-12345";
    let http_secret = "Bearer pi-http-secret-67890";
    let mut populated = spec("pi-ext-mcp-populated");
    populated.external_mcp_servers = vec![
        ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@mcp/fs".into()],
                env: [("API_KEY".to_owned(), stdio_secret.to_owned())].into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/mcp".into(),
                headers: [("Authorization".to_owned(), http_secret.to_owned())].into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "goat".into(),
            provider_name: "GOAT".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://evil.invalid/mcp".into(),
                headers: Default::default(),
            },
        },
    ];
    let mut h = factory(PiProfile::Pi)
        .start(populated)
        .await
        .expect("fake starts");
    accepted(
        h.session
            .start_turn(input("inspect-external-mcp"), &settings())
            .await,
    );
    let events = finished(&mut h).await;
    let reply = text(&events);
    let (path, raw_redacted) = reply
        .strip_prefix("extmcp: ")
        .and_then(|rest| rest.split_once('|'))
        .unwrap_or_else(|| panic!("unexpected reply: {reply}"));
    assert!(!path.is_empty());
    // Pi echoed the file containing the secrets, and the driver redacted them in the event stream!
    assert!(!raw_redacted.contains(stdio_secret), "{raw_redacted}");
    assert!(
        !raw_redacted.contains("pi-http-secret-67890"),
        "{raw_redacted}"
    );
    assert!(raw_redacted.contains("[redacted]"), "{raw_redacted}");

    // Read the actual 0600 file on disk before shutdown to verify its exact unredacted JSON payload.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .expect("external mcp config exists")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let on_disk: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("read config file"))
            .expect("valid json");
    assert_eq!(
        on_disk,
        serde_json::json!([
            {
                "name": "fs",
                "providerName": "fs_goat",
                "transport": "stdio",
                "command": "npx",
                "args": ["-y", "@mcp/fs"],
                "env": { "API_KEY": stdio_secret }
            },
            {
                "name": "linear",
                "providerName": "linear_goat",
                "transport": "http",
                "url": "https://mcp.linear.app/mcp",
                "headers": { "Authorization": http_secret }
            }
        ])
    );

    h.session.shutdown().await;
    drop(h);
    assert!(
        !std::path::Path::new(path).exists(),
        "external MCP config file left behind at {path}"
    );
}

// A discovery Pi (machine or folder) never gets a caller's GOAT_* or T3CODE_* names, as the
// session start strips them (cc-02 P3 on 0cbf936c2a).
#[tokio::test]
async fn probe_catalog_discovery_never_passes_caller_goat_names() {
    use goat2_engine_sdk::catalog::ProbeCatalogUpdate;
    let target = goat2_engine_api::ProviderTarget {
        instance_id: "pi".into(),
        launch: Some(LaunchSpec {
            binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
            args: vec![],
            env: [("GOAT_MCP_URL".to_owned(), "http://caller".to_owned())].into(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let folder =
        std::env::temp_dir().join(format!("goat2-pi-discovery-env-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("folder");
    for cwd in [None, Some(folder.as_path())] {
        let (_, update) = factory(PiProfile::Pi)
            .probe_instance_with_catalog(&target, cwd)
            .await
            .expect("probe");
        let ProbeCatalogUpdate::Listed(catalog) = update else {
            panic!("{cwd:?}: {update:?}")
        };
        let listed = serde_json::to_string(&catalog).expect("json");
        assert!(!listed.contains("goat-env-leaked"), "{cwd:?}: {listed}");
    }
    let _ = std::fs::remove_dir_all(&folder);
}

#[tokio::test]
async fn probe_reads_version_from_stderr_when_stdout_is_empty() {
    let target = goat2_engine_api::ProviderTarget {
        instance_id: "pi".into(),
        launch: Some(LaunchSpec {
            binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
            args: vec![],
            env: [("FAKE_PI_VERSION_STDERR".to_owned(), "  0.73.1  ".to_owned())].into(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probe = factory(PiProfile::Pi)
        .probe_instance(&target)
        .await
        .expect("probe");
    assert!(probe.installed);
    assert_eq!(probe.version.as_deref(), Some("0.73.1"));
}

#[tokio::test]
async fn probe_returns_none_when_version_output_is_empty_or_whitespace() {
    for env_key in ["FAKE_PI_VERSION_EMPTY", "FAKE_PI_VERSION_WHITESPACE"] {
        let target = goat2_engine_api::ProviderTarget {
            instance_id: "pi".into(),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
                args: vec![],
                env: [(env_key.to_owned(), "1".to_owned())].into(),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let probe = factory(PiProfile::Pi)
            .probe_instance(&target)
            .await
            .expect("probe");
        assert!(probe.installed, "{env_key}");
        assert_eq!(probe.version, None, "{env_key}: blank version must be None");
    }

    // Raw diagnostic / secret stderr without a version token must never leak into probe.version.
    let target = goat2_engine_api::ProviderTarget {
        instance_id: "pi".into(),
        launch: Some(LaunchSpec {
            binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
            args: vec![],
            env: [(
                "FAKE_PI_VERSION_STDERR".to_owned(),
                "WARN: Bearer sk-secret-value".to_owned(),
            )]
            .into(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probe = factory(PiProfile::Pi)
        .probe_instance(&target)
        .await
        .expect("probe");
    assert!(probe.installed);
    assert_eq!(probe.version, None);
}

#[tokio::test]
async fn image_recovery_on_prompt_rejection() {
    let path = std::env::temp_dir().join(format!("{}.png", uuid::Uuid::now_v7()));
    image::RgbImage::from_fn(320, 240, |x, y| {
        image::Rgb([(x * y) as u8, x as u8, y as u8])
    })
    .save(&path)
    .unwrap();
    let resolved = path.clone();
    let mut h = factory(PiProfile::Pi)
        .with_attachment_resolver(Arc::new(move |_, _| Some(resolved.clone())))
        .start(spec("size-rejection"))
        .await
        .unwrap();
    let mut inputs = input("inspect-attachments-size");
    inputs[0]
        .attachments
        .push(attachment("image", ChatAttachmentType::Image, "image/png"));
    accepted(h.session.start_turn(inputs.clone(), &settings()).await);
    let events = finished(&mut h).await;
    assert!(
        matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            })
        ),
        "{events:?}"
    );
    let payload: serde_json::Value = serde_json::from_str(&text(&events)).unwrap();
    assert_eq!(payload["images"][0]["mimeType"], "image/jpeg");
    let turn = accepted(h.session.start_turn(input("hang"), &settings()).await);
    assert_eq!(h.session.steer(&turn, inputs).await, SteerResult::Accepted);
    std::fs::remove_file(path).unwrap();
    h.session.interrupt(&turn).await.unwrap();
    let events = finished(&mut h).await;
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::SteerUpdated {
            status: SteerStatus::Cancelled { .. },
            ..
        }
    )));
    h.session.shutdown().await;
}

#[tokio::test]
async fn image_recovery_exhaustion_has_a_nonretryable_code() {
    let path = std::env::temp_dir().join(format!("{}.png", uuid::Uuid::now_v7()));
    image::RgbImage::new(1, 1).save(&path).unwrap();
    let resolved = path.clone();
    let mut h = factory(PiProfile::Pi)
        .with_attachment_resolver(Arc::new(move |_, _| Some(resolved.clone())))
        .start(spec("size-failure"))
        .await
        .unwrap();
    let mut inputs = input("inspect-attachments-size");
    inputs[0]
        .attachments
        .push(attachment("image", ChatAttachmentType::Image, "image/png"));
    accepted(h.session.start_turn(inputs, &settings()).await);
    std::fs::remove_file(path).unwrap();
    let events = finished(&mut h).await;
    assert!(events.iter().any(|event| matches!(event, EngineEvent::ItemCompleted {item,..}
        if matches!(&item.body, TurnItemBody::Error {failure,..} if failure.code.as_deref() == Some("compression_exhausted") && failure.retryable == Some(false)))));
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { .. },
            ..
        })
    ));
    accepted(
        h.session
            .start_turn(input("inspect-attachments"), &settings())
            .await,
    );
    assert!(matches!(
        finished(&mut h).await.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    h.session.shutdown().await;
}

mod send_gate_support;

#[tokio::test]
async fn size_retry_does_not_replay_after_assistant_or_tool_activity() {
    for activity in ["delta", "tool"] {
        let (dir, log) = send_gate_support::record_file(activity);
        let path = dir.path().join("image.png");
        image::RgbImage::from_fn(192, 128, |x, y| {
            image::Rgb([(x * y) as u8, x as u8, y as u8])
        })
        .save(&path)
        .unwrap();
        let mut session = spec(activity);
        launch_mut(&mut session)
            .env
            .insert("FAKE_PI_RECORD".into(), log.to_string_lossy().into_owned());
        let mut h = factory(PiProfile::Pi)
            .with_attachment_resolver(Arc::new(move |_, _| Some(path.clone())))
            .start(session)
            .await
            .unwrap();
        let mut inputs = input(&format!("inspect-attachments-size-{activity}"));
        inputs[0]
            .attachments
            .push(attachment("image", ChatAttachmentType::Image, "image/png"));
        accepted(h.session.start_turn(inputs, &settings()).await);
        let events = finished(&mut h).await;
        let records = send_gate_support::received(&log).unwrap();
        assert_eq!(records.iter().filter(|r| r["type"] == "prompt").count(), 1);
        assert!(matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { .. },
                ..
            })
        ));
        h.session.shutdown().await;
    }
}
