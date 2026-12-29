//! Thread title regeneration on the fake engine (P5-T title job, src/thread_actions/title.rs;
//! lane C C5-7 regenerate_thread_title; v1 ThreadTitleRegenerationService.ts).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ThreadCard, ThreadId, TitleRegenerationOutcome, TitleSource};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::thread_actions::title::{ALREADY_PENDING, GENERATION_FAILED};

#[path = "support/start_thread.rs"]
mod start_thread;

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
        .command(start_thread::start_thread(
            key,
            serde_json::json!({"text": text}),
        ))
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

/// The next title calls answer this title at once.
fn answer_title(t: &T, title: &str) {
    let answer = serde_json::json!({"title": title, "needsRefinement": false});
    t.fake.set_text_answer(Some(Ok(answer)), Duration::ZERO);
}

#[track_caller]
fn assert_failed(t: &T, id: &ThreadId, sentence: &str) {
    assert_eq!(
        outcome(t, id),
        Some((TitleRegenerationOutcome::Failed, Some(sentence.into())))
    );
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn titles_run_one_at_a_time_and_never_hold_up_a_thread_start() {
    let t = open(Duration::from_secs(10)).await;
    let a = answered_thread(&t, "first").await;
    let b = answered_thread(&t, "second").await;
    answer_title(&t, "Generated");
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
    answer_title(&t, "Never Written");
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
    assert_failed(
        &t,
        &id,
        "The host restarted before the title was generated.",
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
async fn a_rename_back_to_the_old_title_while_the_job_runs_still_wins() {
    let t = open(Duration::from_secs(10)).await;
    let id = answered_thread(&t, "back").await;
    answer_title(&t, "Generated");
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
    assert_failed(&t, &id, GENERATION_FAILED);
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
    answer_title(&t, "After Orphan");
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
async fn a_person_s_rename_before_the_first_title_arrives_is_kept() {
    let t = open(Duration::from_secs(10)).await;
    answer_title(&t, "Generated");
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

/// Cards' lines for one thread.
fn lines(t: &T, id: &ThreadId) -> Vec<goat2_contracts::LogLine> {
    t.host.store().read_after(id, 0).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_while_the_first_title_runs_keeps_the_message_and_ends_the_request_as_failed() {
    // Review P2 on 93fa2a1ed4: the request is on disk with the message, so a stop before the
    // title comes back leaves a pending request the store settles, never a message without one.
    let t = open(Duration::from_secs(60)).await;
    answer_title(&t, "Never Written");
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
    assert_failed(
        &t,
        &id,
        "The host restarted before the title was generated.",
    );
    assert!(lines(&t, &id).iter().any(|l| matches!(
        &l.event,
        goat2_contracts::LogEvent::InputAccepted(a) if a.text == "fix the login page"
    )));
}
