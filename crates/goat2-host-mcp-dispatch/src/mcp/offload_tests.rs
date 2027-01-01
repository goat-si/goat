//! offload_thread end to end on one machine: a real host and worktree as the source, and as the target
//! a second clone behind the real pack handoff receiver. Only the connection and the target's own
//! thread start are stand-ins.

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    EngineConfig, FollowUpMode, InputMode, ModelSelection, RuntimeMode, ThreadCreated,
    ThreadEnvMode, ThreadKind, ThreadWorkspace,
};
use goat2_host_worktree::carry::pack_handoff::rpc::handle_pack_handoff_rpc;

use super::*;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;

const KEY: &str = "github.com/acme/app";

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn machine(node: &str) -> MachineRef {
    MachineRef {
        node_id: node.into(),
        name: node.into(),
    }
}

struct Source {
    _dir: tempfile::TempDir,
    host: Host,
    thread: ThreadId,
    worktree: PathBuf,
    /// The target's clone of the same project.
    clone: PathBuf,
}

/// A thread whose run is going on in its own worktree, with a commit and an unsaved file there.
async fn source() -> Source {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (repo, clone, worktree) = (root.join("app"), root.join("clone"), root.join("wt"));
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    // The host reads the card's repository key from here, and keeps it that way.
    git(
        &repo,
        &["remote", "add", "origin", "https://github.com/acme/app"],
    );
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    git(&root, &["clone", "-q", "app", "clone"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            worktree.to_str().unwrap(),
        ],
    );
    std::fs::write(worktree.join("b.txt"), "two\n").unwrap();
    git(&worktree, &["add", "-A"]);
    git(&worktree, &["commit", "-q", "-m", "second"]);
    std::fs::write(worktree.join("unsaved.txt"), "three\n").unwrap();

    let data = root.join("data");
    std::fs::create_dir(&data).unwrap();
    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let options = HostOptions::new(data.clone(), 1, "t".into(), root.display().to_string())
        .with_peer_tools(Arc::new(crate::McpDispatch));
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(engine),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(machine("here"));
    host.start(&[]).await.unwrap();
    let thread = ThreadId::new("thr-move");
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "Fix the parser".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: Some(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: repo.display().to_string(),
            worktree_path: Some(worktree.display().to_string()),
            branch: Some("feat".into()),
            base_ref: Some("main".into()),
            managed: true,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        }),
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: worktree.display().to_string(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    host.create(&thread, created).unwrap();
    let source = Source {
        _dir: dir,
        host,
        thread,
        worktree,
        clone,
    };
    say(
        &source.host,
        &source.thread,
        &format!("fix the parser with {}", token()),
    )
    .await;
    source
        .host
        .store()
        .update_repository_metadata(&source.thread, Some(KEY.into()), None, None)
        .unwrap();
    source
}

/// Shaped like a credential, and not one.
fn token() -> String {
    format!("ghp_{}", "aB3dE6gH9j".repeat(4).get(..36).unwrap())
}

/// A person's message, and the run it starts.
async fn say(host: &Host, thread: &ThreadId, text: &str) {
    let id = goat2_host_kit::util::new_id("say");
    let frame = ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: id.clone(),
        client_request_id: id,
        thread_id: thread.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    WsHost::command(host, frame).await.unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while active(host, thread).is_none() {
        // discipline-allow: test-wall-clock bounds the poll below at 10 s, no timing is asserted
        assert!(std::time::Instant::now() < end, "no run started");
        // discipline-allow: test-fixed-sleep bounded poll of host state (10 s cap), no child output read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn active(host: &Host, thread: &ThreadId) -> Option<goat2_contracts::RunId> {
    host.store().card(thread)?.active_run_id
}

fn archived(source: &Source) -> bool {
    let card = source.host.store().card(&source.thread).unwrap();
    card.archived_at.is_some()
}

struct Target<'a> {
    source: &'a Source,
    /// Its projects carry this repository.
    key: &'static str,
    /// What each start answers, in order; then it starts.
    refusals: Mutex<Vec<StartFailure>>,
    /// The person writes in the source while the work is placed.
    reused: bool,
    legacy: bool,
    starts: Mutex<Vec<Value>>,
    /// Pack messages that carried work.
    sent: AtomicUsize,
}

impl<'a> Target<'a> {
    fn new(source: &'a Source) -> Self {
        Self {
            source,
            key: KEY,
            refusals: Mutex::default(),
            reused: false,
            legacy: false,
            starts: Mutex::default(),
            sent: AtomicUsize::new(0),
        }
    }

    fn refusing(self, unknown: bool) -> Self {
        self.refusals.lock().unwrap().push(StartFailure {
            unknown,
            message: "no answer".into(),
        });
        self
    }

    fn worktrees(&self) -> usize {
        git(&self.source.clone, &["worktree", "list"])
            .lines()
            .count()
    }
}

#[async_trait::async_trait]
impl MoveTarget for Target<'_> {
    async fn options(&self) -> Result<MachineNewThreadOptions, String> {
        let mut provider: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
        ))
        .unwrap();
        provider["instanceId"] = json!("codex");
        provider["enabled"] = json!(true);
        provider["probe"]["status"] = json!("ready");
        Ok(serde_json::from_value(json!({
            "projects": [{
                "id": "prj-there", "title": "app", "workspaceRoot": self.source.clone,
                "repositoryIdentity": {
                    "canonicalKey": self.key,
                    "locator": {"source": "git-remote", "remoteName": "origin", "remoteUrl": "https://github.com/acme/app"},
                },
                "defaultModelSelection": null, "scripts": [],
                "createdAt": "2026-12-22T00:00:00Z", "updatedAt": "2026-12-22T00:00:00Z", "deletedAt": null,
            }],
            "providers": [provider],
            "worktreeProjectIds": ["prj-there"],
        }))
        .unwrap())
    }

    async fn pack(&self, action: &str, move_id: &str, payload: Value) -> Result<Value, String> {
        if action != "probe" {
            // Nothing leaves before the source is stopped and archived.
            assert!(archived(self.source));
            self.sent.fetch_add(1, Ordering::SeqCst);
        }
        if action == "stage_chunk" {
            let chunk = &payload["chunk"];
            assert_eq!(chunk.get("bytesHex").is_some(), self.legacy);
            assert_eq!(chunk.get("bytesBase64").is_some(), !self.legacy);
        }
        if action == "restore" && self.reused {
            say(
                &self.source.host,
                &self.source.thread,
                "wait, one more thing",
            )
            .await;
        }
        let data = self.source.clone.with_file_name("target-data");
        let roots = [self.source.clone.clone(), data.join("worktrees")];
        let mut answer = handle_pack_handoff_rpc(&data, &roots, action, move_id, Some(payload))
            .await
            .map_err(|(code, why)| format!("{code}: {why}"))?;
        if action == "probe" && self.legacy {
            answer.as_object_mut().unwrap().remove("supportsBase64");
        }
        Ok(answer)
    }

    async fn start(&self, frame: ClientFrame) -> Result<ThreadId, StartFailure> {
        assert!(archived(self.source));
        self.starts
            .lock()
            .unwrap()
            .push(serde_json::to_value(frame).unwrap());
        match self.refusals.lock().unwrap().pop() {
            Some(refusal) => Err(refusal),
            None => Ok(ThreadId::new("thr-there")),
        }
    }
}

fn fresh(source: &Source) -> (Saved, Move) {
    let saved = Saved::of(&source.host.options().data_dir, &source.thread);
    let record = Move {
        id: "mv-1".into(),
        requests: vec!["req-1".into()],
        thread_id: source.thread.clone(),
        target: machine("there"),
        phase: ThreadOffloadPhase::Checking,
        message: None,
        new_thread_id: None,
        captured_runs: 0,
        work: None,
    };
    saved.save(&record).unwrap();
    (saved, record)
}

fn claim(saved: &Saved) -> Driving {
    Driving::claim(saved).unwrap()
}

fn ask(source: &Source, request: &str, node: &str, abandon: Option<bool>) -> ClientFrame {
    ClientFrame::OffloadThread {
        req_id: request.into(),
        client_request_id: request.into(),
        thread_id: source.thread.clone(),
        machine: None,
        source_node_id: node.into(),
        target_node_id: Some("there".into()),
        abandon,
    }
}

/// The host's notices in the source thread.
fn notices(source: &Source) -> Vec<String> {
    source::read_source_lines(source.host.store().as_ref(), &source.thread)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::UserNotified(note) => Some(note.text),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_running_thread_continues_there_with_its_unsaved_work() {
    let source = source().await;
    let target = Target::new(&source);
    let (saved, record) = fresh(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;

    let record = saved.load().unwrap().unwrap();
    assert_eq!(
        record.phase,
        ThreadOffloadPhase::Moved,
        "{:?}",
        record.message
    );
    assert_eq!(record.new_thread_id, Some(ThreadId::new("thr-there")));
    let start = target.starts.lock().unwrap()[0].clone();
    let there = PathBuf::from(start["workspaceStrategy"]["worktreePath"].as_str().unwrap());
    for (file, content) in [
        ("a.txt", "one\n"),
        ("b.txt", "two\n"),
        ("unsaved.txt", "three\n"),
    ] {
        assert_eq!(std::fs::read_to_string(there.join(file)).unwrap(), content);
    }
    assert_eq!(git(&there, &["status", "--porcelain"]), "?? unsaved.txt");
    assert_eq!(
        start["workspaceStrategy"]["branch"],
        git(&there, &["branch", "--show-current"])
    );
    assert_eq!(
        (&start["projectId"], &start["title"]),
        (&json!("prj-there"), &json!("Fix the parser"))
    );
    let text = start["text"].as_str().unwrap();
    assert!(text.contains("fix the parser"), "{text}");
    assert!(!text.contains(&token()), "a credential left the machine");
    // The source is stopped and put away, with its folder as it was. The copy of its work is gone.
    assert!(archived(&source));
    assert_eq!(active(&source.host, &source.thread), None);
    assert!(source.worktree.join("unsaved.txt").exists());
    assert!(!saved.pack().exists());
}

#[tokio::test]
async fn a_lost_start_answer_is_asked_again_and_never_placed_twice() {
    let source = source().await;
    let target = Target::new(&source).refusing(true);
    let (saved, record) = fresh(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Starting);
    assert!(record.open() && record.message.as_ref().unwrap().contains("did not confirm"));
    assert!(
        archived(&source),
        "the source must not run beside a possible continuation"
    );
    let (sent, worktrees) = (target.sent.load(Ordering::SeqCst), target.worktrees());

    // As after a restart: from the saved record alone.
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Moved);
    assert_eq!(
        (target.sent.load(Ordering::SeqCst), target.worktrees()),
        (sent, worktrees)
    );
    let starts = target.starts.lock().unwrap();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0], starts[1], "one keyed start, repeated");
}

#[tokio::test]
async fn a_transfer_cut_by_a_restart_is_sent_again() {
    let source = source().await;
    let mut target = Target::new(&source);
    target.legacy = true;
    let (saved, mut record) = fresh(&source);
    prepare(&source.host, &saved, &mut record, &target)
        .await
        .unwrap();
    // The host stopped here, once with the work placed and its answer lost.
    let work = record.work.clone().unwrap();
    set_archived(&source.host, &record, true).await.unwrap();
    send(&source.host, &saved, &record, &work, &target)
        .await
        .unwrap();
    let worktrees = target.worktrees();
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Transferring);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    assert_eq!(
        record.phase,
        ThreadOffloadPhase::Moved,
        "{:?}",
        record.message
    );
    assert_eq!(target.worktrees(), worktrees);
}

#[tokio::test]
async fn a_refused_start_gives_the_source_back() {
    let source = source().await;
    let target = Target::new(&source).refusing(false);
    let (saved, record) = fresh(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Failed);
    assert!(record.message.unwrap().contains("did not start"));
    assert!(!archived(&source) && !saved.pack().exists());
    assert_eq!(
        std::fs::read_to_string(source.worktree.join("unsaved.txt")).unwrap(),
        "three\n"
    );
}

#[tokio::test]
async fn a_target_without_the_project_is_refused_before_the_run_is_stopped() {
    let source = source().await;
    let mut target = Target::new(&source);
    target.key = "github.com/acme/other";
    let run = active(&source.host, &source.thread);
    let (saved, record) = fresh(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Failed);
    assert!(
        record
            .message
            .unwrap()
            .contains("does not have this project")
    );
    assert_eq!(active(&source.host, &source.thread), run);
    assert_eq!(target.sent.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_source_used_again_during_the_transfer_is_not_continued_there() {
    let source = source().await;
    let mut target = Target::new(&source);
    target.reused = true;
    let (saved, record) = fresh(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Failed);
    assert!(record.message.unwrap().contains("used again"));
    assert!(target.starts.lock().unwrap().is_empty());
    assert!(!archived(&source));
}

#[tokio::test]
async fn any_request_reads_the_open_move_and_giving_up_restores_the_thread() {
    let source = source().await;
    let (saved, mut record) = fresh(&source);
    record.phase = ThreadOffloadPhase::Starting;
    saved.save(&record).unwrap();
    source.host.stop_thread(&source.thread, true).await.unwrap();
    set_archived(&source.host, &record, true).await.unwrap();
    let driving = Driving::claim(&saved).unwrap();
    assert!(Driving::claim(&saved).is_none(), "one task moves a thread");
    let open = offload_thread(&source.host, ask(&source, "another", "here", None))
        .await
        .unwrap();
    assert_eq!(
        open.thread_offload.unwrap().phase,
        ThreadOffloadPhase::Starting
    );
    assert!(
        offload_thread(&source.host, ask(&source, "another", "elsewhere", None))
            .await
            .is_err()
    );
    assert!(
        offload_thread(&source.host, ask(&source, "up", "here", Some(true)))
            .await
            .is_err()
    );
    drop(driving);
    let given_up = offload_thread(&source.host, ask(&source, "up", "here", Some(true)))
        .await
        .unwrap();
    let given_up = given_up.thread_offload.unwrap();
    assert_eq!(given_up.phase, ThreadOffloadPhase::Abandoned);
    assert!(given_up.message.unwrap().contains("may already be running"));
    assert!(!archived(&source));
    assert!(
        offload_thread(&source.host, ask(&source, "up", "here", Some(true)))
            .await
            .is_err()
    );
}

/// The target started the work and its answer was lost. A later try that cannot even reach it says
/// nothing about that, so the source must stay where it is.
#[tokio::test]
async fn a_refusal_after_a_lost_answer_never_gives_the_source_back() {
    let source = source().await;
    // Answered from the last: lost, then twice refused, then the start's own answer.
    let target = Target::new(&source)
        .refusing(false)
        .refusing(false)
        .refusing(true);
    let (saved, record) = fresh(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Starting);
    assert!(archived(&source) && saved.pack().exists());
    assert_eq!(
        notices(&source),
        vec![record.message.unwrap()],
        "told once, in the thread"
    );

    // The host asks again by itself.
    let pause = [Duration::from_millis(1); 4];
    ask_again(&source.host, &saved, &target, &pause).await;
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Moved);
    assert_eq!(target.starts.lock().unwrap().len(), 4);
    assert!(
        record.work.is_none() && !saved.pack().exists(),
        "the conversation is not kept"
    );
}

#[tokio::test]
async fn a_thread_the_person_restored_is_not_started_there_again() {
    let source = source().await;
    let target = Target::new(&source).refusing(true);
    let (saved, record) = fresh(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    set_archived(&source.host, &record, false).await.unwrap();
    ask_again(&source.host, &saved, &target, &[Duration::from_millis(1)]).await;
    assert_eq!(target.starts.lock().unwrap().len(), 1);
    // "Try again" may still mean that move: it learns how it ended and starts nothing.
    let told = offload_thread(&source.host, ask(&source, "again", "here", None)).await;
    let told = told.unwrap().thread_offload.unwrap();
    assert_eq!(told.phase, ThreadOffloadPhase::Abandoned);
    assert!(told.message.unwrap().contains("may already be running"));
    // The next request is a new move: it is checked, and refused here for want of a fleet.
    let new = offload_thread(&source.host, ask(&source, "new", "here", None)).await;
    assert!(new.is_err());
    assert_eq!(target.starts.lock().unwrap().len(), 1);
}

/// The person looked there, saw nothing and took the thread back. The host then restarts.
#[tokio::test]
async fn a_restart_never_starts_a_thread_the_person_took_back() {
    let source = source().await;
    let target = Target::new(&source).refusing(true);
    let (saved, record) = fresh(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    set_archived(&source.host, &record, false).await.unwrap();
    resume(&source.host, &saved, record, &target, claim(&saved)).await;
    assert_eq!(target.starts.lock().unwrap().len(), 1);
    let ended = saved.load().unwrap().unwrap();
    assert_eq!(ended.phase, ThreadOffloadPhase::Abandoned);
    assert!(!archived(&source) && !saved.pack().exists());
}

fn turn_the_check_on(source: &Source) {
    (source.host.settings_store())
        .update(|s| s.enforce_workspace_transfer_in_full_access = true)
        .unwrap();
}

/// The other machine would start a chat that nobody marked.
#[tokio::test]
async fn a_chat_with_google_workspace_data_stays_here() {
    let source = source().await;
    let gmail = ["gmail".to_owned()].into();
    source
        .host
        .note_workspace_data(&source.thread, &gmail)
        .unwrap();
    // It may leave in full access, until a person turns the check on.
    assert!(!source.host.keeps_workspace_data(&source.thread));
    turn_the_check_on(&source);
    let asked = WsHost::command(&source.host, ask(&source, "req-1", "here", None)).await;
    let refused = asked.unwrap_err().message;
    assert!(refused.contains("Google Workspace"), "{refused}");
    // Also when the data arrives after the move was asked for.
    let (saved, record) = fresh(&source);
    let target = Target::new(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    assert!(target.starts.lock().unwrap().is_empty());
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Failed);
}

#[tokio::test]
async fn a_message_waiting_to_be_sent_refuses_the_move_and_the_run_goes_on() {
    let source = source().await;
    let run = active(&source.host, &source.thread);
    say(&source.host, &source.thread, "and then the docs").await;
    let asked = WsHost::command(&source.host, ask(&source, "req-1", "here", None)).await;
    let refused = asked.unwrap_err().message;
    assert!(refused.contains("messages waiting"), "{refused}");
    // Also when it arrives while the target is being checked.
    let (saved, record) = fresh(&source);
    let target = Target::new(&source);
    drive(&source.host, &saved, record, &target, claim(&saved)).await;
    let record = saved.load().unwrap().unwrap();
    assert_eq!(record.phase, ThreadOffloadPhase::Failed);
    assert!(record.message.unwrap().contains("messages waiting"));
    assert_eq!(active(&source.host, &source.thread), run);
}

#[tokio::test]
async fn a_request_reads_the_outcome_it_was_told_and_every_joined_request_reads_the_end() {
    let source = source().await;
    let (saved, mut record) = fresh(&source);
    source.host.stop_thread(&source.thread, true).await.unwrap();
    set_archived(&source.host, &record, true).await.unwrap();
    record.phase = ThreadOffloadPhase::Starting;
    record.message = Some("did not confirm".into());
    saved.save(&record).unwrap();
    let phase = |reply: CommandReply| reply.unwrap().thread_offload.unwrap();
    // The poll of the request that was told reads it again and starts nothing.
    let told = phase(offload_thread(&source.host, ask(&source, "req-1", "here", None)).await);
    assert_eq!(told.message.as_deref(), Some("did not confirm"));
    let driving = claim(&saved);
    // Another window joins the running move and can read how it ended.
    phase(offload_thread(&source.host, ask(&source, "req-2", "here", None)).await);
    record.phase = ThreadOffloadPhase::Failed;
    close(&saved, &mut record, &driving).unwrap();
    drop(driving);
    let ended = phase(offload_thread(&source.host, ask(&source, "req-2", "here", None)).await);
    assert_eq!(ended.phase, ThreadOffloadPhase::Failed);
    // A move that succeeded says so to any request while its source is put away.
    record.phase = ThreadOffloadPhase::Moved;
    saved.save(&record).unwrap();
    let moved = phase(offload_thread(&source.host, ask(&source, "req-9", "here", None)).await);
    assert_eq!(moved.phase, ThreadOffloadPhase::Moved);
}

#[tokio::test]
async fn a_restarted_host_ends_an_unsent_move_and_continues_a_sent_one() {
    let source = source().await;
    let target = Target::new(&source);
    let run = active(&source.host, &source.thread);
    let (saved, record) = fresh(&source);
    resume(&source.host, &saved, record, &target, claim(&saved)).await;
    let ended = saved.load().unwrap().unwrap();
    assert_eq!(ended.phase, ThreadOffloadPhase::Failed);
    assert_eq!(
        active(&source.host, &source.thread),
        run,
        "nothing is stopped later"
    );

    let (saved, mut record) = fresh(&source);
    prepare(&source.host, &saved, &mut record, &target)
        .await
        .unwrap();
    let record = saved.load().unwrap().unwrap();
    resume(&source.host, &saved, record, &target, claim(&saved)).await;
    let ended = saved.load().unwrap().unwrap();
    assert_eq!(
        ended.phase,
        ThreadOffloadPhase::Moved,
        "{:?}",
        ended.message
    );
}

/// The target may run already, so the source is not given back as if nothing had left.
#[tokio::test]
async fn data_found_after_a_lost_start_leaves_the_move_unconfirmed() {
    let source = source().await;
    let target = Target::new(&source);
    let (saved, mut record) = fresh(&source);
    prepare(&source.host, &saved, &mut record, &target)
        .await
        .unwrap();
    record.phase = ThreadOffloadPhase::Starting;
    source
        .host
        .note_workspace_data(&source.thread, &["gmail".to_owned()].into())
        .unwrap();
    turn_the_check_on(&source);
    let ended = run(&source.host, &saved, &mut record, &target).await;
    assert!(matches!(ended, Err(Stopped::Unknown(_))));
    assert!(target.starts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn peer_pack_reuses_single_pen_rpc_stream_across_multiple_chunks() {
    use futures_util::{SinkExt as _, StreamExt as _};
    use goat2_contracts::HostFrame;
    use goat2_host_peer::rpc::{
        OpenedPeerStream, PeerDialer, PeerRpcRequest, PeerRpcResponse, RemoteDialError,
    };
    use tokio_tungstenite::tungstenite::Message;

    struct CountingPackDialer {
        dials: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl PeerDialer for CountingPackDialer {
        async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            self.dials.fetch_add(1, Ordering::SeqCst);
            let (client, server) = tokio::io::duplex(64 * 1024);
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: goat2_contracts::MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec!["remote_dispatch/1".into()],
                        host_version: "test".into(),
                    },
                    machine: machine("there"),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                while let Some(Ok(msg)) = ws.next().await {
                    if let Message::Text(text) = msg {
                        let req: PeerRpcRequest = serde_json::from_str(&text).unwrap();
                        let resp = PeerRpcResponse::ok(req.req_id, json!({ "ok": true }));
                        ws.send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                            .await
                            .unwrap();
                    }
                }
            });
            Ok(OpenedPeerStream {
                stream: goat2_host_peer::peer::peer_io(Vec::new(), client),
                peer_node_id: "there".into(),
                peer_name: "there".into(),
                expect_device: Some("there".into()),
            })
        }
    }

    let source = source().await;
    let dials = Arc::new(AtomicUsize::new(0));
    source.host.set_peer_dialer(Arc::new(CountingPackDialer {
        dials: dials.clone(),
    }));
    let (_saved, record) = fresh(&source);
    let peer = peer(&source.host, &record);

    for i in 0..4 {
        let answer = peer
            .pack("stage_chunk", "mv-reuse", json!({ "chunkIndex": i }))
            .await
            .expect("stage_chunk over reused peer stream");
        assert_eq!(answer["ok"], true);
    }
    let restore = peer
        .pack("restore", "mv-reuse", json!({}))
        .await
        .expect("restore over reused peer stream");
    assert_eq!(restore["ok"], true);

    assert_eq!(
        dials.load(Ordering::SeqCst),
        1,
        "pack handoff must reuse one Pen RPC stream across chunks and restore instead of dialing per chunk"
    );
}
