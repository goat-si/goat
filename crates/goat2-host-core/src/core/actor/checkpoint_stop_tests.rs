//! A Stop during a slow pre-run checkpoint answers at once.

use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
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
    // A turn ends only when its test ends it: one that ended by itself could win against the Stop.
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    }));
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
        .forge
        .checkpoints()
        .set_baseline_budget_for_test(Duration::from_secs(30));
    let tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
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
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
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
            expected_run_id: None,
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

/// Reverts `tid` to turn 1 with its files.
async fn revert(host: &Host, tid: &ThreadId, n: u32) -> crate::api::CommandReply {
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "revert_checkpoint",
        "reqId": format!("req-revert-{n}"),
        "clientRequestId": format!("checkpoint-stop-revert-{n}"),
        "threadId": tid.as_str(),
        "turn": 1,
        "restoreFiles": true
    }))
    .unwrap();
    host.command(frame).await
}

/// Ends the first run, waits for its checkpoint (turn 1), edits the file and reverts to turn 1:
/// the revert's Undo is available through one undo ref.
async fn first_run_checkpointed_then_reverted(
    host: &Host,
    fake: &FakeEngine,
    repo: &Path,
    tid: &ThreadId,
) {
    let cwd = repo.to_string_lossy().into_owned();
    std::fs::write(repo.join("a.txt"), "first run\n").unwrap();
    assert!(fake.finish_turn(tid, "first done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !host
            .inner
            .forge
            .checkpoints()
            .has_checkpoint(tid, &cwd, 1)
            .await
        {
            // discipline-allow: test-fixed-sleep polling a condition with a bound
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the first run's checkpoint");
    until("the first run to end", Duration::from_secs(5), || {
        host.store()
            .fold(tid)
            .is_some_and(|f| f.active_run_id.is_none())
    })
    .await;
    std::fs::write(repo.join("a.txt"), "edited by hand\n").unwrap();
    let reverted = revert(host, tid, 1).await.expect("revert_checkpoint");
    assert!(reverted.checkpoint_revert.unwrap().undo_available);
    assert_eq!(undo_refs(repo).len(), 1, "the revert keeps an undo ref");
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
    let (entered, release) = host.inner.forge.checkpoints().arm_seal_pause();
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
    first_run_checkpointed_then_reverted(&host, &fake, &repo, &tid).await;

    // The next start is held right after it marked itself under way, before the Undo goes.
    let (entered, release) = host.inner.forge.checkpoints().arm_start_pause();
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

/// A Stop that wins before the start has marked itself under way in its folder: the run stays
/// active (a revert is refused) until the mark is held, so a revert made after the stopped run
/// ends comes after the mark, waits for the checkpoint, and keeps its own Undo. When the run ended
/// before the mark, a revert could take the folder first and the late checkpoint then archived
/// that revert's fresh undo ref.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_before_the_start_mark_keeps_a_later_reverts_undo() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake, repo, tid, first_run) = thread_in_repo(dir.path()).await;
    first_run_checkpointed_then_reverted(&host, &fake, &repo, &tid).await;

    let (entered, release) = host.inner.forge.checkpoints().arm_mark_pause();
    send(&host, &tid, "second").await;
    tokio::time::timeout(Duration::from_secs(10), entered)
        .await
        .expect("the start reached its mark")
        .unwrap();
    let second_run = next_run(&host, &tid, &first_run).await;
    let answered = stop_promptly(&host, &tid).await;
    assert_eq!(answered.run_id.as_ref(), Some(&second_run));

    // The start has no mark yet: the stopped run must not end (a bounded look for an end that
    // must not come), and a revert is refused meanwhile.
    let ended = tokio::time::timeout(Duration::from_millis(500), async {
        while host
            .store()
            .fold(&tid)
            .is_some_and(|f| f.active_run_id.is_some())
        {
            // discipline-allow: test-fixed-sleep polling a condition with a bound
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        ended.is_err(),
        "the stopped run ended before its start was marked"
    );
    assert!(
        revert(&host, &tid, 2).await.is_err(),
        "a revert ran while the stopped start was not marked"
    );

    let _ = release.send(());
    ended_stopped(&host, &fake, &tid).await;
    // The stopped input stays queued (the thread is busy) until the person drops it; then a revert
    // is allowed. It waits for the stopped start's checkpoint, which archived the earlier Undo, and
    // keeps its own.
    let held = host.store().fold(&tid).unwrap().queued_inputs[0]
        .input_id
        .clone();
    host.command(ClientFrame::CancelQueued {
        req_id: "req-drop".into(),
        client_request_id: "checkpoint-stop-drop".into(),
        thread_id: tid.clone(),
        machine: None,
        input_id: held,
        expected_queue_revision: None,
    })
    .await
    .expect("drop the stopped input");
    until("the thread to be idle", Duration::from_secs(5), || {
        host.store()
            .card(&tid)
            .is_some_and(|card| !crate::worktree::restore::card_is_busy(&host, &card))
    })
    .await;
    let reverted = revert(&host, &tid, 3).await.expect("revert after the stop");
    assert!(reverted.checkpoint_revert.unwrap().undo_available);
    assert_eq!(
        undo_refs(&repo).len(),
        1,
        "the stopped start's checkpoint took the newer revert's Undo"
    );
    host.shutdown().await;
}

/// A stopped start's checkpoint still running at shutdown is stopped and awaited by the host's
/// shutdown: once it returns, the checkpoint touches no ref (the next host owns the folder).
/// Left detached it went on after shutdown and archived the undo ref.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_starts_checkpoint_does_nothing_after_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake, repo, tid, first_run) = thread_in_repo(dir.path()).await;
    first_run_checkpointed_then_reverted(&host, &fake, &repo, &tid).await;
    host.inner
        .forge
        .checkpoints()
        .set_seal_shutdown_wait_for_test(Duration::from_millis(200));

    let (entered, release) = host.inner.forge.checkpoints().arm_start_pause();
    send(&host, &tid, "second").await;
    tokio::time::timeout(Duration::from_secs(10), entered)
        .await
        .expect("the start reached the checkpoint")
        .unwrap();
    next_run(&host, &tid, &first_run).await;
    stop_promptly(&host, &tid).await;
    ended_stopped(&host, &fake, &tid).await;

    host.shutdown().await;
    let _ = release.send(());
    // A bounded look for a ref change that must not come.
    let archived = tokio::time::timeout(Duration::from_secs(1), async {
        while !undo_refs(&repo).is_empty() {
            // discipline-allow: test-fixed-sleep polling a condition with a bound
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        archived.is_err(),
        "the stopped start's checkpoint archived a ref after shutdown returned"
    );
}

/// A run stopped after it edited the folder keeps those edits as its turn's checkpoint: the turn
/// list shows it `ready` with its file count, and the turn scope for that run lists the edited
/// file. Every run that reached the engine seals the folder when it ends, stopped or not (v1
/// CheckpointCaptureService captures on every terminal turn status).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_stopped_after_editing_files_keeps_its_turn_diff() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _fake, repo, tid, first_run) = thread_in_repo(dir.path()).await;
    let cwd = repo.to_string_lossy().into_owned();
    std::fs::write(repo.join("a.txt"), "edited before the stop\n").unwrap();
    std::fs::write(repo.join("b.txt"), "new before the stop\n").unwrap();

    let answered = stop_promptly(&host, &tid).await;
    assert_eq!(answered.run_id.as_ref(), Some(&first_run));
    until("the stopped run to finish", Duration::from_secs(5), || {
        host.store()
            .fold(&tid)
            .is_some_and(|f| f.active_run_id.is_none())
    })
    .await;
    assert_eq!(
        host.store().fold(&tid).unwrap().last_run_outcome,
        Some(RunOutcome::Interrupted)
    );
    // The seal commits the folder first and writes the turn's file totals after it.
    let list = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let list = host
                .inner
                .forge
                .checkpoints()
                .diff_list(
                    &tid,
                    &cwd,
                    &goat2_contracts::DiffScope::Turn,
                    Some(&first_run),
                    false,
                    None,
                )
                .await;
            if list
                .turns
                .iter()
                .any(|t| t.run_id.as_ref() == Some(&first_run) && t.files.is_some())
            {
                return list;
            }
            // discipline-allow: test-fixed-sleep polling a condition with a bound
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the stopped run's checkpoint and its file totals");
    assert_eq!(
        list.state,
        goat2_contracts::DiffListState::Ready,
        "{list:?}"
    );
    assert_eq!(list.run_id.as_ref(), Some(&first_run));
    assert_eq!(list.turn, Some(1));
    let mut paths: Vec<&str> = list.files.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["a.txt", "b.txt"], "{list:?}");
    let turn = list
        .turns
        .iter()
        .find(|t| t.run_id.as_ref() == Some(&first_run))
        .expect("the stopped run's turn is listed");
    assert_eq!((turn.turn, turn.status.as_str()), (1, "ready"));
    assert_eq!(turn.files.map(|f| f.count), Some(2));
    host.shutdown().await;
}
