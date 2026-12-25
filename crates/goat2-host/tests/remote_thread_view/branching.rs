//! ui_thread_control.branch/1: a person rewinds, edits, switches and restores files of a thread that lives on another
//! machine. Everything happens on that machine; a thread with the same id on the person's own host is never touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_contracts::{RunId, ThreadCard, ThreadCreated, ThreadStatus};

use super::*;

const SHARED: &str = "thr_same_id_on_both";

fn create_in(host: &TestHost, id: &str, cwd: &Path, workspace: Option<Value>) -> ThreadId {
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = cwd.to_string_lossy().into_owned();
    let id = ThreadId::new(id);
    host.host
        .store()
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "Branches".into(),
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
                follow_up_mode: goat2_contracts::FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    id
}

/// One finished turn; `during` runs while the turn is open.
async fn turn(host: &TestHost, id: &ThreadId, key: &str, during: impl FnOnce()) -> RunId {
    let before = runs(host, id).len();
    host.host
        .command(
            serde_json::from_value(json!({"type":"send_input","reqId":key,"clientRequestId":key,"threadId":id,"text":format!("prompt {key}"),"mode":"followup"}))
                .unwrap(),
        )
        .await
        .unwrap();
    until("turn open", || host.fake.active_turn(id)).await;
    during();
    until("turn ended", || {
        host.fake.finish_turn(id, "answer").then_some(())
    })
    .await;
    idle(host, id, before + 1).await;
    runs(host, id).pop().unwrap()
}

async fn idle(host: &TestHost, id: &ThreadId, count: usize) {
    until("thread idle", || {
        (host.host.store().card(id)?.status == ThreadStatus::Idle && runs(host, id).len() >= count)
            .then_some(())
    })
    .await;
}

fn runs(host: &TestHost, id: &ThreadId) -> Vec<RunId> {
    lines(host, id)
        .into_iter()
        .filter_map(|event| match event {
            LogEvent::RunStarted(run) => Some(run.run_id),
            _ => None,
        })
        .collect()
}

fn lines(host: &TestHost, id: &ThreadId) -> Vec<LogEvent> {
    host.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .map(|line| line.event)
        .collect()
}

fn switches(host: &TestHost, id: &ThreadId) -> usize {
    lines(host, id)
        .iter()
        .filter(|event| matches!(event, LogEvent::BranchSwitched(_)))
        .count()
}

fn frame(kind: &str, key: &str, id: &ThreadId, target: &RunId, extra: Value) -> Value {
    let mut frame = json!({"type":kind,"reqId":key,"clientRequestId":key,"threadId":id,"targetRunId":target,"machine":remote()});
    frame
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    frame
}

async fn answer(ws: &mut UiSocket, frame: Value) -> Value {
    let key = frame["reqId"].clone();
    send(ws, frame).await;
    loop {
        let reply = receive(ws).await;
        if reply["reqId"] == key {
            return reply;
        }
    }
}

#[tokio::test]
async fn a_rewind_and_a_switch_run_on_the_owner_and_never_on_a_local_thread_with_the_same_id() {
    let mesh = Mesh::new().await;
    let id = create_in(&mesh.b, SHARED, Path::new("/tmp"), None);
    create_in(&mesh.a, SHARED, Path::new("/tmp"), None);
    turn(&mesh.b, &id, "one", || ()).await;
    let second = turn(&mesh.b, &id, "two", || ()).await;
    turn(&mesh.a, &id, "local-one", || ()).await;
    let local_before = lines(&mesh.a, &id).len();
    let mut ws = mesh.connect().await;

    let rewind = frame(
        "rewind_branch",
        "rewind",
        &id,
        &second,
        json!({"newText":"edited from A"}),
    );
    let done = answer(&mut ws, rewind.clone()).await;
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["value"]["branchSwitched"]["switched"], true, "{done}");
    until("edited turn open", || mesh.b.fake.active_turn(&id)).await;
    until("edited turn ended", || {
        mesh.b.fake.finish_turn(&id, "again").then_some(())
    })
    .await;
    idle(&mesh.b, &id, 3).await;
    assert!(
        mesh.b
            .fake
            .turn_texts(&id)
            .pop()
            .unwrap()
            .contains("edited from A"),
        "the owner's engine got the edited prompt"
    );

    // The same request key again is the same rewind, answered by the owner.
    let mut again = rewind;
    again["reqId"] = json!("rewind-again");
    let replay = answer(&mut ws, again).await;
    assert_eq!(replay["ok"], true, "{replay}");
    assert_eq!(
        replay["value"]["branchSwitched"]["seq"], done["value"]["branchSwitched"]["seq"],
        "{replay}"
    );
    assert_eq!(switches(&mesh.b, &id), 1, "one rewind in the owner's log");

    let back = answer(
        &mut ws,
        frame("switch_branch", "back", &id, &second, json!({})),
    )
    .await;
    assert_eq!(back["ok"], true, "{back}");
    assert_eq!(
        back["value"]["branchSwitched"]["activeHeadRunId"],
        json!(second),
        "{back}"
    );
    assert_eq!(switches(&mesh.b, &id), 2);
    assert_eq!(
        lines(&mesh.a, &id).len(),
        local_before,
        "the local thread with the same id is untouched"
    );
    drop(ws);
    mesh.close().await;
}

/// The owner keys its receipts by sender, so a key this machine's own UI used neither replays nor conflicts.
#[tokio::test]
async fn a_peer_request_key_never_replays_the_owners_own_request() {
    let mesh = Mesh::new().await;
    let id = create_in(&mesh.b, SHARED, Path::new("/tmp"), None);
    let first = turn(&mesh.b, &id, "one", || ()).await;
    let second = turn(&mesh.b, &id, "two", || ()).await;
    let mut own = frame("rewind_branch", "shared-key", &id, &second, json!({}));
    own.as_object_mut().unwrap().remove("machine");
    let own = mesh
        .b
        .host
        .command(serde_json::from_value(own).unwrap())
        .await;
    assert!(own.unwrap().branch_switched.unwrap().switched);

    let mut ws = mesh.connect().await;
    let peer = answer(
        &mut ws,
        frame("rewind_branch", "shared-key", &id, &first, json!({})),
    )
    .await;
    assert_eq!(peer["ok"], true, "{peer}");
    assert_eq!(
        peer["value"]["branchSwitched"]["executionMode"], "fresh_root",
        "{peer}"
    );
    assert_eq!(switches(&mesh.b, &id), 2);
    drop(ws);
    mesh.close().await;
}

#[tokio::test]
async fn this_machines_own_id_runs_here_and_an_unknown_machine_changes_nothing() {
    let mesh = Mesh::new().await;
    let id = create_in(&mesh.a, SHARED, Path::new("/tmp"), None);
    turn(&mesh.a, &id, "one", || ()).await;
    let second = turn(&mesh.a, &id, "two", || ()).await;
    let mut ws = mesh.connect().await;

    let before = lines(&mesh.a, &id).len();
    for kind in ["rewind_branch", "switch_branch"] {
        let mut unknown = frame(kind, &format!("unknown-{kind}"), &id, &second, json!({}));
        unknown["machine"] = json!({"nodeId":"device-gone","name":"gone"});
        let refused = answer(&mut ws, unknown).await;
        assert_eq!(refused["ok"], false, "{refused}");
    }
    assert_eq!(lines(&mesh.a, &id).len(), before, "nothing ran locally");

    let mut own = frame("rewind_branch", "own", &id, &second, json!({}));
    own["machine"] = json!({"nodeId":"device-a","name":"device-a"});
    let done = answer(&mut ws, own).await;
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(switches(&mesh.a, &id), 1);
    drop(ws);
    mesh.close().await;
}

/// An owned worktree on B with one finished turn that changed `a.txt`.
struct FileThread {
    _dir: tempfile::TempDir,
    wt: PathBuf,
    id: ThreadId,
    run: RunId,
}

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

async fn file_thread(owner: &TestHost) -> FileThread {
    let dir = tempfile::tempdir().unwrap();
    let (main, wt) = (dir.path().join("main"), dir.path().join("wt"));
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
    let id = create_in(
        owner,
        "thr_files",
        &wt,
        Some(
            json!({"mode":"worktree","root":main,"worktreePath":wt,"branch":"goat/e2e","baseRef":null,"managed":true,"preparation":"ready"}),
        ),
    );
    let edited = wt.join("a.txt");
    let run = turn(owner, &id, "edit", || {
        std::fs::write(&edited, "turn one\n").unwrap();
    })
    .await;
    let svc = owner.host.checkpoints().expect("checkpoints");
    assert!(
        svc.has_checkpoint(&id, wt.to_str().unwrap(), 1).await,
        "turn 1 sealed"
    );
    FileThread {
        _dir: dir,
        wt,
        id,
        run,
    }
}

impl FileThread {
    fn text(&self) -> String {
        std::fs::read_to_string(self.wt.join("a.txt")).unwrap()
    }

    /// The previewed plan's hash. Peer diff reads share one limit per process, so tests running beside this one can
    /// use it up: a preview refused as busy is asked again, as a person would.
    async fn plan(&self, ws: &mut UiSocket, key: &str) -> Value {
        let start = std::time::Instant::now();
        loop {
            let planned = answer(ws, json!({"type":"checkpoint_restore","reqId":key,"threadId":self.id,"checkpointId":"turn:0","dryRun":true,"machine":remote()})).await;
            if planned["code"] != "busy" {
                assert_eq!(planned["answer"]["status"], "planned", "{planned}");
                return planned["answer"]["plan"]["planHash"].clone();
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{planned}");
            // discipline-allow: test-fixed-sleep one step of a poll bounded to 10 s by the assert above
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test]
async fn a_restore_is_previewed_applied_and_undone_on_the_owner() {
    let mesh = Mesh::new().await;
    let files = file_thread(&mesh.b).await;
    let mut ws = mesh.connect().await;
    let status = answer_sub(&mut ws).await;
    assert_eq!(status["remoteConversationBranching"], true, "{status}");

    let hash = files.plan(&mut ws, "plan").await;
    assert_eq!(files.text(), "turn one\n", "a preview writes nothing");
    let applied = answer(&mut ws, json!({"type":"checkpoint_restore","reqId":"apply","threadId":files.id,"checkpointId":"turn:0","dryRun":false,"expectedPlanHash":hash,"machine":remote()})).await;
    assert_eq!(applied["answer"]["status"], "restored", "{applied}");
    assert_eq!(files.text(), "turn zero\n");
    let undone = answer(&mut ws, json!({"type":"checkpoint_redo","reqId":"undo","threadId":files.id,"redoId":applied["answer"]["redoId"],"machine":remote()})).await;
    assert_eq!(undone["type"], "checkpoint_redo", "{undone}");
    assert_eq!(undone["answer"]["status"], "restored", "{undone}");
    assert_eq!(files.text(), "turn one\n");
    drop(ws);
    mesh.close().await;
}

async fn answer_sub(ws: &mut UiSocket) -> Value {
    send(ws, json!({"type":"subscribe_host_status","subId":"hs"})).await;
    loop {
        let reply = receive(ws).await;
        if reply["type"] == "host_status" {
            return reply;
        }
    }
}

#[tokio::test]
async fn a_rewind_with_files_needs_the_previewed_plan_and_a_refusal_keeps_the_session() {
    let mesh = Mesh::new().await;
    let files = file_thread(&mesh.b).await;
    let mut ws = mesh.connect().await;
    let before = lines(&mesh.b, &files.id).len();
    let stops = |host: &TestHost| {
        host.fake
            .calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Shutdown { .. }))
            .count()
    };
    let stopped = stops(&mesh.b);

    let bare = answer(
        &mut ws,
        frame(
            "rewind_branch",
            "bare",
            &files.id,
            &files.run,
            json!({"restoreCheckpointTurn":0}),
        ),
    )
    .await;
    assert_eq!(bare["error"]["reason"], "invalid_request", "{bare}");
    let hash = files.plan(&mut ws, "plan").await;
    std::fs::write(files.wt.join("a.txt"), "edited after the preview\n").unwrap();
    let stale = answer(
        &mut ws,
        frame(
            "rewind_branch",
            "stale",
            &files.id,
            &files.run,
            json!({"newText":"x","restoreCheckpointTurn":0,"expectedPlanHash":hash}),
        ),
    )
    .await;
    assert_eq!(
        stale["value"]["checkpointRestore"]["refusal"]["reason"], "stalePlan",
        "{stale}"
    );
    assert_eq!(files.text(), "edited after the preview\n");
    assert_eq!(lines(&mesh.b, &files.id).len(), before, "no log line");
    assert_eq!(stops(&mesh.b), stopped, "the session is still open");

    let hash = files.plan(&mut ws, "plan-2").await;
    let done = answer(
        &mut ws,
        frame(
            "rewind_branch",
            "files",
            &files.id,
            &files.run,
            json!({"restoreCheckpointTurn":0,"expectedPlanHash":hash}),
        ),
    )
    .await;
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(
        done["value"]["checkpointRestore"]["status"], "restored",
        "{done}"
    );
    assert_eq!(
        done["value"]["branchSwitched"]["restoredCheckpointTurn"], 0,
        "{done}"
    );
    assert_eq!(files.text(), "turn zero\n");
    assert_eq!(switches(&mesh.b, &files.id), 1);
    drop(ws);
    mesh.close().await;
}

#[tokio::test]
async fn a_peer_without_control_changes_nothing() {
    let mesh = Mesh::new().await;
    let files = file_thread(&mesh.b).await;
    let mut ws = mesh.connect().await;
    let hash = files.plan(&mut ws, "plan").await;
    let before = lines(&mesh.b, &files.id).len();
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    for refused in [
        frame(
            "rewind_branch",
            "w-rewind",
            &files.id,
            &files.run,
            json!({"newText":"x"}),
        ),
        frame(
            "switch_branch",
            "w-switch",
            &files.id,
            &files.run,
            json!({}),
        ),
    ] {
        let refused = answer(&mut ws, refused).await;
        assert_eq!(refused["ok"], false, "{refused}");
    }
    for refused in [
        json!({"type":"checkpoint_restore","reqId":"w-plan","threadId":files.id,"checkpointId":"turn:0","dryRun":true,"machine":remote()}),
        json!({"type":"checkpoint_restore","reqId":"w-apply","threadId":files.id,"checkpointId":"turn:0","dryRun":false,"expectedPlanHash":hash,"machine":remote()}),
        json!({"type":"checkpoint_redo","reqId":"w-redo","threadId":files.id,"redoId":"a".repeat(40),"machine":remote()}),
    ] {
        let refused = answer(&mut ws, refused).await;
        assert_eq!(refused["type"], "error", "{refused}");
    }
    assert_eq!(lines(&mesh.b, &files.id).len(), before);
    assert_eq!(files.text(), "turn one\n");
    drop(ws);
    mesh.close().await;
}

/// The grant is read again right before the first file is written.
#[tokio::test]
async fn a_peer_that_loses_control_during_the_restore_writes_nothing() {
    for with_rewind in [false, true] {
        let mesh = Mesh::new().await;
        let files = file_thread(&mesh.b).await;
        let mut ws = mesh.connect().await;
        let hash = files.plan(&mut ws, "plan").await;
        let before = lines(&mesh.b, &files.id).len();
        let (entered, release) = mesh.b.host.checkpoints().unwrap().arm_restore_pause();
        let request = if with_rewind {
            frame(
                "rewind_branch",
                "late",
                &files.id,
                &files.run,
                json!({"newText":"x","restoreCheckpointTurn":0,"expectedPlanHash":hash}),
            )
        } else {
            json!({"type":"checkpoint_restore","reqId":"late","threadId":files.id,"checkpointId":"turn:0","dryRun":false,"expectedPlanHash":hash,"machine":remote()})
        };
        send(&mut ws, request).await;
        tokio::time::timeout(Duration::from_secs(10), entered)
            .await
            .expect("the restore reached its last check")
            .unwrap();
        mesh.access.set_member_role("node-a", PeerRole::Worker);
        release.send(()).unwrap();
        loop {
            let reply = receive(&mut ws).await;
            if reply["reqId"] == "late" {
                assert_ne!(reply["answer"]["status"], "restored", "{reply}");
                assert!(reply["value"]["branchSwitched"].is_null(), "{reply}");
                break;
            }
        }
        assert_eq!(files.text(), "turn one\n", "rewind {with_rewind}");
        assert_eq!(
            lines(&mesh.b, &files.id).len(),
            before,
            "rewind {with_rewind}"
        );
        drop(ws);
        mesh.close().await;
    }
}

/// An owner without the capability would refuse the frames; it is told apart before anything is sent.
#[tokio::test]
async fn an_older_owner_is_never_sent_a_branch_or_restore_frame() {
    /// Text frames received, connections opened and connections read to their end.
    #[derive(Clone, Default)]
    struct OlderOwner {
        frames: Arc<AtomicUsize>,
        opened: Arc<AtomicUsize>,
        ended: Arc<AtomicUsize>,
    }
    #[async_trait]
    impl PeerDialer for OlderOwner {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            use goat2_host::ws::peer as p;
            let (client, server) = tokio::io::duplex(1 << 16);
            let seen = self.clone();
            seen.opened.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = goat2_contracts::HostFrame::MeshHello {
                    hello: goat2_contracts::MeshHello {
                        protocol_version: p::MESH_PROTOCOL,
                        min_protocol_version: p::MESH_MIN_PROTOCOL,
                        // Everything a current owner has except the new capability.
                        capabilities: p::MESH_CAPABILITIES
                            .iter()
                            .filter(|c| **c != "ui_thread_control.branch/1")
                            .map(|c| (*c).to_owned())
                            .collect(),
                        host_version: "older".into(),
                    },
                    machine: serde_json::from_value(json!({"nodeId":"device-b","name":"device-b"}))
                        .unwrap(),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if matches!(message, Message::Text(_)) {
                        seen.frames.fetch_add(1, Ordering::SeqCst);
                    }
                }
                seen.ended.fetch_add(1, Ordering::SeqCst);
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "node-b".into(),
                peer_name: "B".into(),
                expect_device: Some("device-b".into()),
            })
        }
    }
    let mesh = Mesh::new().await;
    let id = create_in(&mesh.a, SHARED, Path::new("/tmp"), None);
    let run = turn(&mesh.a, &id, "one", || ()).await;
    let before = lines(&mesh.a, &id).len();
    let owner = OlderOwner::default();
    mesh.a.host.set_peer_dialer(Arc::new(owner.clone()));
    let mut ws = mesh.connect().await;
    for request in [
        frame("rewind_branch", "rewind", &id, &run, json!({"newText":"x"})),
        frame("switch_branch", "switch", &id, &run, json!({})),
        json!({"type":"checkpoint_restore","reqId":"plan","threadId":id,"checkpointId":"turn:0","dryRun":true,"machine":remote()}),
        json!({"type":"checkpoint_redo","reqId":"redo","threadId":id,"redoId":"a".repeat(40),"machine":remote()}),
    ] {
        let refused = answer(&mut ws, request).await;
        let reason = if refused["type"] == "error" {
            &refused["code"]
        } else {
            &refused["error"]["reason"]
        };
        assert_eq!(reason, "remote_outdated", "{refused}");
        assert!(
            refused.to_string().contains("Update GOAT 2 on"),
            "{refused}"
        );
    }
    // Counted once the owner has read every connection to its end, so a late frame cannot be missed.
    until("every connection ended", || {
        let opened = owner.opened.load(Ordering::SeqCst);
        (opened > 0 && owner.ended.load(Ordering::SeqCst) == opened).then_some(())
    })
    .await;
    assert_eq!(owner.frames.load(Ordering::SeqCst), 0, "nothing was sent");
    assert_eq!(lines(&mesh.a, &id).len(), before, "nothing ran locally");
    drop(ws);
    mesh.close().await;
}

/// Access that ends after the files were restored but before the branch is written: the files come back and
/// the log keeps its old branch.
#[tokio::test]
async fn a_restore_is_undone_when_access_ends_before_the_branch_is_written() {
    let mesh = Mesh::new().await;
    let files = file_thread(&mesh.b).await;
    let mut ws = mesh.connect().await;
    let hash = files.plan(&mut ws, "plan").await;
    let before = lines(&mesh.b, &files.id).len();
    let probe = files.wt.join("a.txt");
    // Allowed exactly until the restore has replaced the file.
    let caller = goat2_host_mesh::caller_authority::CallerAuthority::new(move || {
        std::fs::read_to_string(&probe).is_ok_and(|text| text == "turn one\n")
    });
    let mut rewind = frame(
        "rewind_branch",
        "late",
        &files.id,
        &files.run,
        json!({"newText":"x","restoreCheckpointTurn":0,"expectedPlanHash":hash}),
    );
    rewind.as_object_mut().unwrap().remove("machine");
    let refused = caller
        .scope(mesh.b.host.command(serde_json::from_value(rewind).unwrap()))
        .await
        .expect_err("the branch is not written");
    assert!(refused.message.contains("restored back"), "{refused:?}");
    assert_eq!(files.text(), "turn one\n");
    assert_eq!(lines(&mesh.b, &files.id).len(), before);
    // The thread still works.
    turn(&mesh.b, &files.id, "after", || ()).await;
    drop(ws);
    mesh.close().await;
}

/// A restore whose caller loses access after the first file was written finishes, and its undo record stays:
/// the answer names it and this machine's own diff list still offers it.
#[tokio::test]
async fn a_restore_that_outlives_its_callers_access_stays_undoable_on_the_owner() {
    use goat2_host_ports::checkpoint_restore as restore;
    let mesh = Mesh::new().await;
    let files = file_thread(&mesh.b).await;
    let mut ws = mesh.connect().await;
    let hash = files.plan(&mut ws, "plan").await;
    let (probe, svc) = (files.wt.join("a.txt"), mesh.b.host.checkpoints().unwrap());
    // Allowed exactly until the restore has replaced the file.
    let caller = goat2_host_mesh::caller_authority::CallerAuthority::new(move || {
        std::fs::read_to_string(&probe).is_ok_and(|text| text == "turn one\n")
    });
    let owner = || std::sync::Arc::new(mesh.b.host.clone());
    let applied = serde_json::to_value(
        caller
            .scope(restore::serve_checkpoint_restore(
                owner(),
                &svc,
                &files.id,
                "turn:0",
                false,
                Some(hash.as_str().unwrap()),
            ))
            .await
            .expect("the restore was allowed when it wrote"),
    )
    .unwrap();
    assert_eq!(applied["status"], "restored", "{applied}");
    assert_ne!(files.text(), "turn one\n");
    let cwd = files.wt.to_str().unwrap();
    let kept = svc
        .checkpoint_redo_id(&files.id, cwd)
        .await
        .expect("an undo record");
    assert_eq!(applied["redoId"], kept);
    restore::serve_checkpoint_redo(owner(), &svc, &files.id, &kept)
        .await
        .unwrap();
    assert_eq!(files.text(), "turn one\n");
    drop(ws);
    mesh.close().await;
}

/// A branch switch reads the caller's access again when the thread gets to it, and again right before the log
/// line: access that ended at either point leaves the branch as it was.
#[tokio::test]
async fn a_switch_whose_caller_lost_access_writes_nothing() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mesh = Mesh::new().await;
    let id = create_in(&mesh.b, "switch-access", Path::new("/tmp"), None);
    let first = turn(&mesh.b, &id, "one", || ()).await;
    let mut rewind = frame("rewind_branch", "edit", &id, &first, json!({}));
    rewind.as_object_mut().unwrap().remove("machine");
    mesh.b
        .host
        .command(serde_json::from_value(rewind).unwrap())
        .await
        .unwrap();
    let before = switches(&mesh.b, &id);
    for reads in 0..2 {
        let left = AtomicUsize::new(reads);
        let caller = goat2_host_mesh::caller_authority::CallerAuthority::new(move || {
            left.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
        });
        let mut switch = frame(
            "switch_branch",
            &format!("late-{reads}"),
            &id,
            &first,
            json!({}),
        );
        switch.as_object_mut().unwrap().remove("machine");
        let refused = caller
            .scope(mesh.b.host.command(serde_json::from_value(switch).unwrap()))
            .await
            .expect_err("the switch is refused");
        assert!(
            refused.message.contains("Access to this thread ended"),
            "{refused:?}"
        );
        assert_eq!(
            switches(&mesh.b, &id),
            before,
            "access ended after {reads} reads"
        );
    }
    mesh.close().await;
}
