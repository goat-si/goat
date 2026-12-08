//! A Stop during a slow pre-run checkpoint answers at once.

use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::engine::fake::FakeEngine;
use goat2_contracts::{
    ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RunOutcome, RuntimeMode,
};
use std::sync::Arc;
use std::time::Duration;

fn git_repo(repo: &std::path::Path) {
    std::fs::create_dir(repo).unwrap();
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .current_dir(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    std::fs::write(repo.join("a.txt"), "v0\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);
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

/// The previous run's end-of-run seal is held (a large repository), so the next run's pre-run
/// checkpoint waits for it up to the baseline budget. Before the fix the start's stop watch was
/// registered only after that checkpoint: StopThread found no pending start, asked the actor, and
/// waited out the whole budget behind `begin_run` (5,275 ms on a real host). Now Stop answers at
/// once, the run ends stopped without waiting for the seal, and the input never reaches the engine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_a_slow_pre_run_checkpoint_answers_without_waiting_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    git_repo(&repo);
    let data = dir.path().join("data");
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

    // The first run's seal is held after it takes its locks, as a slow capture would be.
    let (entered, release) = host.inner.checkpoints.arm_seal_pause();
    assert!(fake.finish_turn(&tid, "first done"));
    tokio::time::timeout(Duration::from_secs(10), entered)
        .await
        .expect("the first run's seal started")
        .unwrap();

    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "req-second".into(),
        client_request_id: "checkpoint-stop-second".into(),
        thread_id: tid.clone(),
        text: "second".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    // run.started is written right before the checkpoint, so the second run is in it (the held
    // seal keeps it there).
    until("the second run's start", Duration::from_secs(10), || {
        host.store()
            .fold(&tid)
            .and_then(|f| f.active_run_id)
            .is_some_and(|run| run != first_run)
    })
    .await;
    let second_run = host.store().fold(&tid).unwrap().active_run_id.unwrap();

    let answered = tokio::time::timeout(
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
    .unwrap();
    assert_eq!(answered.run_id.as_ref(), Some(&second_run));

    // The run ends stopped while the seal is still held: begin_run did not wait for it.
    until("the stopped run to finish", Duration::from_secs(5), || {
        host.store()
            .fold(&tid)
            .is_some_and(|f| f.active_run_id.is_none())
    })
    .await;
    let fold = host.store().fold(&tid).unwrap();
    assert_eq!(fold.last_run_outcome, Some(RunOutcome::Interrupted));
    assert_eq!(
        fake.turn_texts(&tid).len(),
        1,
        "the stopped input reached the engine"
    );

    release.send(()).unwrap();
    host.shutdown().await;
}
