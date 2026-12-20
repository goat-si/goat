//! Thread title regeneration on the fake engine (P5-T title job, src/thread_actions/title.rs;
//! lane C C5-7 regenerate_thread_title; v1 ThreadTitleRegenerationService.ts).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, ModelSelection, ThreadCard, ThreadId, ThreadKind, TitleRegenerationOutcome,
    TitleSource,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::thread_actions::title::{
    ALREADY_PENDING, GENERATION_FAILED, NO_MESSAGES, TIMED_OUT,
};

struct T {
    host: Host,
    fake: FakeEngine,
    _dir: tempfile::TempDir,
}

async fn open(deadline: Duration) -> T {
    open_in(tempfile::tempdir().unwrap(), deadline).await
}

/// A host on `dir`, starting with the threads the store settled at open (a restart).
async fn open_in(dir: tempfile::TempDir, deadline: Duration) -> T {
    let (store, report) = LaneAStore::open(dir.path()).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let fake = FakeEngine::new(FakeScript::default());
    let opts = HostOptions {
        title_deadline: deadline,
        memory_sample: Duration::from_secs(3600),
        auto_settle_after: None,
        ..HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            "/tmp".into(),
        )
    };
    let host = Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    T {
        host,
        fake,
        _dir: dir,
    }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            // Only a hang guard: what is awaited is an event, never a time.
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn start_thread(t: &T, key: &str, text: Option<&str>) -> ThreadId {
    t.host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: text.map(str::to_owned),
            mode: None,
            side_chat_of: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap()
}

fn card(t: &T, id: &ThreadId) -> ThreadCard {
    t.host.store().card(id).unwrap()
}

fn regenerate_frame(key: &str, id: &ThreadId) -> ClientFrame {
    serde_json::from_value(serde_json::json!({
        "type": "regenerate_thread_title", "reqId": "r", "clientRequestId": key, "threadId": id
    }))
    .unwrap()
}

/// A thread with one finished run: the person's message and the fake's answer.
async fn answered_thread(t: &T, key: &str) -> ThreadId {
    let id = start_thread(t, key, Some("the sidebar flickers when I switch threads")).await;
    eventually("the run finishes", || {
        card(t, &id).latest_run_completed_at.is_some()
    })
    .await;
    id
}

fn outcome(t: &T, id: &ThreadId) -> Option<(TitleRegenerationOutcome, Option<String>)> {
    card(t, id)
        .last_title_regeneration
        .map(|r| (r.outcome, r.message))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regenerate_renames_from_the_thread_with_the_background_model() {
    let t = open(Duration::from_secs(10)).await;
    let id = answered_thread(&t, "renames").await;
    t.fake.set_text_answer(
        Some(Ok(serde_json::json!({"title": "Sidebar Flicker on Thread Switch", "needsRefinement": false}))),
        Duration::from_millis(200),
    );
    t.host
        .command(regenerate_frame("regen-1", &id))
        .await
        .unwrap();
    // The request is on the card when the command answers (lane C: pending before command_result).
    assert!(card(&t, &id).title_regeneration.is_some());
    eventually("the completion", || outcome(&t, &id).is_some()).await;
    let done = card(&t, &id);
    assert_eq!(
        outcome(&t, &id),
        Some((TitleRegenerationOutcome::Renamed, None))
    );
    assert_eq!(done.title, "Sidebar Flicker on Thread Switch");
    assert_eq!(done.title_source, Some(TitleSource::Auto));
    assert!(done.title_regeneration.is_none());
    // v1's default background model and effort, the thread's messages and its previous title.
    let call = t
        .fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::GenerateText {
                thread_id,
                model,
                reasoning_effort,
                prompt,
            } => Some((thread_id, model, reasoning_effort, prompt)),
            _ => None,
        })
        .expect("generate_text called");
    assert_eq!(call.0.as_ref(), Some(&id));
    assert_eq!(call.1, "gpt-6-luna");
    assert_eq!(call.2.as_deref(), Some("low"));
    assert!(
        call.3
            .starts_with("Regenerate the title for an existing GOAT thread"),
        "{}",
        call.3
    );
    assert!(
        call.3.contains("The previous title was \"renames\"."),
        "{}",
        call.3
    );
    assert!(
        call.3.contains(
            "Thread contents:\nUSER:\nthe sidebar flickers when I switch threads\n\nASSISTANT:\n"
        ),
        "{}",
        call.3
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_request_is_refused_while_the_first_runs_and_a_rename_meanwhile_wins() {
    let t = open(Duration::from_secs(10)).await;
    let id = answered_thread(&t, "pending").await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Generated Title", "needsRefinement": false}),
        )),
        Duration::from_millis(400),
    );
    t.host
        .command(regenerate_frame("regen-a", &id))
        .await
        .unwrap();
    let refused = t
        .host
        .command(regenerate_frame("regen-b", &id))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert_eq!(refused.message, ALREADY_PENDING);
    // The person renames while the model works: their title stays.
    let rename: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "rename_thread", "reqId": "r", "clientRequestId": "rename", "threadId": id, "title": "My Own Title"
    }))
    .unwrap();
    t.host.command(rename).await.unwrap();
    eventually("the completion", || outcome(&t, &id).is_some()).await;
    assert_eq!(
        outcome(&t, &id),
        Some((TitleRegenerationOutcome::Unchanged, None))
    );
    assert_eq!(card(&t, &id).title, "My Own Title");
    assert!(card(&t, &id).title_regeneration.is_none());
    // Once done, a new request is taken.
    t.host
        .command(regenerate_frame("regen-c", &id))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failures_are_fixed_sentences_on_the_card_never_thread_errors() {
    // A deadline no answer here comes near, so a loaded machine never turns these cases into a
    // timeout; the deadline itself is tested below on its own host with the answer held.
    let t = open(Duration::from_secs(10)).await;
    let id = answered_thread(&t, "failures").await;
    let status = card(&t, &id).status;

    // A driver error (its text stays in the host log).
    t.fake
        .set_text_answer(Some(Err("codex: secret detail".into())), Duration::ZERO);
    t.host.command(regenerate_frame("f-1", &id)).await.unwrap();
    eventually("failed", || outcome(&t, &id).is_some()).await;
    assert_eq!(
        outcome(&t, &id),
        Some((
            TitleRegenerationOutcome::Failed,
            Some(GENERATION_FAILED.into())
        ))
    );

    // An answer that does not match the schema.
    t.fake
        .set_text_answer(Some(Ok(serde_json::json!({"title": 7}))), Duration::ZERO);
    t.host.command(regenerate_frame("f-2", &id)).await.unwrap();
    eventually("failed again", || {
        card(&t, &id).title_regeneration.is_none()
            && card(&t, &id)
                .last_title_regeneration
                .as_ref()
                .is_some_and(|r| r.request_id.as_str() != "")
    })
    .await;
    assert_eq!(
        outcome(&t, &id),
        Some((
            TitleRegenerationOutcome::Failed,
            Some(GENERATION_FAILED.into())
        ))
    );

    // The deadline: the answer is held, so the job's deadline is the only way the call can end.
    let short = open(Duration::from_millis(300)).await;
    let late = answered_thread(&short, "deadline").await;
    short.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Late", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    short.fake.hold_text();
    short
        .host
        .command(regenerate_frame("f-3", &late))
        .await
        .unwrap();
    eventually("timed out", || {
        card(&short, &late).title_regeneration.is_none()
            && outcome(&short, &late).is_some_and(|(_, m)| m.as_deref() == Some(TIMED_OUT))
    })
    .await;
    assert_eq!(card(&short, &late).title, "deadline");
    short.fake.release_text();
    assert_eq!(card(&t, &id).title, "failures");
    assert_eq!(
        card(&t, &id).status,
        status,
        "a title failure never touches the thread's status"
    );

    // A model answering "New thread" or the same title changes nothing.
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "New thread", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    t.host.command(regenerate_frame("f-4", &id)).await.unwrap();
    eventually("unchanged", || {
        card(&t, &id).title_regeneration.is_none()
            && outcome(&t, &id).is_some_and(|(o, _)| o == TitleRegenerationOutcome::Unchanged)
    })
    .await;
    assert_eq!(card(&t, &id).title, "failures");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_without_messages_or_a_provider_without_text_generation_fails_plainly() {
    let t = open(Duration::from_secs(10)).await;
    let empty = start_thread(&t, "empty", None).await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "X", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    t.host
        .command(regenerate_frame("e-1", &empty))
        .await
        .unwrap();
    eventually("failed", || outcome(&t, &empty).is_some()).await;
    assert_eq!(
        outcome(&t, &empty),
        Some((TitleRegenerationOutcome::Failed, Some(NO_MESSAGES.into())))
    );

    let id = answered_thread(&t, "unsupported").await;
    t.fake.set_text_answer(None, Duration::ZERO);
    t.host.command(regenerate_frame("u-1", &id)).await.unwrap();
    eventually("failed", || outcome(&t, &id).is_some()).await;
    assert_eq!(
        outcome(&t, &id),
        Some((
            TitleRegenerationOutcome::Failed,
            Some(GENERATION_FAILED.into())
        ))
    );

    let missing = t
        .host
        .command(regenerate_frame("m-1", &ThreadId::new("thr_missing")))
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "thread_not_found");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn titles_run_one_at_a_time_and_never_hold_up_a_thread_start() {
    let t = open(Duration::from_secs(10)).await;
    let a = answered_thread(&t, "first").await;
    let b = answered_thread(&t, "second").await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Generated", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    // Decided by event order, never by elapsed time (AGENTS.md 2026-11-30): the first title is
    // held inside its provider call until the end.
    t.fake.hold_text();
    t.host.command(regenerate_frame("one-a", &a)).await.unwrap();
    t.host.command(regenerate_frame("one-b", &b)).await.unwrap();
    eventually("one generation started", || text_calls(&t).len() == 1).await;
    // A new thread starts and finishes its run while a title is held: a run never waits for one.
    let c = answered_thread(&t, "third").await;
    assert!(card(&t, &c).title_regeneration.is_none());
    assert!(
        outcome(&t, &a).is_none() && outcome(&t, &b).is_none(),
        "the title was still held when the run finished"
    );
    // One at a time: while the first is held the second never reached the provider.
    assert_eq!(text_calls(&t).len(), 1, "the two generations overlapped");
    t.fake.release_text();
    eventually("both titles", || {
        outcome(&t, &a).is_some() && outcome(&t, &b).is_some()
    })
    .await;
    assert_eq!(text_calls(&t).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_pending_at_a_restart_ends_once_as_failed() {
    // Lane C C5-7: the store settles a pending request at the next start; the host writes no
    // second completion and the job that was in flight is gone.
    let t = open(Duration::from_secs(60)).await;
    let id = answered_thread(&t, "restart").await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Never Written", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    // Held until after the restart.
    t.fake.hold_text();
    t.host
        .command(regenerate_frame("restart-1", &id))
        .await
        .unwrap();
    assert!(card(&t, &id).title_regeneration.is_some());
    eventually("generation started", || {
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::GenerateText { .. }))
    })
    .await;
    t.host.shutdown().await;
    let T {
        host,
        fake: old_fake,
        _dir: dir,
    } = t;
    drop(host);
    let t = open_in(dir, Duration::from_secs(60)).await;
    // The old generation's answer arrives only now: its job ended with its host, so nothing is
    // written.
    old_fake.release_text();
    let after = card(&t, &id);
    assert!(after.title_regeneration.is_none());
    assert_eq!(after.title, "restart");
    assert_eq!(
        outcome(&t, &id),
        Some((
            TitleRegenerationOutcome::Failed,
            Some("The host restarted before the title was generated.".into())
        ))
    );
    // Give a stray job time to write after the release, then count the completions: exactly one.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let completions = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter(|l| matches!(&l.event, goat2_contracts::LogEvent::ThreadChanged(c) if c.last_title_regeneration.is_some()))
        .count();
    assert_eq!(completions, 1);
}

fn frame(v: serde_json::Value) -> ClientFrame {
    serde_json::from_value(v).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_context_follows_delivery_with_queued_edits_and_without_cancelled_inputs() {
    let t = open(Duration::from_secs(10)).await;
    t.fake.set_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let id = start_thread(&t, "order", Some("first ask")).await;
    eventually("run 1", || {
        card(&t, &id).status == goat2_contracts::ThreadStatus::Running
    })
    .await;
    let send = |key: &str, text: &str| {
        frame(
            serde_json::json!({"type": "send_input", "reqId": "r", "clientRequestId": key,
            "threadId": id, "text": text, "mode": "followup"}),
        )
    };
    t.host.command(send("q-2", "second ask")).await.unwrap();
    t.host.command(send("q-3", "dropped ask")).await.unwrap();
    let queued = t.host.store().fold(&id).unwrap().queued_inputs;
    assert_eq!(queued.len(), 2);
    let (second, dropped) = (queued[0].input_id.clone(), queued[1].input_id.clone());
    t.host
        .command(frame(
            serde_json::json!({"type": "edit_queued", "reqId": "r", "clientRequestId": "e-2",
            "threadId": id, "inputId": second, "text": "second ask (edited)"}),
        ))
        .await
        .unwrap();
    t.host
        .command(frame(
            serde_json::json!({"type": "cancel_queued", "reqId": "r", "clientRequestId": "c-3",
            "threadId": id, "inputId": dropped}),
        ))
        .await
        .unwrap();
    assert!(t.fake.finish_turn(&id, "first answer"));
    eventually("run 2", || {
        t.host.store().fold(&id).unwrap().queued_inputs.is_empty()
            && card(&t, &id).status == goat2_contracts::ThreadStatus::Running
    })
    .await;
    assert!(t.fake.finish_turn(&id, "second answer"));
    eventually("idle", || {
        card(&t, &id).status != goat2_contracts::ThreadStatus::Running
    })
    .await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Ordered", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    t.host
        .command(regenerate_frame("order-1", &id))
        .await
        .unwrap();
    eventually("done", || outcome(&t, &id).is_some()).await;
    let prompt = t
        .fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::GenerateText { prompt, .. } => Some(prompt),
            _ => None,
        })
        .unwrap();
    assert!(
        prompt.contains("Thread contents:\nUSER:\nfirst ask\n\nASSISTANT:\nfirst answer\n\nUSER:\nsecond ask (edited)\n\nASSISTANT:\nsecond answer"),
        "{prompt}"
    );
    assert!(!prompt.contains("dropped ask"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_back_to_the_old_title_while_the_job_runs_still_wins() {
    let t = open(Duration::from_secs(10)).await;
    let id = answered_thread(&t, "back").await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Generated", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    t.fake.hold_text();
    t.host.command(regenerate_frame("b-1", &id)).await.unwrap();
    for (key, title) in [("r-b", "Something Else"), ("r-a", "back")] {
        t.host
            .command(frame(
                serde_json::json!({"type": "rename_thread", "reqId": "r", "clientRequestId": key,
                "threadId": id, "title": title}),
            ))
            .await
            .unwrap();
    }
    t.fake.release_text();
    eventually("done", || outcome(&t, &id).is_some()).await;
    assert_eq!(
        outcome(&t, &id),
        Some((TitleRegenerationOutcome::Unchanged, None))
    );
    assert_eq!(card(&t, &id).title, "back");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_panicking_generation_settles_as_failed_and_an_orphaned_request_is_settled_by_the_next() {
    let t = open(Duration::from_secs(10)).await;
    let id = answered_thread(&t, "panic").await;
    t.fake.panic_text(true);
    t.host.command(regenerate_frame("p-1", &id)).await.unwrap();
    eventually("settled", || outcome(&t, &id).is_some()).await;
    assert_eq!(
        outcome(&t, &id),
        Some((
            TitleRegenerationOutcome::Failed,
            Some(GENERATION_FAILED.into())
        ))
    );
    assert!(card(&t, &id).title_regeneration.is_none());
    t.fake.panic_text(false);

    // A pending request whose job is gone (as when its completion could not be saved) does not
    // block the next one: it is settled as failed in the new request's write.
    let orphan = goat2_contracts::RequestId::new("title_orphan");
    t.host
        .store()
        .append(
            &id,
            vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    title_regeneration: Some(goat2_contracts::TitleRegeneration {
                        request_id: orphan.clone(),
                        started_at: "2026-11-30T00:00:00.000Z".into(),
                    }),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "After Orphan", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    t.host.command(regenerate_frame("p-2", &id)).await.unwrap();
    eventually("renamed", || card(&t, &id).title == "After Orphan").await;
    let settled: Vec<_> = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            goat2_contracts::LogEvent::ThreadChanged(c) => c.last_title_regeneration,
            _ => None,
        })
        .filter(|r| r.request_id == orphan)
        .collect();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].outcome, TitleRegenerationOutcome::Failed);
}

/// The unbounded reference for the bounded read: every line forward, delivery order.
fn all_messages(
    t: &T,
    id: &ThreadId,
) -> Vec<goat2_host::thread_actions::title_prompt::TitleMessage> {
    use goat2_contracts::{DeliveryOutcome, InputSource, LogEvent, TurnItemBody};
    use goat2_host::thread_actions::title_prompt::{Role, TitleMessage};
    let mut out = Vec::new();
    let mut queued = std::collections::HashMap::new();
    for line in t.host.store().read_after(id, 0).unwrap() {
        match line.event {
            LogEvent::InputAccepted(i) if i.from == InputSource::User => {
                queued.insert(i.input_id, i.text);
            }
            LogEvent::InputChanged(c) => {
                if let (Some(t), Some(text)) = (queued.get_mut(&c.input_id), c.text) {
                    *t = text;
                }
            }
            LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
                if let Some(text) = queued.remove(&d.input_id) {
                    out.push(TitleMessage {
                        role: Role::User,
                        text,
                        attachments: vec![],
                    });
                }
            }
            LogEvent::ItemCompleted(done) => {
                if let TurnItemBody::AssistantMessage {
                    text,
                    streaming: false,
                    ..
                } = done.item.body
                {
                    out.push(TitleMessage {
                        role: Role::Assistant,
                        text,
                        attachments: vec![],
                    });
                }
            }
            _ => {}
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_thread_is_read_in_a_few_pages_and_titled_as_from_the_whole_log() {
    use goat2_host::thread_actions::title::title_messages;
    use goat2_host::thread_actions::title_prompt::format_thread_title_context;
    let t = open(Duration::from_secs(10)).await;
    t.fake.set_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let id = start_thread(&t, "long", Some("first ask: the sidebar flickers")).await;
    let running = |t: &T| card(t, &id).status == goat2_contracts::ThreadStatus::Running;
    eventually("run 0", || {
        t.fake
            .finish_turn(&id, &format!("answer 0 {}", "a".repeat(3_000)))
    })
    .await;
    for i in 1..=600 {
        eventually("idle", || !running(&t)).await;
        t.host
            .command(serde_json::from_value(serde_json::json!({"type": "send_input", "reqId": "r",
                "clientRequestId": format!("ask-{i}"), "threadId": id, "text": format!("ask {i}: {}", "y".repeat(40)), "mode": "followup"})).unwrap())
            .await
            .unwrap();
        eventually("run", || {
            t.fake
                .finish_turn(&id, &format!("answer {i} {}", "x".repeat(3_000)))
        })
        .await;
    }
    eventually("idle", || !running(&t)).await;
    let end = card(&t, &id).applied_seq + 1;
    let store = t.host.store().clone();
    let mut pages = 0;
    let bounded = title_messages(
        |before, limit| {
            pages += 1;
            store.read_page(&id, before, limit)
        },
        |blob| store.read_blob(&id, blob),
        end,
    )
    .unwrap();
    let reference = all_messages(&t, &id);
    assert_eq!(
        format_thread_title_context(&bounded),
        format_thread_title_context(&reference)
    );
    assert!(
        format_thread_title_context(&bounded).contains("USER:\nfirst ask: the sidebar flickers")
    );
    let total_pages = (end as usize).div_ceil(512);
    assert!(pages < total_pages, "read {pages} of {total_pages} pages");
    assert!(bounded.len() < reference.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bounded_read_matches_the_full_build_for_blank_padded_and_empty_answers_and_short_pages()
 {
    use goat2_host::thread_actions::title::title_messages;
    use goat2_host::thread_actions::title_prompt::format_thread_title_context;
    let t = open(Duration::from_secs(10)).await;
    t.fake.set_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let id = start_thread(&t, "odd", Some("first ask: the sidebar flickers")).await;
    let running = |t: &T| card(t, &id).status == goat2_contracts::ThreadStatus::Running;
    // An answer padded with more than 8 000 blank units on each side.
    let padded = format!("{}real answer{}", " ".repeat(9_000), " ".repeat(9_000));
    eventually("run 0", || t.fake.finish_turn(&id, &padded)).await;
    // Many runs whose answers are empty: the formatter drops them, so they must not end the scan.
    for i in 1..=300 {
        eventually("idle", || !running(&t)).await;
        t.host
            .command(serde_json::from_value(serde_json::json!({"type": "send_input", "reqId": "r",
                "clientRequestId": format!("odd-{i}"), "threadId": id, "text": format!("ask {i}: {}", "y".repeat(40)), "mode": "followup"})).unwrap())
            .await
            .unwrap();
        eventually("run", || t.fake.finish_turn(&id, "")).await;
    }
    eventually("idle", || !running(&t)).await;
    let end = card(&t, &id).applied_seq + 1;
    let store = t.host.store().clone();
    let reference = format_thread_title_context(&all_messages(&t, &id));
    assert!(reference.contains("ASSISTANT:\nreal answer"), "{reference}");
    let bounded = title_messages(
        |b, l| store.read_page(&id, b, l),
        |blob| store.read_blob(&id, blob),
        end,
    )
    .unwrap();
    assert_eq!(format_thread_title_context(&bounded), reference);
    // A store page cut short by its byte limit (here: at most 7 lines per read) leaves no gap.
    let short = title_messages(
        |b, l| {
            let (mut lines, more) = store.read_page(&id, b, l)?;
            let cut = lines.len().saturating_sub(7);
            let more = more || cut > 0;
            lines.drain(..cut);
            Ok((lines, more))
        },
        |blob| store.read_blob(&id, blob),
        end,
    )
    .unwrap();
    assert_eq!(format_thread_title_context(&short), reference);
}

/// A thread started without a title (the host seeds it from the first message, as the composer
/// does), so the automatic first-message title runs.
async fn start_untitled(t: &T, key: &str, text: &str) -> ThreadId {
    t.host
        .command(serde_json::from_value(serde_json::json!({
            "type": "start_thread", "reqId": format!("r-{key}"), "clientRequestId": key, "kind": "user",
            "modelSelection": {"instanceId": "codex", "model": "test-model"}, "cwd": "/tmp", "text": text
        })).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap()
}

/// The background-model calls for titles (a completed run's next-prompt suggestion call is not one).
fn text_calls(t: &T) -> Vec<String> {
    t.fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::GenerateText { prompt, .. }
                if !prompt.starts_with("Predict the next message ") =>
            {
                Some(prompt)
            }
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_message_titles_an_untitled_thread_and_an_explicit_title_is_kept() {
    let t = open(Duration::from_secs(10)).await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Sidebar Flicker", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    let id = start_untitled(&t, "auto", "the sidebar flickers when I switch threads").await;
    eventually("titled", || card(&t, &id).title == "Sidebar Flicker").await;
    assert_eq!(card(&t, &id).title_source, Some(TitleSource::Auto));
    assert_eq!(
        outcome(&t, &id),
        Some((TitleRegenerationOutcome::Renamed, None))
    );
    let prompts = text_calls(&t);
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].starts_with(
            "Generate a title that will help the user recognize this GOAT thread weeks later."
        ),
        "{}",
        prompts[0]
    );
    assert!(
        prompts[0].ends_with("User message:\nthe sidebar flickers when I switch threads"),
        "{}",
        prompts[0]
    );
    // A title chosen at the start (not the first message's seed) is kept: no generation.
    let _kept = start_thread(&t, "chosen-title", Some("another ask")).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(text_calls(&t).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_s_rename_before_the_first_title_arrives_is_kept() {
    let t = open(Duration::from_secs(10)).await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Generated", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    t.fake.hold_text();
    let id = start_untitled(&t, "person", "fix the login page").await;
    eventually("generation started", || !text_calls(&t).is_empty()).await;
    t.host
        .command(
            serde_json::from_value(serde_json::json!({"type": "rename_thread", "reqId": "r",
            "clientRequestId": "rn", "threadId": id, "title": "Login Work"}))
            .unwrap(),
        )
        .await
        .unwrap();
    t.fake.release_text();
    eventually("done", || outcome(&t, &id).is_some()).await;
    assert_eq!(
        outcome(&t, &id),
        Some((TitleRegenerationOutcome::Unchanged, None))
    );
    assert_eq!(card(&t, &id).title, "Login Work");
    assert_eq!(card(&t, &id).title_source, Some(TitleSource::Person));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_title_is_tried_three_times_then_fails_quietly() {
    let t = open(Duration::from_secs(30)).await;
    t.fake
        .set_text_answer(Some(Err("codex: unavailable".into())), Duration::ZERO);
    // Timed from before the request: the job's 2 s and 4 s waits are then a lower bound however
    // slowly the start returns; the upper bound only catches a hang.
    let start = Instant::now();
    let id = start_untitled(&t, "retry", "plan the release").await;
    let status = card(&t, &id).status;
    while outcome(&t, &id).is_none() {
        assert!(start.elapsed() < Duration::from_secs(60), "no completion");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(text_calls(&t).len(), 3, "v1 retries an initial title twice");
    assert!(
        start.elapsed() >= Duration::from_secs(6),
        "2 s and 4 s apart"
    );
    assert_eq!(
        outcome(&t, &id),
        Some((
            TitleRegenerationOutcome::Failed,
            Some(GENERATION_FAILED.into())
        ))
    );
    assert_eq!(card(&t, &id).title, "plan the release");
    let _ = status;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_first_title_is_tried_once() {
    // Review cc-01 P3 on 93fa2a1ed4 / lane E: v1 never retries an auth, permission or quota
    // refusal; the title fails at once with the fixed sentence.
    let t = open(Duration::from_secs(30)).await;
    t.fake.set_text_result(
        Some(Err(goat2_engine_api::EngineError::Refused {
            reason: goat2_engine_api::RefusalReason::Auth,
            message: "not signed in".into(),
        })),
        Duration::ZERO,
    );
    let id = start_untitled(&t, "refused", "plan the release").await;
    eventually("done", || outcome(&t, &id).is_some()).await;
    assert_eq!(text_calls(&t).len(), 1, "a refusal is not retried");
    assert_eq!(
        outcome(&t, &id),
        Some((
            TitleRegenerationOutcome::Failed,
            Some(GENERATION_FAILED.into())
        ))
    );
    assert_eq!(card(&t, &id).title, "plan the release");
}

/// Cards' lines for one thread.
fn lines(t: &T, id: &ThreadId) -> Vec<goat2_contracts::LogLine> {
    t.host.store().read_after(id, 0).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_message_sent_after_an_empty_start_is_titled_once_in_its_own_append() {
    // Review P2 on 93fa2a1ed4: v1 requests the title on any first thread.message.send
    // (Orchestrator.ts:5277-5310), in the same commit as the message.
    let t = open(Duration::from_secs(10)).await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Release Plan", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    let id = t
        .host
        .command(frame(serde_json::json!({
            "type": "start_thread", "reqId": "r", "clientRequestId": "empty", "kind": "user",
            "modelSelection": {"instanceId": "codex", "model": "test-model"}, "cwd": "/tmp"
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(card(&t, &id).title_regeneration.is_none());
    assert!(text_calls(&t).is_empty(), "no message, no title");
    t.host
        .command(frame(serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "first", "threadId": id,
            "text": "plan the release", "mode": "followup"
        })))
        .await
        .unwrap();
    // The request and the message are one append: consecutive lines with the batch's one time.
    let log = lines(&t, &id);
    let request = log
        .iter()
        .find(|l| matches!(&l.event, goat2_contracts::LogEvent::ThreadChanged(c) if c.title_regeneration.is_some()))
        .expect("the title request is written with the message");
    let message = log
        .iter()
        .find(|l| matches!(&l.event, goat2_contracts::LogEvent::InputAccepted(_)))
        .unwrap();
    assert_eq!(request.seq, message.seq + 1);
    assert_eq!(request.at, message.at);
    eventually("titled", || card(&t, &id).title == "Release Plan").await;
    assert_eq!(card(&t, &id).title_source, Some(TitleSource::Auto));
    eventually("the run finishes", || {
        card(&t, &id).latest_run_completed_at.is_some()
    })
    .await;
    // A second message is not a first message: no new request.
    t.host
        .command(frame(serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "second", "threadId": id,
            "text": "and the changelog", "mode": "followup"
        })))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(text_calls(&t).len(), 1);
    assert!(card(&t, &id).title_regeneration.is_none());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trivial_first_message_takes_its_own_text_as_title_without_a_model_call() {
    // Part 4 P4-D: "hi", "ok", "test" are not worth a background title call. The decision is
    // written with the message, so the log right after the command is the proof.
    let t = open(Duration::from_secs(10)).await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Release Plan", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    let requested = |id: &ThreadId| {
        lines(&t, id).iter().any(|l| {
            matches!(&l.event, goat2_contracts::LogEvent::ThreadChanged(c) if c.title_regeneration.is_some())
        })
    };
    let started = start_untitled(&t, "trivial-start", "hi").await;
    assert!(!requested(&started), "no title request for a greeting");
    assert_eq!(card(&t, &started).title, "hi");
    assert!(card(&t, &started).title_regeneration.is_none());

    let empty = t
        .host
        .command(frame(serde_json::json!({
            "type": "start_thread", "reqId": "r", "clientRequestId": "trivial-empty", "kind": "user",
            "modelSelection": {"instanceId": "codex", "model": "test-model"}, "cwd": "/tmp"
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    t.host
        .command(frame(serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "trivial-first", "threadId": empty,
            "text": "  ok  test ", "mode": "followup"
        })))
        .await
        .unwrap();
    assert!(
        !requested(&empty),
        "no title request for an acknowledgement"
    );
    assert_eq!(
        card(&t, &empty).title,
        "ok test",
        "the message itself is the title"
    );
    eventually("the runs finish", || {
        card(&t, &started).latest_run_completed_at.is_some()
            && card(&t, &empty).latest_run_completed_at.is_some()
    })
    .await;
    assert!(
        text_calls(&t).is_empty(),
        "no model call for a trivial first message"
    );

    // A substantive first message still gets the model's title.
    let asked = start_untitled(&t, "substantive", "plan the release").await;
    assert!(requested(&asked));
    eventually("titled", || card(&t, &asked).title == "Release Plan").await;
    assert_eq!(text_calls(&t).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_greeting_s_title_gives_way_once_to_the_first_message_with_a_task() {
    // Part 4 P4-D: "hi" then a task. The greeting's own title is automatic, so the first message
    // with task content asks the model once; greetings around it never do. Every decision is
    // written with its message, so the card right after each command is the proof.
    let t = open(Duration::from_secs(10)).await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Login Bug Fix", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    let id = start_untitled(&t, "greet", "hi").await;
    assert_eq!(card(&t, &id).title, "hi");
    assert_eq!(card(&t, &id).title_source, Some(TitleSource::Auto));
    let send = |key: &'static str, text: &'static str| {
        t.host.command(frame(serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": key, "threadId": id,
            "text": text, "mode": "followup"
        })))
    };
    send("again", "ok thanks").await.unwrap();
    assert!(
        card(&t, &id).title_regeneration.is_none(),
        "a greeting asks nothing"
    );
    assert_eq!(card(&t, &id).title, "hi");
    send("task", "fix the login bug in the auth module")
        .await
        .unwrap();
    assert!(
        card(&t, &id).title_regeneration.is_some(),
        "the task asks for a title"
    );
    eventually("titled", || card(&t, &id).title == "Login Bug Fix").await;
    send("later", "and add a regression test for it")
        .await
        .unwrap();
    assert!(card(&t, &id).title_regeneration.is_none(), "titled once");
    eventually("the runs finish", || {
        card(&t, &id).latest_run_completed_at.is_some() && card(&t, &id).active_run_id.is_none()
    })
    .await;
    assert_eq!(text_calls(&t).len(), 1, "one model call for the thread");

    // A title the person chose is never replaced, even a greeting-like one.
    let named = start_untitled(&t, "named", "hello").await;
    t.host
        .command(frame(serde_json::json!({
            "type": "rename_thread", "reqId": "r", "clientRequestId": "rename", "threadId": named,
            "title": "hey"
        })))
        .await
        .unwrap();
    t.host
        .command(frame(serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "named-task", "threadId": named,
            "text": "plan the release", "mode": "followup"
        })))
        .await
        .unwrap();
    assert!(card(&t, &named).title_regeneration.is_none());
    assert_eq!(card(&t, &named).title, "hey");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_while_the_first_title_runs_keeps_the_message_and_ends_the_request_as_failed() {
    // Review P2 on 93fa2a1ed4: the request is on disk with the message, so a stop before the
    // title comes back leaves a pending request the store settles, never a message without one.
    let t = open(Duration::from_secs(60)).await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Never Written", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    t.fake.hold_text();
    let id = start_untitled(&t, "crash", "fix the login page").await;
    eventually("generation started", || !text_calls(&t).is_empty()).await;
    t.host.shutdown().await;
    let T {
        host,
        fake: old_fake,
        _dir: dir,
    } = t;
    drop(host);
    let t = open_in(dir, Duration::from_secs(60)).await;
    old_fake.release_text();
    let after = card(&t, &id);
    assert!(after.title_regeneration.is_none());
    assert_eq!(after.title, "fix the login page");
    assert_eq!(
        outcome(&t, &id),
        Some((
            TitleRegenerationOutcome::Failed,
            Some("The host restarted before the title was generated.".into())
        ))
    );
    assert!(lines(&t, &id).iter().any(|l| matches!(
        &l.event,
        goat2_contracts::LogEvent::InputAccepted(a) if a.text == "fix the login page"
    )));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_title_regeneration_works_with_non_codex_engine_claude() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake-claude");
    std::fs::write(
        &script,
        "#!/bin/sh\ncat >/dev/null\nprintf '{\"type\":\"result\",\"structured_output\":{\"title\":\"Claude Host Title\",\"needsRefinement\":false}}\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (store, _report) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let claude = goat2_host::engine::claude::claude_factory(dir.path(), Some(&script));
    let factories = std::collections::BTreeMap::from([
        (
            "codex".to_owned(),
            std::sync::Arc::new(fake.clone())
                as std::sync::Arc<dyn goat2_host::engine::EngineFactory>,
        ),
        (
            "claudeAgent".to_owned(),
            std::sync::Arc::new(claude) as std::sync::Arc<dyn goat2_host::engine::EngineFactory>,
        ),
    ]);
    let opts = HostOptions {
        title_deadline: Duration::from_secs(20),
        memory_sample: Duration::from_secs(3600),
        auto_settle_after: None,
        ..HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            "/tmp".into(),
        )
    };
    let host = Host::open_with_factories(
        opts,
        std::sync::Arc::new(store),
        factories,
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let t = T {
        host,
        fake,
        _dir: dir,
    };
    t.host
        .command(frame(serde_json::json!({
            "type": "update_settings",
            "reqId": "set-1",
            "clientRequestId": "set-1",
            "textGenerationModelSelection": {
                "instanceId": "claudeAgent",
                "model": "claude-haiku-4-5"
            }
        })))
        .await
        .unwrap();

    let id = answered_thread(&t, "claude-title").await;
    // Exercise routing after discovery. Before the catalog arrives, even an unlisted
    // model can run, so the result would depend on when the background probe finishes.
    let providers = t
        .host
        .providers_ready(goat2_host::providers::FIRST_LIST_WAIT)
        .await
        .expect("provider list");
    assert!(providers.iter().any(|entry| {
        entry.instance_id.as_str() == "claudeAgent" && !entry.probe.models.is_empty()
    }));
    t.host
        .command(regenerate_frame("regen-claude", &id))
        .await
        .unwrap();
    eventually("claude title completion", || outcome(&t, &id).is_some()).await;
    assert_eq!(
        outcome(&t, &id),
        Some((TitleRegenerationOutcome::Renamed, None))
    );
    assert_eq!(card(&t, &id).title, "Claude Host Title");
    assert_eq!(card(&t, &id).title_source, Some(TitleSource::Auto));
}

/// SB-10: a background model whose provider names its effort option `effort` (Claude, fx) keeps
/// that effort on the title call; before, only an option named `reasoningEffort` reached it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_title_call_keeps_the_background_model_s_effort_under_any_reasoning_option_name() {
    let t = open(Duration::from_secs(10)).await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Generated", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    t.host
        .command(frame(serde_json::json!({
            "type": "update_settings",
            "reqId": "set-effort",
            "clientRequestId": "set-effort",
            "textGenerationModelSelection": {
                "instanceId": "codex",
                "model": "test-model",
                "options": [{"id": "effort", "value": "high"}]
            }
        })))
        .await
        .unwrap();
    let id = answered_thread(&t, "effort-title").await;
    t.host
        .command(regenerate_frame("regen-effort", &id))
        .await
        .unwrap();
    eventually("title completion", || outcome(&t, &id).is_some()).await;
    let efforts: Vec<Option<String>> = t
        .fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::GenerateText {
                reasoning_effort, ..
            } => Some(reasoning_effort),
            _ => None,
        })
        .collect();
    assert_eq!(efforts, vec![Some("high".to_owned())]);
}

/// SB-07: the automatic first-message title never competes with the thread's own first start.
/// The start is held; the title's provider call must not run until the run reached its engine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_title_waits_until_the_first_run_reached_its_engine() {
    let t = open(Duration::from_secs(30)).await;
    t.fake.set_text_answer(
        Some(Ok(
            serde_json::json!({"title": "Release Plan", "needsRefinement": false}),
        )),
        Duration::ZERO,
    );
    t.fake.hold_starts(true);
    let id = start_untitled(&t, "first-start", "plan the release train for friday").await;
    eventually("the thread's process start is held", || {
        t.fake.starts_in_flight() == 1
    })
    .await;
    // The held start is the event; the window only bounds how long the title gets to jump it.
    let jumped = tokio::time::timeout(Duration::from_secs(2), async {
        while text_calls(&t).is_empty() {
            // discipline-allow: test-fixed-sleep negative check: while the start is held no event marks a title that never runs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    assert!(
        !jumped,
        "the title reached its provider while the thread's own start was still held"
    );
    t.fake.hold_starts(false);
    eventually("titled", || card(&t, &id).title == "Release Plan").await;
    let calls = t.fake.calls();
    let turn = calls
        .iter()
        .position(|c| matches!(c, FakeCall::Turn { thread_id, .. } if thread_id == &id))
        .expect("the first turn reached the engine");
    let title = calls
        .iter()
        .position(|c| matches!(c, FakeCall::GenerateText { .. }))
        .expect("the title call");
    assert!(
        turn < title,
        "the title ran before the first turn: {calls:?}"
    );
}
