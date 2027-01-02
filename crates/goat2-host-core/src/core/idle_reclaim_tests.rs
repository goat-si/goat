//! Part 4 P4-D: idle engine reclaim and idle actor eviction on the fake engine. An unfocused
//! resumable engine stops after the short idle time and its next turn resumes the same engine
//! reference; the focused thread keeps its engine longer; a non-resumable engine and one with
//! background work are never stopped for idleness; a quiescent actor leaves host memory after its
//! retention and the next message spawns a fresh one that resumes the thread.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ClientFrame, LogEvent, ThreadId};

use super::{Host, HostOptions};
use crate::api::WsHost;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

struct T {
    host: Host,
    fake: FakeEngine,
    _dir: tempfile::TempDir,
}

async fn open(auto_finish: bool, tweak: impl FnOnce(&mut HostOptions)) -> T {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish,
        ..FakeScript::default()
    });
    let mut opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        idle_stop_unfocused: Duration::from_millis(100),
        actor_idle_retention: None,
        memory_sample: Duration::from_secs(3600),
        auto_settle_after: None,
        ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
    };
    tweak(&mut opts);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T {
        host,
        fake,
        _dir: dir,
    }
}

fn frame(value: serde_json::Value) -> ClientFrame {
    serde_json::from_value(value).unwrap()
}

async fn start(t: &T, key: &str) -> ThreadId {
    t.host
        .command(frame(serde_json::json!({
            "type": "start_thread", "reqId": format!("r-{key}"), "clientRequestId": key,
            "kind": "user", "title": key, "modelSelection": {"instanceId": "codex", "model": "m"},
            "cwd": "/tmp", "text": "look at the parser"
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap()
}

async fn send(t: &T, id: &ThreadId, key: &str) {
    t.host
        .command(frame(serde_json::json!({
            "type": "send_input", "reqId": format!("r-{key}"), "clientRequestId": key,
            "threadId": id, "text": "and the lexer", "mode": "followup"
        })))
        .await
        .unwrap();
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let polled = tokio::time::timeout(Duration::from_secs(10), async {
        while !f() {
            // discipline-allow: test-fixed-sleep polls a condition; the 10 s timeout is only a hang guard
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(polled.is_ok(), "timed out waiting for: {what}");
}

fn runs_finished(t: &T, id: &ThreadId) -> usize {
    t.host
        .inner
        .store
        .read_after(id, 0)
        .unwrap()
        .iter()
        .filter(|l| matches!(l.event, LogEvent::RunFinished(_)))
        .count()
}

/// The thread's process starts: (resume id, process generation).
fn starts(t: &T, id: &ThreadId) -> Vec<(Option<String>, u64)> {
    t.fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Start {
                thread_id,
                resume,
                process_generation,
                ..
            } if &thread_id == id => Some((resume, process_generation)),
            _ => None,
        })
        .collect()
}

fn shut_down(t: &T, id: &ThreadId) -> bool {
    t.fake
        .calls()
        .iter()
        .any(|c| matches!(c, FakeCall::Shutdown { thread_id } if thread_id == id))
}

fn has_actor(t: &T, id: &ThreadId) -> bool {
    t.host.inner.actors.lock().unwrap().contains_key(id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unfocused_resumable_engine_is_reclaimed_and_the_next_turn_resumes_it() {
    let t = open(true, |_| {}).await;
    let id = start(&t, "unfocused").await;
    until("first run", || runs_finished(&t, &id) == 1).await;
    // The 10 s bound of until is far below the 30 s focused time: the short time applied.
    until("reclaimed", || shut_down(&t, &id)).await;
    let engine = t.host.inner.store.card(&id).unwrap().engine_ref.unwrap();
    send(&t, &id, "again").await;
    until("second run", || runs_finished(&t, &id) == 2).await;
    let starts = starts(&t, &id);
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert_eq!(starts[0].0, None);
    assert_eq!(
        starts[1].0.as_deref(),
        Some(engine.id.as_str()),
        "the next turn resumes the same conversation"
    );
    assert!(
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::IdleReclaimShutdown { thread_id } if thread_id == &id)),
        "planned idle reclaim must call shutdown_for_idle_reclaim"
    );
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_watched_thread_keeps_its_engine_longer_than_an_unwatched_one() {
    let t = open(false, |o| o.idle_stop = Duration::from_millis(1500)).await;
    let watched = start(&t, "watched").await;
    let (_viewer, _) = t.host.watch(&watched);
    let other = start(&t, "other").await;
    until("both running", || {
        t.fake.active_turn(&watched).is_some() && t.fake.active_turn(&other).is_some()
    })
    .await;
    t.fake.finish_turn(&watched, "done");
    t.fake.finish_turn(&other, "done");
    until("the unwatched engine stops", || shut_down(&t, &other)).await;
    assert!(
        !shut_down(&t, &watched),
        "the warm slot outlives the short idle time"
    );
    until("the warm slot's engine stops too", || {
        shut_down(&t, &watched)
    })
    .await;
    t.host.shutdown().await;
}

/// The idle check ran (it asked is_resumable), then a follow-up queued behind it in the same
/// mailbox ran on the same live process: nothing was stopped or restarted.
async fn kept_through_an_idle_check(t: &T, id: &ThreadId, checks: usize) {
    until("idle checks", || t.fake.resumable_queries(id) >= checks).await;
    send(t, id, &format!("follow-up {checks}")).await;
    until("the follow-up runs", || t.fake.active_turn(id).is_some()).await;
    assert!(!shut_down(t, id), "not stopped for idleness");
    assert_eq!(starts(t, id).len(), 1, "the same process takes the turn");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_resumable_engine_is_never_reclaimed() {
    let t = open(false, |_| {}).await;
    let id = start(&t, "non-resumable").await;
    until("running", || t.fake.active_turn(&id).is_some()).await;
    t.fake.set_resumable(&id, false);
    t.fake.finish_turn(&id, "done");
    kept_through_an_idle_check(&t, &id, 1).await;
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_engine_with_background_work_is_never_reclaimed() {
    let t = open(false, |o| o.idle_stop = o.idle_stop_unfocused).await;
    let id = start(&t, "background").await;
    until("running", || t.fake.active_turn(&id).is_some()).await;
    t.fake.set_background_work(&id, true);
    t.fake.finish_turn(&id, "done");
    // Three checks: the first two found the background work and looked again.
    kept_through_an_idle_check(&t, &id, 3).await;
    // goat-si/goat#8154: nor is one whose stop would end what its commands left running on their own. It is looked
    // at again as well.
    t.fake.set_background_work(&id, false);
    t.fake.set_ends_detached(&id, true);
    let next = t.fake.resumable_queries(&id) + 2;
    t.fake.finish_turn(&id, "done again");
    kept_through_an_idle_check(&t, &id, next).await;
    t.fake.set_ends_detached(&id, false);
    t.fake.finish_turn(&id, "done for good");
    until("reclaimed once nothing needs it", || shut_down(&t, &id)).await;
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiescent_actor_is_evicted_and_the_next_message_spawns_one_that_resumes() {
    let t = open(true, |o| {
        o.actor_idle_retention = Some(Duration::from_millis(200));
    })
    .await;
    let id = start(&t, "evicted").await;
    until("first run", || runs_finished(&t, &id) == 1).await;
    until("reclaimed", || shut_down(&t, &id)).await;
    until("actor evicted", || !has_actor(&t, &id)).await;
    let card = t.host.inner.store.card(&id).expect("the card stays");
    let engine = card.engine_ref.unwrap();
    send(&t, &id, "after-eviction").await;
    assert!(has_actor(&t, &id), "the message spawned a fresh actor");
    until("second run", || runs_finished(&t, &id) == 2).await;
    let starts = starts(&t, &id);
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert_eq!(starts[1].0.as_deref(), Some(engine.id.as_str()));
    assert!(
        starts[1].1 > starts[0].1,
        "the process generation continues: {starts:?}"
    );
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_actor_with_a_live_engine_is_never_evicted() {
    let t = open(false, |o| {
        o.actor_idle_retention = Some(Duration::from_millis(100));
    })
    .await;
    let id = start(&t, "kept").await;
    until("running", || t.fake.active_turn(&id).is_some()).await;
    t.fake.set_resumable(&id, false);
    t.fake.finish_turn(&id, "done");
    until("idle check", || t.fake.resumable_queries(&id) >= 1).await;
    send(&t, &id, "follow-up").await;
    until("the follow-up runs", || t.fake.active_turn(&id).is_some()).await;
    assert!(has_actor(&t, &id), "an actor with a live engine stays");
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_actor_that_never_starts_an_engine_still_leaves_after_its_retention() {
    // An actor spawned for a cold thread (any host message to it, a restart) with no engine start
    // used to stay until the thread was deleted: only an idle reclaim armed its eviction.
    let t = open(true, |o| {
        o.actor_idle_retention = Some(Duration::from_millis(200));
    })
    .await;
    let id = start(&t, "cold").await;
    until("first run", || runs_finished(&t, &id) == 1).await;
    until("actor evicted", || !has_actor(&t, &id)).await;
    assert!(
        t.host.actor(&id).is_some(),
        "a message to the cold thread spawns its actor"
    );
    assert!(has_actor(&t, &id));
    until("the engine-less actor evicted", || !has_actor(&t, &id)).await;
    assert_eq!(starts(&t, &id).len(), 1, "no engine started for it");
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_sign_in_keeps_a_resumable_engine() {
    // Review P1 on 86e3a09e27: a sign-in only this process can finish holds the engine.
    let t = open(false, |_| {}).await;
    let id = start(&t, "signin").await;
    until("running", || t.fake.active_turn(&id).is_some()).await;
    t.fake.set_background_work(&id, true);
    t.fake.finish_turn(&id, "done");
    until("held by background work", || {
        t.fake.resumable_queries(&id) >= 1
    })
    .await;
    t.fake.emit(
        &id,
        crate::engine::EngineEvent::AuthRequired {
            key: Some("login-key".into()),
            turn_id: None,
            url: Some("https://auth.example.invalid/device".into()),
            message: "Sign in to continue".into(),
        },
    );
    until("sign-in open", || {
        t.host
            .inner
            .store
            .card(&id)
            .and_then(|c| c.needs_you)
            .is_some_and(|n| n.kind == goat2_contracts::RequestKind::Signin)
    })
    .await;
    let seen = t.fake.resumable_queries(&id);
    t.fake.set_background_work(&id, false);
    // A reclaim would end the checks; two more prove the first one after the work ended kept it.
    until("two more idle checks", || {
        t.fake.resumable_queries(&id) >= seen + 2
    })
    .await;
    assert!(!shut_down(&t, &id), "the open sign-in keeps the engine");
    t.host.shutdown().await;
}
