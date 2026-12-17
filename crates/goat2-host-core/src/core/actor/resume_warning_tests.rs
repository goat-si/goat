use super::*;
use crate::api::WsHost;
use crate::core::test_hosts::{make_host_with, selection};
use crate::engine::fake::assistant_item;
use goat2_contracts::StoppedBy;
use serde_json::json;

async fn check_resume(
    outcome: RunOutcome,
    tool: Option<TurnItemStatus>,
    warn: bool,
    controls: &[&str],
    declined: bool,
) {
    let (host, dir, fake) = make_host_with(|_| {}, Default::default()).await;
    let id = host
        .command(
            serde_json::from_value(json!({
                "type": "start_thread", "reqId": "create", "clientRequestId": "create",
                "kind": "user", "modelSelection": selection(), "cwd": dir.path()
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let run_id = RunId::new("prior");
    let mut item = assistant_item(&id, &ItemId::new("prior-item"), "turn", "partial reply");
    item.run_id = Some(run_id.clone());
    item.status = tool.clone().unwrap_or(TurnItemStatus::Interrupted);
    if tool.is_some() {
        item.body = TurnItemBody::DynamicTool {
            tool_name: Some("update".into()),
            input: json!({"value":"private-argument"}),
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        };
    }
    let result = |item| {
        LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: run_id.clone(),
            item,
            engine_locator: None,
            blob: None,
        }))
    };
    let mut events = vec![LogEvent::RunStarted(RunStarted {
        run_id: run_id.clone(),
        generation: 1,
        input_ids: vec![],
        engine_ref: None,
    })];
    if tool == Some(TurnItemStatus::Completed) {
        let mut earlier = item.clone();
        earlier.status = TurnItemStatus::Interrupted;
        events.push(result(earlier));
    }
    events.push(result(item));
    if outcome == RunOutcome::KnownUnknown {
        // The interrupted result is beyond the newest recovery page.
        for number in 0..512 {
            let mut reply =
                assistant_item(&id, &ItemId::new(format!("reply-{number}")), "turn", "ok");
            reply.run_id = Some(run_id.clone());
            events.push(result(reply));
        }
    }
    events.push(LogEvent::RunFinished(RunFinished {
        run_id: run_id.clone(),
        stopped_by: tool.is_none().then_some(StoppedBy::Person),
        outcome: outcome.clone(),
        reason: None,
        model_unavailable: None,
        token_usage: None,
    }));
    if outcome == RunOutcome::KnownUnknown {
        events.push(LogEvent::RequestResolved(RequestResolved {
            request_id: crate::store::resend_request_id(&run_id),
            outcome: RequestOutcome::Dropped,
            option_id: None,
            text: None,
            answers: None,
        }));
    }
    if declined {
        let attempt = RunId::new("not-sent");
        let input_id = InputId::new("returned");
        events.extend([
            LogEvent::InputAccepted(InputAccepted {
                input_id: input_id.clone(),
                from: InputSource::User,
                mode: InputMode::Followup,
                text: "resume".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: "resume".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
            }),
            LogEvent::RunStarted(RunStarted {
                run_id: attempt.clone(),
                generation: 1,
                input_ids: vec![input_id.clone()],
                engine_ref: None,
            }),
            LogEvent::InputDelivered(InputDelivered {
                input_id,
                run_id: attempt.clone(),
                delivered_as: DeliveredAs::Turn,
                outcome: DeliveryOutcome::Declined,
            }),
            LogEvent::RunFinished(RunFinished {
                run_id: attempt,
                stopped_by: None,
                outcome: RunOutcome::Failed,
                reason: Some(MEMORY_WITHDRAWN_RESTART.into()),
                model_unavailable: None,
                token_usage: None,
            }),
        ]);
    }
    host.inner.store.append(&id, events).unwrap();

    for (index, text) in controls
        .iter()
        .copied()
        .chain(["resume", "continue"])
        .enumerate()
    {
        if declined && index == 0 {
            host.send(&id, Msg::Tick);
        } else {
            host.command(
                serde_json::from_value(json!({
                    "type": "send_input", "reqId": text, "clientRequestId": text,
                    "threadId": id, "text": text, "mode": "followup"
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        }
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while fake.turn_inputs(&id).len() <= index {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("turn reached the engine");
        let turns = fake.turn_inputs(&id);
        let [input] = turns[index].as_slice() else {
            panic!("expected one input")
        };
        if declined && index == 0 {
            assert_eq!(input.input_id, InputId::new("returned"));
        }
        if index < controls.len() {
            assert_eq!(input.text, text);
        }
        assert_eq!(
            input.text.matches("Verify the workspace").count(),
            usize::from(warn && index == controls.len())
        );
        assert!(!input.text.contains("private-argument"));
        assert_eq!(
            &input.text[input.verified_authored_range().unwrap().unwrap()],
            text
        );
    }
    host.shutdown().await;
}

#[tokio::test]
async fn interrupted_tool_warns_only_on_the_next_turn() {
    check_resume(
        RunOutcome::Interrupted,
        Some(TurnItemStatus::Interrupted),
        true,
        &[],
        false,
    )
    .await;
}

#[tokio::test]
async fn unknown_run_with_an_interrupted_tool_warns_once() {
    check_resume(
        RunOutcome::KnownUnknown,
        Some(TurnItemStatus::Interrupted),
        true,
        &[],
        false,
    )
    .await;
}

#[tokio::test]
async fn completed_tool_and_cancelled_text_do_not_warn() {
    check_resume(
        RunOutcome::Completed,
        Some(TurnItemStatus::Completed),
        false,
        &[],
        false,
    )
    .await;
    check_resume(RunOutcome::Interrupted, None, false, &[], false).await;
    check_resume(
        RunOutcome::Interrupted,
        Some(TurnItemStatus::Cancelled),
        false,
        &[],
        false,
    )
    .await;
}

#[tokio::test]
async fn native_controls_stay_intact_and_defer_the_warning() {
    for control in ["/goal pause", "/goal clear", "/compact"] {
        check_resume(
            RunOutcome::Interrupted,
            Some(TurnItemStatus::Interrupted),
            true,
            &[control],
            false,
        )
        .await;
    }
}

#[tokio::test]
async fn declined_start_preserves_the_warning_for_retry() {
    check_resume(
        RunOutcome::Interrupted,
        Some(TurnItemStatus::Interrupted),
        true,
        &[],
        true,
    )
    .await;
}
