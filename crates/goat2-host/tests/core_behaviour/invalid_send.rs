//! P0 "An invalid send argument locks a thread until GOAT restarts" (docs/backlog/P0.md): a send
//! whose mode this build does not know is refused with `invalid_params` before anything is
//! written, from a person (WebSocket `send_input`) or from another thread (MCP `thread.send`),
//! and the thread keeps taking sends. A log write that really fails (I/O) still fences the thread.
//! A queue edit or a request answer too large for the log is refused the same way; an answer is
//! refused before the engine sees it (after that, a refused line would leave the engine and the
//! log disagreeing, and the thread fences).

use super::*;
use goat2_host::api::ThreadSendArgs;

fn refusal_reason(result: &SurfaceResult) -> Option<&str> {
    match result {
        SurfaceResult::Error { error } => Some(error.reason.as_str()),
        _ => None,
    }
}

fn mcp_send(target: &ThreadId, text: &str, mode: InputMode) -> ThreadSendArgs {
    ThreadSendArgs {
        thread_id: target.clone(),
        host: None,
        text: text.into(),
        mode: Some(mode),
        client_request_id: None,
        wait_for_reply: None,
        wait_timeout_ms: None,
        reply_to: None,
        attachments: None,
        purpose: None,
        subject: None,
    }
}

#[tokio::test]
async fn an_unknown_send_mode_is_refused_and_the_thread_keeps_taking_sends() {
    let (t, _fail, fail_type) = flaky_setup(manual()).await;
    let target = start_user_thread(&t, "bm-target", None).await;
    let sender = start_user_thread(&t, "bm-sender", Some("go")).await;
    eventually("sender running", || running(&t, &sender)).await;
    let me = caller(&t, &sender).await;
    let unknown = || InputMode::Unknown("queue".into());

    // A person's send_input with a mode this build does not know.
    let refused = t
        .host
        .command(send_frame(&target, "bm-1", unknown()))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "invalid_params", "{refused:?}");
    assert!(!refused.message.contains("queue"), "{refused:?}");
    // Another thread's thread.send with the same mode.
    let refused = t
        .host
        .mcp()
        .thread_send(&me, mcp_send(&target, "bm-2", unknown()))
        .await;
    assert_eq!(
        refusal_reason(&refused),
        Some("invalid_params"),
        "{refused:?}"
    );
    assert_eq!(
        count(&t, &target, "input.accepted"),
        0,
        "nothing was written"
    );

    // The same thread takes a valid send from both and runs.
    t.host
        .command(send_frame(&target, "bm-3", InputMode::Followup))
        .await
        .unwrap();
    eventually("target runs", || turns_of(&t, &target) == 1).await;
    let sent = t
        .host
        .mcp()
        .thread_send(&me, mcp_send(&target, "bm-4", InputMode::Collect))
        .await;
    assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
    assert_eq!(count(&t, &target, "input.accepted"), 2);

    // A log write that really fails still fences the thread until the host restarts.
    *fail_type.lock().unwrap() = Some("input.accepted");
    let failed = t
        .host
        .command(send_frame(&target, "bm-5", InputMode::Followup))
        .await
        .unwrap_err();
    assert_eq!(failed.reason, "restart_required", "{failed:?}");
    *fail_type.lock().unwrap() = None;
    let fenced = t
        .host
        .command(send_frame(&target, "bm-6", InputMode::Followup))
        .await
        .unwrap_err();
    assert_eq!(fenced.reason, "restart_required", "{fenced:?}");
}

/// Over the log's line limit (64 KB) and under the WebSocket frame limit.
fn oversized() -> String {
    "x".repeat(70 * 1024)
}

/// A person resuming a completed child with a message whose line is over the log's limit (its
/// text alone is under send_input's 64 KB check): refused before the child is registered on the
/// parent again, so neither log changes; a valid resume still works.
#[tokio::test]
async fn a_too_large_resume_of_a_completed_child_changes_neither_log() {
    let t = setup(manual()).await;
    let parent = main_bot(&t);
    send(&t, &parent, "resume-parent", "go", InputMode::Followup).await;
    eventually("parent running", || running(&t, &parent)).await;
    let me = caller(&t, &parent).await;
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    task: "first child run".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    eventually("child running", || running(&t, &child)).await;
    t.fake.finish_turn(&child, "first result");
    let child_running = || {
        t.host
            .store()
            .fold(&parent)
            .is_some_and(|f| f.running_child_ids.contains(&child))
    };
    eventually("first child reported", || !child_running()).await;
    // The child completion wake steers into the running parent; wait for that delivery to settle
    // before snapshotting the parent log length.
    eventually("first child wake steered", || {
        steers_of(&t, &parent) == 1
            && t.host
                .store()
                .fold(&parent)
                .is_some_and(|f| f.queued_inputs.is_empty() && f.pending_steers.is_empty())
    })
    .await;
    let parent_lines = events(&t, &parent).len();
    let child_lines = events(&t, &child).len();
    let resume = |key: &str, text: String| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: child.clone(),
        text,
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    let refused = t
        .host
        .command(resume("resume-big", "x".repeat(65_500)))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "payload_too_large", "{refused:?}");
    assert_eq!(
        events(&t, &parent).len(),
        parent_lines,
        "parent log unchanged"
    );
    assert_eq!(events(&t, &child).len(), child_lines, "child log unchanged");
    assert!(!child_running());
    t.host
        .command(resume("resume-ok", "second child run".into()))
        .await
        .unwrap();
    eventually("child resumed", || running(&t, &child)).await;
    assert!(child_running());
}

#[tokio::test]
async fn a_queue_edit_too_large_for_the_log_is_refused_and_the_thread_keeps_working() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "big-edit", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let input_id = send(&t, &id, "big-edit-q", "queued", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    let edit = |key: &str, text: String| ClientFrame::EditQueued {
        machine: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        input_id: input_id.clone(),
        text,
        expected_queue_revision: None,
    };
    let refused = t
        .host
        .command(edit("big-edit-1", oversized()))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "payload_too_large", "{refused:?}");
    t.host
        .command(edit("big-edit-2", "smaller".into()))
        .await
        .unwrap();
    let queued = t.host.store().fold(&id).unwrap().queued_inputs;
    assert_eq!(queued[0].text, "smaller");
}

#[tokio::test]
async fn an_answer_too_large_for_the_log_is_refused_before_the_engine_sees_it() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "big-answer", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: t.fake.active_turn(&id).unwrap(),
            key: "big-answer-key".into(),
            item_id: None,
            kind: RequestKind::Question,
            summary: "Which one?".into(),
            item: None,
        },
    );
    let question = || {
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .open_requests
            .iter()
            .find(|r| r.kind == RequestKind::Question)
            .map(|r| r.request_id.clone())
    };
    eventually("question open", || question().is_some()).await;
    let answer = |key: &str, text: String| ClientFrame::ResolveRequest {
        machine: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        request_id: question().unwrap(),
        outcome: RequestOutcome::Answered,
        text: Some(text),
        answers: None,
        option_id: None,
    };
    let answered = || {
        t.fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Answer { key, .. } if key == "big-answer-key"))
            .count()
    };
    let refused = t
        .host
        .command(answer("big-answer-1", oversized()))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "payload_too_large", "{refused:?}");
    assert_eq!(answered(), 0, "the engine never saw the answer");
    // Still open and answerable: the engine gets the smaller answer and the log records it.
    t.host
        .command(answer("big-answer-2", "this one".into()))
        .await
        .unwrap();
    assert_eq!(answered(), 1);
    assert!(question().is_none());
}
