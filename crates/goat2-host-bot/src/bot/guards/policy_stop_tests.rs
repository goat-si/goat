use super::super::*;
use goat2_contracts::{InputSource, ItemCompleted, ItemId, TurnItem, TurnItemStatus};
use serde_json::{Value, json};
use std::time::Duration;

fn refusal(code: &str, retryable: bool) -> Value {
    json!({"status": "error", "error": {
        "code": code, "reason": "not_allowed", "message": "no", "retryable": retryable,
    }})
}

/// The same answer as an engine keeps it without structured output.
fn as_text(answer: &Value) -> Value {
    json!([{"type": "text", "text": answer.to_string()}])
}

/// The same answer as Claude's `tool_use_result` text.
fn as_error(answer: &Value) -> Value {
    json!(format!("Error: {answer}"))
}

/// A code cell that finished although GOAT refused these calls inside it.
fn cell(codes: &[&str]) -> Value {
    let calls: Vec<Value> = codes
        .iter()
        .map(|code| json!({"path": "user.send", "status": "failed", "errorCode": code}))
        .collect();
    json!({"status": "ok", "value": {"innerCalls": calls}})
}

fn tool(thread: &ThreadId, run: &RunId, n: usize, output: Value) -> LogEvent {
    LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: run.clone(),
        blob: None,
        full_item: None,
        engine_locator: None,
        item: TurnItem {
            id: ItemId::new(format!("{run}-tool-{n}")),
            thread_id: thread.clone(),
            run_id: Some(run.clone()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: n as u32,
            // Claude marks a refused call failed; Codex keeps the error in the answer.
            status: if output.is_string() {
                TurnItemStatus::Failed
            } else {
                TurnItemStatus::Completed
            },
            title: None,
            started_at: None,
            updated_at: "2026-12-29T00:00:00Z".into(),
            completed_at: None,
            body: TurnItemBody::DynamicTool {
                tool_name: Some("goat_call".into()),
                input: json!({"path": "user.send"}),
                output_meta: goat2_contracts::tool_output::compact_tool_output(Some(&output)),
                output: Some(output),
                output_omitted: None,
                tool_summary: None,
            },
        },
    }))
}

/// One whole run on the bot's thread that called `outputs.len()` tools.
fn write_run(host: &Host, thread: &ThreadId, run: &RunId, from: InputSource, outputs: Vec<Value>) {
    let input = InputId::new(format!("{run}-in"));
    let mut events = vec![
        LogEvent::InputAccepted(goat2_contracts::InputAccepted {
            input_id: input.clone(),
            from,
            mode: goat2_contracts::InputMode::Followup,
            text: "파일 수정해줘".into(),
            attachments: vec![],
            context_records: vec![],
            client_request_id: format!("req-{run}"),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            kind: None,
            source: None,
            request_hash: None,
            starts_run: true,
            model_override: None,
            quoted_message: None,
            trigger: None,
        }),
        LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: run.clone(),
            input_ids: vec![input],
            generation: 1,
            engine_ref: None,
        }),
    ];
    events.extend(
        outputs
            .into_iter()
            .enumerate()
            .map(|(n, output)| tool(thread, run, n, output)),
    );
    events.push(LogEvent::RunFinished(goat2_contracts::RunFinished {
        run_id: run.clone(),
        outcome: RunOutcome::Completed,
        stopped_by: None,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    }));
    host.append(thread, events).unwrap();
}

async fn started() -> (tempfile::TempDir, Host, ThreadId) {
    let (dir, host) = super::super::tests::test_host();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap()
        .session_thread_id;
    (dir, host, thread)
}

/// The run's policy stop lines.
fn markers(host: &Host, thread: &ThreadId, run: &RunId) -> Vec<UserNotified> {
    let said = [ReceiptLang::En.policy_stop(), ReceiptLang::Ko.policy_stop()];
    let lines = host.store().read_after(thread, 0).unwrap();
    lines
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::UserNotified(n) if said.contains(&n.text.as_str()) => Some(n),
            _ => None,
        })
        .filter(|n| n.run_id.as_ref() == Some(run))
        .collect()
}

fn nudged(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    let key = format!("guard:fake-async-promise:{run}");
    let lines = host.store().read_after(thread, 0).unwrap();
    lines
        .iter()
        .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id == key))
}

/// The nudge of `run` went through the thread's actor.
async fn until_nudged(host: &Host, thread: &ThreadId, run: &RunId) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !nudged(host, thread, run) {
            // discipline-allow: test-fixed-sleep polls a condition, bounded by the timeout above
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a run under the limit is nudged");
}

const PROMISE: &str = "I'll check later.";

/// A routine GOAT refused three times is not told to try again, and says once why it stopped.
#[tokio::test]
async fn three_refusals_in_one_run_stop_the_retry_nudge_and_leave_one_marker() {
    let (_dir, host, thread) = started().await;
    let run = RunId::new("refused");
    let no = refusal("permission_denied", false);
    write_run(
        &host,
        &thread,
        &run,
        InputSource::System,
        vec![as_error(&no), as_text(&no), no],
    );
    run_finished(&host, &thread, &run, &RunOutcome::Completed, PROMISE);
    check_promise(&host, &thread, &run, PROMISE).await;

    let found = markers(&host, &thread, &run);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, NotifyKind::Notice);
    assert_eq!(found[0].source, Some(NotificationSource::Watchdog));
    assert!(found[0].stall.is_none());
    for hint in ["try again", "another tool instead", "ask me again"] {
        assert!(!found[0].text.contains(hint), "{}", found[0].text);
    }
    // The actor takes nudges in order: once a later run has its own, this one's would be there.
    let later = RunId::new("later");
    write_run(&host, &thread, &later, InputSource::System, vec![]);
    check_promise(&host, &thread, &later, PROMISE).await;
    until_nudged(&host, &thread, &later).await;
    assert!(!nudged(&host, &thread, &run));
    host.shutdown().await;
}

/// Each run counts alone, and only final permission refusals count.
#[tokio::test]
async fn refusals_of_earlier_runs_and_other_failures_do_not_add_up() {
    let (_dir, host, thread) = started().await;
    let no = refusal("permission_denied", false);
    let (first, second, third) = (
        RunId::new("first"),
        RunId::new("second"),
        RunId::new("third"),
    );
    write_run(
        &host,
        &thread,
        &first,
        InputSource::System,
        vec![no.clone(), no.clone()],
    );
    write_run(
        &host,
        &thread,
        &second,
        InputSource::System,
        vec![no.clone(), no.clone()],
    );
    write_run(
        &host,
        &thread,
        &third,
        InputSource::System,
        vec![
            refusal("permission_denied", true),
            refusal("not_found", false),
            json!({"status": "ok", "value": {"error": no["error"].clone()}}),
            cell(&["permission_denied", "not_found"]),
            json!({"status": "ok", "value": {"innerCalls": [
                {"path": "thread.start", "status": "failed", "errorCode": "permission_denied"},
            ]}}),
            no,
        ],
    );
    for run in [&first, &second, &third] {
        run_finished(&host, &thread, run, &RunOutcome::Completed, PROMISE);
        assert!(markers(&host, &thread, run).is_empty(), "{run}");
    }
    check_promise(&host, &thread, &third, PROMISE).await;
    until_nudged(&host, &thread, &third).await;
    host.shutdown().await;
}

/// Calls inside code cells count one by one, and a run someone stopped gets no line.
#[tokio::test]
async fn refused_calls_inside_code_cells_count_and_a_stopped_run_stays_quiet() {
    let (_dir, host, thread) = started().await;
    let two = cell(&["permission_denied", "permission_denied"]);
    let (done, stopped) = (RunId::new("cells"), RunId::new("stopped"));
    for run in [&done, &stopped] {
        let outputs = vec![two.clone(), two.clone()];
        write_run(&host, &thread, run, InputSource::System, outputs);
    }
    run_finished(&host, &thread, &done, &RunOutcome::Completed, "Done.");
    run_finished(&host, &thread, &stopped, &RunOutcome::Interrupted, "");
    assert_eq!(markers(&host, &thread, &done).len(), 1);
    assert!(markers(&host, &thread, &stopped).is_empty());
    host.shutdown().await;
}

/// A path that never refuses for a passing reason counts inside a cell; one that can does not. An
/// answer kept under "output" is read too.
#[tokio::test]
async fn only_paths_with_passing_refusals_are_left_out_of_a_cell() {
    let (_dir, host, thread) = started().await;
    let refused = |path: &str| {
        let call = json!({"path": path, "status": "failed", "errorCode": "permission_denied"});
        json!({"status": "ok", "value": {"innerCalls": [call.clone(), call.clone(), call]}})
    };
    let wrapped =
        json!({"isError": true, "output": refusal("permission_denied", false).to_string()});
    let runs = [
        ("send", vec![refused("thread.send")], 1),
        ("deliver", vec![refused("attachment.deliver")], 0),
        ("device", vec![refused("device.list")], 0),
        (
            "wrapped",
            vec![wrapped.clone(), wrapped.clone(), wrapped],
            1,
        ),
    ];
    for (id, outputs, lines) in runs {
        let run = RunId::new(id);
        write_run(&host, &thread, &run, InputSource::System, outputs);
        run_finished(&host, &thread, &run, &RunOutcome::Completed, "Done.");
        assert_eq!(markers(&host, &thread, &run).len(), lines, "{id}");
    }
    host.shutdown().await;
}

/// A person whose message got no answer hears about the refusals, never "ask me again".
#[tokio::test]
async fn a_person_is_told_why_and_not_to_ask_again() {
    let (_dir, host, thread) = started().await;
    let run = RunId::new("asked");
    let no = refusal("permission_denied", false);
    write_run(
        &host,
        &thread,
        &run,
        InputSource::User,
        vec![no.clone(), no.clone(), no],
    );
    let input = InputId::new("asked-in");
    watch(&host, &thread, &input, ReceiptLang::Ko);
    bind(&host, &run, std::slice::from_ref(&input));
    run_finished(&host, &thread, &run, &RunOutcome::Completed, "NO_REPLY");
    let found = markers(&host, &thread, &run);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, NotifyKind::Result);
    let lines = host.store().read_after(&thread, 0).unwrap();
    let ask_again = ReceiptLang::Ko.session_no_reply();
    assert!(
        !lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::UserNotified(n) if n.text == ask_again))
    );
    assert!(found[0].text.contains("권한"), "{}", found[0].text);
    host.shutdown().await;
}
