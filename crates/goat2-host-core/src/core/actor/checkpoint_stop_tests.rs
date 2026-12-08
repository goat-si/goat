//! A Stop during a slow pre-run checkpoint answers at once.

use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::engine::fake::FakeEngine;
use goat2_contracts::{
    ClientFrame, CommandValue, InputMode, ModelSelection, ProviderInstanceId, RunOutcome,
    RuntimeMode,
};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

fn git(repo: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn git_repo(repo: &Path) {
    std::fs::create_dir(repo).unwrap();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.email", "test@example.com"]);
    git(repo, &["config", "user.name", "Test"]);
    std::fs::write(repo.join("a.txt"), "v0\n").unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", "init"]);
}

/// The thread's revert undo refs (`refs/goat/checkpoints/<thread>/undo`) in `repo`.
fn undo_refs(repo: &Path) -> Vec<String> {
    git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat/checkpoints/",
        ],
    )
    .lines()
    .filter(|name| name.ends_with("/undo"))
    .map(str::to_owned)
    .collect()
}

async fn until(what: &str, bound: Duration, mut ready: impl FnMut() -> bool) {
    tokio::time::timeout(bound, async {
        while !ready() {
            // discipline-allow: test-fixed-sleep polling a condition with a bound
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// A host on a scratch data folder and a thread working in a fresh repository whose first run
/// is running: (host, engine, repository, thread, first run).
async fn thread_in_repo(
    dir: &Path,
) -> (Host, Arc<FakeEngine>, std::path::PathBuf, ThreadId, RunId) {
    let repo = dir.join("repo");
    git_repo(&repo);
    let data = dir.join("data");
    std::fs::create_dir(&data).unwrap();
    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let host = Host::open(
        HostOptions::new(data.clone(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    // Far longer than the bounds below: a Stop that waits for the checkpoint fails the test.
    host.inner
        .checkpoints
        .set_baseline_budget_for_test(Duration::from_secs(30));
    let tid = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "req-start".into(),
            client_request_id: "checkpoint-stop-start".into(),
            kind: ThreadKind::User,
            title: Some("checkpoint stop".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some(repo.to_string_lossy().into_owned()),
            text: Some("first".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    until("the first turn", Duration::from_secs(10), || {
        fake.active_turn(&tid).is_some()
    })
    .await;
    let first_run = host.store().fold(&tid).unwrap().active_run_id.unwrap();
    (host, fake, repo, tid, first_run)
}

async fn send(host: &Host, tid: &ThreadId, text: &str) {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: format!("req-{text}"),
        client_request_id: format!("checkpoint-stop-{text}"),
        thread_id: tid.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
}

/// StopThread, failing the test when it waits behind the pre-run checkpoint.
async fn stop_promptly(host: &Host, tid: &ThreadId) -> CommandValue {
    tokio::time::timeout(
        Duration::from_secs(5),
        host.command(ClientFrame::StopThread {
            req_id: "req-stop".into(),
            client_request_id: "checkpoint-stop-stop".into(),
            thread_id: tid.clone(),
            machine: None,
        }),
    )
    .await
    .expect("Stop waited behind the pre-run checkpoint")
    .unwrap()
}

/// The run after `previous` once its run.started is written (its checkpoint comes right after).
async fn next_run(host: &Host, tid: &ThreadId, previous: &RunId) -> RunId {
    until("the next run's start", Duration::from_secs(10), || {
        host.store()
            .fold(tid)
            .and_then(|f| f.active_run_id)
            .is_some_and(|run| run != *previous)
    })
    .await;
    host.store().fold(tid).unwrap().active_run_id.unwrap()
}

/// The stopped run ends as interrupted and its input never reached the engine.
async fn ended_stopped(host: &Host, fake: &FakeEngine, tid: &ThreadId) {
    until("the stopped run to finish", Duration::from_secs(5), || {
        host.store()
            .fold(tid)
            .is_some_and(|f| f.active_run_id.is_none())
    })
    .await;
    let fold = host.store().fold(tid).unwrap();
    assert_eq!(fold.last_run_outcome, Some(RunOutcome::Interrupted));
    assert_eq!(
        fake.turn_texts(tid).len(),
        1,
        "the stopped input reached the engine"
    );
}

/// The previous run's end-of-run seal is held (a large repository), so the next run's pre-run
/// checkpoint waits for it up to the baseline budget. Before the fix the start's stop watch was
/// registered only after that checkpoint: StopThread found no pending start, asked the actor, and
/// waited out the whole budget behind `begin_run` (5,275 ms on a real host). Now Stop answers at
/// once, the run ends stopped without waiting for the seal, and the input never reaches the engine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_a_slow_pre_run_checkpoint_answers_without_waiting_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake, _repo, tid, first_run) = thread_in_repo(dir.path()).await;

    // The first run's seal is held after it takes its locks, as a slow capture would be.
    let (entered, release) = host.inner.checkpoints.arm_seal_pause();
    assert!(fake.finish_turn(&tid, "first done"));
    tokio::time::timeout(Duration::from_secs(10), entered)
        .await
        .expect("the first run's seal started")
        .unwrap();

    send(&host, &tid, "second").await;
    let second_run = next_run(&host, &tid, &first_run).await;
    let answered = stop_promptly(&host, &tid).await;
    assert_eq!(answered.run_id.as_ref(), Some(&second_run));
    // The run ends stopped while the seal is still held: begin_run did not wait for it.
    ended_stopped(&host, &fake, &tid).await;

    release.send(()).unwrap();
    host.shutdown().await;
}

/// A Stop while the start is still in the checkpoint's first steps (the start is marked under way,
/// the revert Undo not yet invalidated) ends the start at once, and the checkpoint still finishes
/// those steps: the undo ref of a revert taken before the start is archived, so that revert cannot
/// be undone over later work after a run was written as started. Cancelling the whole checkpoint
/// on Stop left the undo ref behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_in_the_checkpoints_first_steps_still_archives_the_revert_undo() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake, repo, tid, first_run) = thread_in_repo(dir.path()).await;
    let cwd = repo.to_string_lossy().into_owned();
    std::fs::write(repo.join("a.txt"), "first run\n").unwrap();
    assert!(fake.finish_turn(&tid, "first done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !host.inner.checkpoints.has_checkpoint(&tid, &cwd, 1).await {
            // discipline-allow: test-fixed-sleep polling a condition with a bound
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the first run's checkpoint");
    until("the first run to end", Duration::from_secs(5), || {
        host.store()
            .fold(&tid)
            .is_some_and(|f| f.active_run_id.is_none())
    })
    .await;

    // A revert to the first run's checkpoint: its Undo is available through the undo ref.
    std::fs::write(repo.join("a.txt"), "edited by hand\n").unwrap();
    let revert: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "revert_checkpoint",
        "reqId": "req-revert",
        "clientRequestId": "checkpoint-stop-revert",
        "threadId": tid.as_str(),
        "turn": 1,
        "restoreFiles": true
    }))
    .unwrap();
    let reverted = host.command(revert).await.expect("revert_checkpoint");
    assert!(reverted.checkpoint_revert.unwrap().undo_available);
    assert_eq!(undo_refs(&repo).len(), 1, "the revert keeps an undo ref");

    // The next start is held right after it marked itself under way, before the Undo goes.
    let (entered, release) = host.inner.checkpoints.arm_start_pause();
    send(&host, &tid, "second").await;
    tokio::time::timeout(Duration::from_secs(10), entered)
        .await
        .expect("the start reached the checkpoint")
        .unwrap();
    let second_run = next_run(&host, &tid, &first_run).await;
    let answered = stop_promptly(&host, &tid).await;
    assert_eq!(answered.run_id.as_ref(), Some(&second_run));
    ended_stopped(&host, &fake, &tid).await;

    // The checkpoint goes on once released: the Undo of the earlier revert is gone. (A start that
    // cancelled its checkpoint dropped the pause, so the send may find no receiver; the wait below
    // is the check.)
    let _ = release.send(());
    until(
        "the undo ref to be archived",
        Duration::from_secs(10),
        || undo_refs(&repo).is_empty(),
    )
    .await;
    host.shutdown().await;
}
