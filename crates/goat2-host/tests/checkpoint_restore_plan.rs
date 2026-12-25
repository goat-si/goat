//! Host end-to-end tests for `checkpoint_restore` / `checkpoint_redo` over the UI WebSocket and the restore
//! safety gate's admission half (part 2-02 §3.1-3.2), including the `checkpointRestorePlan` host status flag.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{FollowUpMode, RunId, ThreadCard, ThreadCreated, ThreadId, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use goat2_host::ws::router;
use serde_json::{Value, json};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

type UiSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

fn git(dir: &Path, args: &[&str]) {
    let out = goat2_host_testkit::git()
        .current_dir(dir)
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn create(store: &LaneAStore, id: &str, cwd: &Path, workspace: Option<Value>) -> ThreadId {
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = cwd.to_string_lossy().into_owned();
    let thread = ThreadId::new(id);
    store
        .create(
            &thread,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: id.into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: workspace.map(|w| serde_json::from_value(w).unwrap()),
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    thread
}

fn worktree_workspace(root: &Path, wt: &Path) -> Value {
    json!({"mode": "worktree", "root": root, "worktreePath": wt, "branch": "goat/e2e", "baseRef": null, "managed": true, "preparation": "ready"})
}

struct Harness {
    _dir: tempfile::TempDir,
    store: Arc<LaneAStore>,
    host: Host,
    main: std::path::PathBuf,
    wt: std::path::PathBuf,
    owner: ThreadId,
    local: ThreadId,
    url: String,
    server: tokio::task::JoinHandle<()>,
}

async fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main");
    let wt = dir.path().join("wt");
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    std::fs::write(main.join("a.txt"), "turn zero\n").unwrap();
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "initial"]);
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "goat/e2e",
            wt.to_str().unwrap(),
        ],
    );
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let (store, _) = LaneAStore::open(&data).unwrap();
    let owner = create(
        &store,
        "thr-owner",
        &wt,
        Some(worktree_workspace(&main, &wt)),
    );
    let local = create(&store, "thr-local", &main, None);
    let store = Arc::new(store);
    let opts = HostOptions::new(data.clone(), 1, "ui-token".into(), "/tmp".into());
    let host = Host::open(
        opts,
        store.clone(),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Harness {
        _dir: dir,
        store,
        host,
        main,
        wt,
        owner,
        local,
        url,
        server,
    }
}

impl Harness {
    async fn connect(&self) -> UiSocket {
        tokio_tungstenite::connect_async(&self.url).await.unwrap().0
    }

    /// Captures turn 0 (before the run) and turn 1 (after `edit`) through the host's checkpoint service.
    async fn turn(&self, thread: &ThreadId, cwd: &Path, run: &str, edit: impl FnOnce(&Path)) {
        let svc = self.host.checkpoints().expect("checkpoints");
        let (cwd_s, run) = (cwd.to_string_lossy().into_owned(), RunId::new(run));
        svc.before_run_with(
            thread,
            &cwd_s,
            &run,
            goat2_host::checkpoint::PreviousRun::None,
        )
        .await;
        edit(cwd);
        svc.after_run(thread, &cwd_s, &run);
        // has_checkpoint waits for the run's pending seal first.
        assert!(svc.has_checkpoint(thread, &cwd_s, 1).await, "turn 1 sealed");
    }

    async fn close(self) {
        self.host.shutdown().await;
        self.server.abort();
        drop(self.store);
    }
}

async fn ask(ws: &mut UiSocket, frame: Value) -> Value {
    let (field, key) = match frame.get("reqId") {
        Some(id) => ("reqId", id.clone()),
        None => ("subId", frame["subId"].clone()),
    };
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value[field] == key {
                return value;
            }
        }
        panic!("socket closed");
    })
    .await
    .expect("answer")
}

#[tokio::test]
async fn a_worktree_thread_previews_applies_and_redoes_over_the_websocket() {
    let h = harness().await;
    h.turn(&h.owner, &h.wt, "run-1", |wt| {
        std::fs::write(wt.join("a.txt"), "turn one\n").unwrap()
    })
    .await;
    let mut ws = h.connect().await;

    let status = ask(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    assert_eq!(status["type"], "host_status", "{status}");
    assert_eq!(status["checkpointRestorePlan"], true, "{status}");

    let planned = ask(&mut ws, json!({"type": "checkpoint_restore", "reqId": "p1", "threadId": h.owner, "checkpointId": "turn:0", "dryRun": true})).await;
    assert_eq!(planned["type"], "checkpoint_restore", "{planned}");
    let plan = &planned["answer"]["plan"];
    assert_eq!(planned["answer"]["status"], "planned", "{planned}");
    assert_eq!(plan["modified"], json!([{"path": "a.txt"}]), "{plan}");
    assert!(
        plan.get("restoreBlocked").is_none(),
        "an owned worktree is not blocked: {plan}"
    );
    assert!(
        plan["unifiedDiff"]
            .as_str()
            .unwrap()
            .contains("-turn one\n+turn zero\n"),
        "{plan}"
    );
    assert_eq!(
        std::fs::read_to_string(h.wt.join("a.txt")).unwrap(),
        "turn one\n",
        "a dry run writes nothing"
    );

    let applied = ask(&mut ws, json!({"type": "checkpoint_restore", "reqId": "a1", "threadId": h.owner, "checkpointId": "turn:0", "dryRun": false, "expectedPlanHash": plan["planHash"]})).await;
    assert_eq!(applied["answer"]["status"], "restored", "{applied}");
    assert_eq!(
        std::fs::read_to_string(h.wt.join("a.txt")).unwrap(),
        "turn zero\n"
    );
    let redo_id = applied["answer"]["redoId"].as_str().unwrap().to_owned();

    let diff = ask(
        &mut ws,
        json!({"type": "vcs_diff", "reqId": "d1", "threadId": h.owner, "scope": "turn"}),
    )
    .await;
    assert_eq!(
        diff["diff"]["redoId"], redo_id,
        "the redo record survives a reload: {diff}"
    );
    assert_eq!(
        diff["diff"]["redoPhase"], "restored",
        "the redo phase is restored right after restore: {diff}"
    );

    let redone = ask(
        &mut ws,
        json!({"type": "checkpoint_redo", "reqId": "r1", "threadId": h.owner, "redoId": redo_id}),
    )
    .await;
    assert_eq!(redone["type"], "checkpoint_redo", "{redone}");
    assert_eq!(redone["answer"]["status"], "restored", "{redone}");
    assert_eq!(
        std::fs::read_to_string(h.wt.join("a.txt")).unwrap(),
        "turn one\n",
        "redo brings the files back"
    );
    let diff2 = ask(
        &mut ws,
        json!({"type": "vcs_diff", "reqId": "d2", "threadId": h.owner, "scope": "turn"}),
    )
    .await;
    assert_eq!(
        diff2["diff"]["redoPhase"], "undone",
        "the redo phase flips to undone after undo: {diff2}"
    );

    let stale = ask(
        &mut ws,
        json!({"type": "checkpoint_redo", "reqId": "r2", "threadId": h.owner, "redoId": redo_id}),
    )
    .await;
    assert_eq!(
        stale["answer"]["refusal"]["reason"], "redoUnavailable",
        "{stale}"
    );
    let missing_hash = ask(&mut ws, json!({"type": "checkpoint_restore", "reqId": "m1", "threadId": h.owner, "checkpointId": "turn:0", "dryRun": false})).await;
    assert_eq!(
        missing_hash["type"], "error",
        "applying needs expectedPlanHash: {missing_hash}"
    );
    h.close().await;
}

#[tokio::test]
async fn admission_refuses_a_local_folder_and_a_shared_worktree_with_both_ways_forward() {
    let h = harness().await;
    h.turn(&h.owner, &h.wt, "run-1", |wt| {
        std::fs::write(wt.join("a.txt"), "turn one\n").unwrap()
    })
    .await;
    let mut ws = h.connect().await;

    let local = ask(&mut ws, json!({"type": "checkpoint_restore", "reqId": "l1", "threadId": h.local, "checkpointId": "turn:0", "dryRun": false, "expectedPlanHash": "0".repeat(64)})).await;
    let refusal = &local["answer"]["refusal"];
    assert_eq!(local["answer"]["status"], "refused", "{local}");
    assert_eq!(refusal["reason"], "notIsolatedWorktree", "{local}");
    assert_eq!(
        refusal["alternatives"],
        json!(["transcriptOnlyRewind", "isolatedWorktreeFork"]),
        "{local}"
    );
    assert_eq!(
        std::fs::read_to_string(h.main.join("a.txt")).unwrap(),
        "turn zero\n"
    );

    // A second thread working in the same worktree: the preview warns and applying is refused.
    let twin = create(
        &h.store,
        "thr-twin",
        &h.wt,
        Some(worktree_workspace(&h.main, &h.wt)),
    );
    let planned = ask(&mut ws, json!({"type": "checkpoint_restore", "reqId": "p1", "threadId": h.owner, "checkpointId": "turn:0", "dryRun": true})).await;
    let blocked = &planned["answer"]["plan"]["restoreBlocked"];
    assert_eq!(blocked["reason"], "sharedWorkspace", "{planned}");
    assert_eq!(blocked["conflictingThreadIds"], json!([twin]), "{planned}");
    let hash = planned["answer"]["plan"]["planHash"].clone();
    let refused = ask(&mut ws, json!({"type": "checkpoint_restore", "reqId": "a1", "threadId": h.owner, "checkpointId": "turn:0", "dryRun": false, "expectedPlanHash": hash})).await;
    assert_eq!(
        refused["answer"]["refusal"]["reason"], "sharedWorkspace",
        "{refused}"
    );
    assert_eq!(
        std::fs::read_to_string(h.wt.join("a.txt")).unwrap(),
        "turn one\n",
        "refused at admission: nothing written"
    );
    h.close().await;
}
