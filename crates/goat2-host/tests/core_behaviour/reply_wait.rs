//! Lane goat2_mcp_reply_delivery S1 (docs/lanes/goat2_mcp_reply_delivery.md): a caller that sends to
//! a thread gets the reply to its own message back from `thread.wait` (`afterSeq`, `inputId`,
//! `returnReply`) or in the same `thread.send {waitForReply}` call, with no polling. GOAT 1's CLI
//! waits for the run that carries its own message so another client's message cannot stand in for
//! the reply (apps/server/src/cli/thread.ts:578-652 @916b5ccc1b2).

use super::*;
use goat2_host::api::{ThreadSendArgs, ThreadWaitArgs};

fn send(id: &ThreadId, text: &str, mode: Option<InputMode>) -> ThreadSendArgs {
    ThreadSendArgs {
        thread_id: id.clone(),
        host: None,
        text: text.into(),
        mode,
        client_request_id: None,
        wait_for_reply: None,
        wait_timeout_ms: None,
        reply_to: None,
        attachments: None,
        purpose: None,
        subject: None,
    }
}

fn reply_args(id: &ThreadId, after: Option<u64>, input: Option<&str>, ms: u64) -> ThreadWaitArgs {
    ThreadWaitArgs {
        thread_id: id.clone(),
        timeout_ms: Some(ms),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: after,
        input_id: input.map(goat2_contracts::InputId::new),
        return_reply: Some(true),
    }
}

fn ok(result: SurfaceResult) -> serde_json::Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("not ok: {other:?}"),
    }
}

fn refused(result: SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("not refused: {other:?}"),
    }
}

fn accepted_seq(t: &T, id: &ThreadId, input: &str) -> u64 {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::InputAccepted(a) if a.input_id.as_str() == input => Some(l.seq),
            _ => None,
        })
        .expect("input accepted")
}

fn last_seq(t: &T, id: &ThreadId) -> u64 {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .last()
        .map_or(0, |l| l.seq)
}

async fn next_turn(t: &T, id: &ThreadId, after: &str) -> String {
    eventually("the next run starts", || {
        t.fake.active_turn(id).is_some_and(|turn| turn != after)
    })
    .await;
    t.fake.active_turn(id).unwrap()
}

/// Two callers send to a thread busy with a person's run: each gets the reply to its own message,
/// never the person's run that ended first, nor the other caller's.
#[tokio::test]
async fn each_caller_gets_the_reply_to_its_own_send_and_not_the_run_in_front() {
    let t = setup(manual()).await;
    // Queue each caller's message as a distinct follow-up run (MCP sends steer when active
    // steering is supported, degrading to Followup on engines without steering).
    t.fake.without_steering();
    let b = start_user_thread(&t, "rw-b", Some("the person's question")).await;
    let a = start_user_thread(&t, "rw-a", Some("a works")).await;
    let c = start_user_thread(&t, "rw-c", Some("c works")).await;
    for id in [&a, &b, &c] {
        eventually("running", || running(&t, id)).await;
    }
    let (me_a, me_c) = (caller(&t, &a).await, caller(&t, &c).await);
    let first_turn = t.fake.active_turn(&b).unwrap();

    let sent_a = ok(t
        .host
        .mcp()
        .thread_send(&me_a, send(&b, "from a", Some(InputMode::Followup)))
        .await);
    let input_a = sent_a["inputId"].as_str().unwrap().to_owned();
    let baseline_a = sent_a["baselineSeq"].as_u64().expect("baselineSeq");
    assert_eq!(baseline_a + 1, accepted_seq(&t, &b, &input_a), "{sent_a}");

    let host = t.host.clone();
    let (me, b2, input) = (me_a.clone(), b.clone(), input_a.clone());
    let wait_a = tokio::spawn(async move {
        host.mcp()
            .thread_wait(&me, reply_args(&b2, Some(baseline_a), Some(&input), 20_000))
            .await
    });
    let host = t.host.clone();
    let (me, b2) = (me_c.clone(), b.clone());
    let wait_any = tokio::spawn(async move {
        host.mcp()
            .thread_wait(&me, reply_args(&b2, Some(baseline_a), None, 20_000))
            .await
    });

    assert!(t.fake.finish_turn(&b, "answer to the person"));
    let second_turn = next_turn(&t, &b, &first_turn).await;
    let sent_c = ok(t
        .host
        .mcp()
        .thread_send(&me_c, send(&b, "from c", Some(InputMode::Followup)))
        .await);
    let input_c = sent_c["inputId"].as_str().unwrap().to_owned();
    let baseline_c = sent_c["baselineSeq"].as_u64().expect("baselineSeq");
    assert!(t.fake.finish_turn(&b, "answer to a"));
    next_turn(&t, &b, &second_turn).await;
    assert!(t.fake.finish_turn(&b, "answer to c"));

    let got_a = ok(wait_a.await.unwrap());
    assert_eq!(got_a["outcome"], "replied", "{got_a}");
    assert_eq!(got_a["replyText"], "answer to a", "{got_a}");
    assert_eq!(got_a["inputId"], input_a.as_str());
    assert_eq!(got_a["runOutcome"], "completed");
    assert!(got_a["nextAfterSeq"].as_u64().unwrap() > baseline_a);
    assert!(got_a["replySeq"].as_u64().unwrap() < got_a["nextAfterSeq"].as_u64().unwrap());

    // Without inputId the first run end after afterSeq answers: the person's run.
    let got_any = ok(wait_any.await.unwrap());
    assert_eq!(got_any["replyText"], "answer to the person", "{got_any}");

    // C's run has already ended: the wait finds it in the log at once.
    let got_c = ok(t
        .host
        .mcp()
        .thread_wait(
            &me_c,
            reply_args(&b, Some(baseline_c), Some(&input_c), 1_000),
        )
        .await);
    assert_eq!(got_c["outcome"], "replied", "{got_c}");
    assert_eq!(got_c["replyText"], "answer to c", "{got_c}");
}

/// `waitForReply` sends and returns the reply to that message in one call; `waitTimeoutMs` alone is
/// refused before anything is sent.
#[tokio::test]
async fn send_with_wait_for_reply_returns_the_reply_in_the_same_call() {
    let t = setup(manual()).await;
    let b = start_user_thread(&t, "rw2-b", None).await;
    let a = start_user_thread(&t, "rw2-a", Some("a works")).await;
    eventually("a running", || running(&t, &a)).await;
    let me = caller(&t, &a).await;

    let bad = t
        .host
        .mcp()
        .thread_send(
            &me,
            ThreadSendArgs {
                wait_timeout_ms: Some(10),
                ..send(&b, "never sent", None)
            },
        )
        .await;
    assert_eq!(refused(bad), "invalid_params");
    assert!(
        !events(&t, &b)
            .iter()
            .any(|e| matches!(e, LogEvent::InputAccepted(_))),
        "a refused send wrote nothing"
    );

    let host = t.host.clone();
    let (me2, b2) = (me.clone(), b.clone());
    let sent = tokio::spawn(async move {
        host.mcp()
            .thread_send(
                &me2,
                ThreadSendArgs {
                    wait_for_reply: Some(true),
                    wait_timeout_ms: Some(20_000),
                    ..send(&b2, "please answer", None)
                },
            )
            .await
    });
    eventually("b running", || running(&t, &b)).await;
    assert!(t.fake.finish_turn(&b, "here is the answer"));
    let value = ok(sent.await.unwrap());
    let reply = &value["reply"];
    assert_eq!(reply["outcome"], "replied", "{value}");
    assert_eq!(reply["replyText"], "here is the answer", "{value}");
    assert_eq!(reply["inputId"], value["inputId"], "{value}");
    assert!(reply["nextAfterSeq"].as_u64().unwrap() > value["baselineSeq"].as_u64().unwrap());
    assert!(value.get("replyUnavailable").is_none(), "{value}");
}

/// The other outcomes: a request on the run is `needs_human`, a timeout is `still_running` with
/// the same cursor, a thread with nothing running is `idle`, and reply arguments do not mix
/// with `runId`.
#[tokio::test]
async fn reply_waits_report_needs_human_still_running_and_idle() {
    let t = setup(manual()).await;
    let b = start_user_thread(&t, "rw3-b", Some("question")).await;
    let a = start_user_thread(&t, "rw3-a", Some("a works")).await;
    let quiet = start_user_thread(&t, "rw3-quiet", None).await;
    eventually("a running", || running(&t, &a)).await;
    eventually("b running", || running(&t, &b)).await;
    let me = caller(&t, &a).await;
    let after = last_seq(&t, &b);

    let still = ok(t
        .host
        .mcp()
        .thread_wait(&me, reply_args(&b, Some(after), None, 50))
        .await);
    assert_eq!(still["outcome"], "still_running", "{still}");
    assert_eq!(still["nextAfterSeq"], after);

    assert!(t.fake.emit(
        &b,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: t.fake.active_turn(&b).unwrap(),
            key: "rw3-approval".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "May I run it?".into(),
            item: None,
        },
    ));
    let asks = ok(t
        .host
        .mcp()
        .thread_wait(&me, reply_args(&b, Some(after), None, 10_000))
        .await);
    assert_eq!(asks["outcome"], "needs_human", "{asks}");
    assert!(asks["requestId"].is_string(), "{asks}");
    assert!(asks["nextAfterSeq"].as_u64().unwrap() > after, "{asks}");

    let idle = ok(t
        .host
        .mcp()
        .thread_wait(
            &me,
            ThreadWaitArgs {
                after_seq: None,
                ..reply_args(&quiet, None, None, 5_000)
            },
        )
        .await);
    assert_eq!(idle["outcome"], "idle", "{idle}");

    let mixed = t
        .host
        .mcp()
        .thread_wait(
            &me,
            ThreadWaitArgs {
                run_id: Some(goat2_contracts::RunId::new("run_x")),
                ..reply_args(&b, Some(after), None, 50)
            },
        )
        .await;
    assert_eq!(refused(mixed), "invalid_params");
}

/// Review round 1 P1: a queue held by a person's Stop is not busy, but the message in it has not
/// run: the wait for its reply goes on (`still_running` at the timeout), never `idle`.
#[tokio::test]
async fn a_message_in_a_held_queue_is_not_idle() {
    let t = setup(manual()).await;
    // Queue the MCP follow-up behind B's active run so Stop holds it in `queued_inputs`.
    t.fake.without_steering();
    let b = start_user_thread(&t, "rw4-b", Some("first")).await;
    let a = start_user_thread(&t, "rw4-a", Some("a works")).await;
    eventually("a running", || running(&t, &a)).await;
    eventually("b running", || running(&t, &b)).await;
    let me = caller(&t, &a).await;
    let sent = ok(t
        .host
        .mcp()
        .thread_send(&me, send(&b, "from a", Some(InputMode::Followup)))
        .await);
    let input = sent["inputId"].as_str().unwrap().to_owned();
    let baseline = sent["baselineSeq"].as_u64().unwrap();
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "rw4-stop".into(),
            thread_id: b.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("b stopped", || !running(&t, &b)).await;
    // Only A (running) is busy: B's held queue is not.
    eventually("b's held queue is not busy", || t.host.busy_threads() == 1).await;
    assert_eq!(t.host.store().fold(&b).unwrap().queued_inputs.len(), 1);

    let mine = ok(t
        .host
        .mcp()
        .thread_wait(&me, reply_args(&b, Some(baseline), Some(&input), 300))
        .await);
    assert_eq!(mine["outcome"], "still_running", "{mine}");
    assert_eq!(mine["nextAfterSeq"], baseline, "{mine}");
    let any = ok(t
        .host
        .mcp()
        .thread_wait(&me, reply_args(&b, Some(last_seq(&t, &b)), None, 300))
        .await);
    assert_eq!(any["outcome"], "still_running", "{any}");
}
