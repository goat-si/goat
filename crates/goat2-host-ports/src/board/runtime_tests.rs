//! [HostBoardRuntime], [BoardEffectHub] and [ThreadBlobAttachments].

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(unix)]
use goat2_contracts::{BOARD_ATTACHMENTS_MAX_TOTAL_BYTES, BoardErrorCode};
use goat2_contracts::{BoardAttachmentId, BoardId, BoardTrustPartition, ThreadId};
use serde_json::json;

use super::*;

const NOW_MS: u64 = 1_765_000_000_000;

/// Records each committed change, and whether the board journal already held it when the listener
/// ran (the hand-off happens after commit).
#[derive(Default)]
struct Recorder {
    channels: AtomicUsize,
    posts: Mutex<Vec<(BoardId, String, bool)>>,
    tombstones: Mutex<Vec<BoardId>>,
    journal: Mutex<Option<std::path::PathBuf>>,
}

impl BoardEffects for Recorder {
    fn channels_changed(&self, _: &BoardId) {
        self.channels.fetch_add(1, Ordering::Relaxed);
    }
    fn post_committed(&self, board_id: &BoardId, outcome: &PostOutcome) {
        let committed = self
            .journal
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .is_some_and(|journal| journal.contains(&outcome.result.event.text));
        self.posts.lock().unwrap().push((
            board_id.clone(),
            outcome.result.event.text.clone(),
            committed,
        ));
    }

    fn tombstoned(&self, board_id: &BoardId, _outcome: &TombstoneOutcome) {
        self.tombstones.lock().unwrap().push(board_id.clone());
    }
}

struct Panics;

impl BoardEffects for Panics {
    fn post_committed(&self, _: &BoardId, _: &PostOutcome) {
        panic!("listener failure");
    }

    fn tombstoned(&self, _: &BoardId, _: &TombstoneOutcome) {
        panic!("listener failure");
    }
}

#[derive(Default)]
struct Counts(AtomicUsize);

impl BoardEffects for Counts {
    fn post_committed(&self, _: &BoardId, _: &PostOutcome) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    fn tombstoned(&self, _: &BoardId, _: &TombstoneOutcome) {}
}

fn runtime_with(root: &Path) -> (HostBoardRuntime, Arc<Blobs>) {
    let blobs = Arc::new(Blobs::default());
    let runtime = HostBoardRuntime::open_with_clock(
        root.to_path_buf(),
        blobs.clone(),
        Arc::new(FixedClock::new(NOW_MS)),
    )
    .unwrap();
    (runtime, blobs)
}

fn runtime(root: &Path) -> HostBoardRuntime {
    runtime_with(root).0
}

fn entries(root: &Path) -> usize {
    std::fs::read_dir(root).map_or(0, |dir| dir.count())
}

async fn owner_board(runtime: &HostBoardRuntime, owner: &str) -> BoardId {
    let owner = ThreadId::new(owner);
    runtime
        .create_board(
            owner.clone(),
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
        .await
        .unwrap();
    BoardId::for_owner(&owner)
}

async fn post(
    runtime: &HostBoardRuntime,
    board: &BoardId,
    text: &str,
    attachments: &[&str],
) -> BoardServiceResult<serde_json::Value> {
    dispatch_tool(
        runtime.service().as_ref(),
        &BoardCaller::Person,
        BoardTool::Post,
        json!({"boardId": board, "kind": "instruction", "text": text, "clientRequestId": text, "attachmentIds": attachments}),
    )
    .await
}

#[tokio::test]
async fn opening_creates_nothing_and_boards_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("threads");
    std::fs::create_dir_all(root.join("thr_existing")).unwrap();
    let board = {
        let runtime = runtime(&root);
        let never = BoardId::for_owner(&ThreadId::new("thr_existing"));
        let summary = runtime
            .service_dyn()
            .summary(&BoardCaller::Person, &never)
            .await
            .unwrap();
        assert_eq!(summary, None);
        assert_eq!(
            entries(&root.join("thr_existing")),
            0,
            "no board folder before a board exists"
        );
        assert_eq!(runtime.threads_root(), root.as_path());

        let board = owner_board(&runtime, "thr_owner").await;
        post(&runtime, &board, "Keep this across a restart.", &[])
            .await
            .unwrap();
        runtime.flush().unwrap();
        board
    };
    let reopened = runtime(&root);
    let read = dispatch_tool(
        reopened.service().as_ref(),
        &BoardCaller::Person,
        BoardTool::Read,
        json!({"boardId": board}),
    )
    .await
    .unwrap();
    assert!(
        read["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["text"] == json!("Keep this across a restart."))
    );
    let summary = reopened
        .with_store({
            let board = board.clone();
            move |store| store.summary(&board)
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.high_water, read["highWater"].as_u64().unwrap());
}

#[tokio::test]
async fn registered_listeners_see_posts_and_tombstones_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let recorder = Arc::new(Recorder::default());
    let counts = Arc::new(Counts::default());
    // Registered before any board exists, with a panicking listener between the two: the others
    // still see every change.
    runtime.effects().register(recorder.clone());
    let panics = runtime.effects().register(Arc::new(Panics));
    let counted = runtime.effects().register(counts.clone());
    assert_eq!(runtime.effects().listener_count(), 3);
    // None of them delivers board wakes: a live view or a nudger never lets a wait park.
    assert!(!runtime.effects().has_wake_listener());
    let waking = runtime
        .effects()
        .register_wake_listener(Arc::new(Counts::default()));
    assert!(runtime.effects().has_wake_listener());
    assert_eq!(runtime.effects().listener_count(), 4);
    assert!(runtime.effects().unregister(waking));
    assert!(!runtime.effects().has_wake_listener());

    let board = owner_board(&runtime, "thr_owner").await;
    *recorder.journal.lock().unwrap() = Some(dir.path().join("thr_owner/board/board.jsonl"));
    post(&runtime, &board, "First step.", &[]).await.unwrap();
    // A replay is not a new commit.
    post(&runtime, &board, "First step.", &[]).await.unwrap();
    assert_eq!(
        *recorder.posts.lock().unwrap(),
        vec![(board.clone(), "First step.".to_owned(), true)]
    );
    assert_eq!(counts.0.load(Ordering::SeqCst), 1);

    assert!(runtime.effects().unregister(counted));
    assert!(!runtime.effects().unregister(counted));
    assert!(runtime.effects().unregister(panics));
    post(&runtime, &board, "Second step.", &[]).await.unwrap();
    assert_eq!(
        counts.0.load(Ordering::SeqCst),
        1,
        "an unregistered listener hears nothing"
    );
    assert_eq!(recorder.posts.lock().unwrap().len(), 2);

    runtime
        .service()
        .tombstone(&BoardCaller::Person, &board)
        .await
        .unwrap();
    assert_eq!(*recorder.tombstones.lock().unwrap(), vec![board]);
}

/// A thread attachment record for tests: (thread, id) -> blob file name, and an optional step run
/// when a handle is looked up (just before the file is opened).
#[derive(Default)]
struct Blobs {
    names: Mutex<HashMap<(String, String), String>>,
    on_lookup: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Sent marks: (thread, id) -> (key, time).
    kept: Mutex<HashMap<(String, String), (String, u64)>>,
    clock: AtomicUsize,
}

impl AttachmentBlobIndex for Blobs {
    fn blob_name(&self, thread: &ThreadId, id: &str) -> Option<String> {
        if let Some(step) = self.on_lookup.lock().unwrap().take() {
            step();
        }
        self.names
            .lock()
            .unwrap()
            .get(&(thread.as_str().to_owned(), id.to_owned()))
            .cloned()
    }

    fn keep(&self, thread: &ThreadId, ids: &[String], key: &str) -> Option<(Vec<String>, u64)> {
        let names = self.names.lock().unwrap();
        let mut kept = self.kept.lock().unwrap();
        let at = u64::try_from(self.clock.fetch_add(1, Ordering::SeqCst)).unwrap();
        let keys: Vec<_> = ids
            .iter()
            .map(|id| (thread.as_str().to_owned(), id.clone()))
            .collect();
        if !keys.iter().all(|k| names.contains_key(k)) {
            return None;
        }
        let mut marked = Vec::new();
        for k in keys {
            let id = k.1.clone();
            if let std::collections::hash_map::Entry::Vacant(entry) = kept.entry(k) {
                entry.insert((key.to_owned(), at));
                marked.push(id);
            }
        }
        Some((marked, at))
    }

    fn unkeep(&self, thread: &ThreadId, ids: &[String], key: &str, at: u64) {
        let mut kept = self.kept.lock().unwrap();
        for id in ids {
            let k = (thread.as_str().to_owned(), id.clone());
            if kept.get(&k) == Some(&(key.to_owned(), at)) {
                kept.remove(&k);
            }
        }
    }
}

impl Blobs {
    /// Records `id` of `owner` as `<id><ext>` and writes its bytes there.
    fn store(&self, root: &Path, owner: &str, id: &str, ext: &str, bytes: &[u8]) {
        let name = format!("{id}{ext}");
        let blobs = root.join(owner).join(THREAD_BLOBS_DIR);
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::write(blobs.join(&name), bytes).unwrap();
        self.record(owner, id, &name);
    }

    #[cfg(unix)]
    fn is_kept(&self, owner: &str, id: &str) -> bool {
        self.kept
            .lock()
            .unwrap()
            .contains_key(&(owner.to_owned(), id.to_owned()))
    }

    fn record(&self, owner: &str, id: &str, name: &str) {
        self.names
            .lock()
            .unwrap()
            .insert((owner.to_owned(), id.to_owned()), name.to_owned());
    }
}

fn admitted(
    root: &Path,
    blobs: &Arc<Blobs>,
    owner: &str,
    handle: &str,
) -> Option<AdmittedAttachment> {
    ThreadBlobAttachments::new(root.to_path_buf(), blobs.clone())
        .for_board(&BoardId::for_owner(&ThreadId::new(owner)))
        .admitted(&BoardAttachmentId::new(handle))
}

#[cfg(unix)]
#[test]
fn thread_blobs_admit_only_the_owner_threads_recorded_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let blobs = Arc::new(Blobs::default());
    blobs.store(root, "thr_owner", "att_notes", ".txt", b"plain build notes");
    blobs.store(
        root,
        "thr_other",
        "att_theirs",
        ".png",
        b"another thread's file",
    );
    std::fs::create_dir_all(root.join("thr_owner/blobs/att_folder")).unwrap();
    blobs.record("thr_owner", "att_folder", "att_folder");
    // On disk, but not in the owner's record.
    std::fs::write(root.join("thr_owner/blobs/att_unrecorded"), b"stray").unwrap();
    // Recorded names that are not one plain file name.
    std::fs::write(root.join("thr_owner/outside"), b"outside blobs").unwrap();
    blobs.record("thr_owner", "att_up", "../outside");
    blobs.record("thr_owner", "att_hidden", ".part");
    std::fs::write(root.join("thr_owner/blobs/.part"), b"hidden").unwrap();

    let ok = admitted(root, &blobs, "thr_owner", "att_notes").unwrap();
    assert_eq!(ok.size_bytes, 17);
    assert!(ok.regular_file && !ok.secret_like);

    for handle in [
        "att_missing",
        "att_folder",
        "att_theirs",
        "att_unrecorded",
        "att_up",
        "att_hidden",
        "att_../outside",
        "att_",
        "notes",
        "att_a/b",
    ] {
        assert!(
            admitted(root, &blobs, "thr_owner", handle).is_none(),
            "{handle} must be refused"
        );
    }
    // An owner id that is not one plain folder name admits nothing.
    assert!(
        ThreadBlobAttachments::new(root.to_path_buf(), blobs.clone())
            .for_board(&BoardId::new("brd_.."))
            .admitted(&BoardAttachmentId::new("att_notes"))
            .is_none()
    );
}

#[cfg(unix)]
#[test]
fn thread_blobs_refuse_oversized_and_secret_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let blobs = Arc::new(Blobs::default());
    let size = usize::try_from(BOARD_ATTACHMENTS_MAX_TOTAL_BYTES).unwrap() + 1;
    blobs.store(root, "thr_owner", "att_big", ".bin", &vec![b'a'; size]);
    let token = format!("token = ghp_{}", "A1b2C3d4E5".repeat(4));
    assert_ne!(
        goat2_secret_redaction::redact_text(&token),
        token,
        "the fixture must look like a secret"
    );
    blobs.store(root, "thr_owner", "att_secret", ".txt", token.as_bytes());

    let big = admitted(root, &blobs, "thr_owner", "att_big").unwrap();
    assert_eq!(big.size_bytes, BOARD_ATTACHMENTS_MAX_TOTAL_BYTES + 1);
    assert!(big.secret_like, "an unscanned file is never cleared");
    assert!(
        admitted(root, &blobs, "thr_owner", "att_secret")
            .unwrap()
            .secret_like
    );
}

#[cfg(unix)]
#[test]
fn thread_blobs_refuse_links_and_folders_swapped_before_the_open() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("threads");
    let blobs = Arc::new(Blobs::default());
    // The same names exist outside the owner's folder, where a link would lead.
    let outside = dir.path().join("outside");
    blobs.store(
        &outside,
        "thr_owner",
        "att_real",
        ".txt",
        b"outside the thread",
    );
    blobs.store(&root, "thr_owner", "att_real", ".txt", b"real");
    assert!(admitted(&root, &blobs, "thr_owner", "att_real").is_some());

    // A link as the file itself.
    symlink(
        outside.join("thr_owner/blobs/att_real.txt"),
        root.join("thr_owner/blobs/att_link.txt"),
    )
    .unwrap();
    blobs.record("thr_owner", "att_link", "att_link.txt");
    assert!(admitted(&root, &blobs, "thr_owner", "att_link").is_none());

    // The blobs folder swapped for a link after the record named the file, right before the open.
    let owner_blobs = root.join("thr_owner/blobs");
    let target = outside.join("thr_owner/blobs");
    *blobs.on_lookup.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&owner_blobs, owner_blobs.with_extension("moved")).unwrap();
        symlink(&target, &owner_blobs).unwrap();
    }));
    assert!(admitted(&root, &blobs, "thr_owner", "att_real").is_none());

    // The owner folder swapped for a link the same way.
    let other = dir.path().join("other");
    blobs.store(&other, "thr_two", "att_two", ".txt", b"elsewhere");
    blobs.store(&root, "thr_two", "att_two", ".txt", b"real");
    let owner_dir = root.join("thr_two");
    let target = other.join("thr_two");
    *blobs.on_lookup.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&owner_dir, owner_dir.with_extension("moved")).unwrap();
        symlink(&target, &owner_dir).unwrap();
    }));
    assert!(admitted(&root, &blobs, "thr_two", "att_two").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn posts_keep_their_uploads_and_refused_posts_give_them_back() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, blobs) = runtime_with(dir.path());
    let board = owner_board(&runtime, "thr_owner").await;
    blobs.store(dir.path(), "thr_owner", "att_log", ".txt", b"build log");
    blobs.store(dir.path(), "thr_owner", "att_draft", ".txt", b"draft notes");
    let token = format!("token = ghp_{}", "A1b2C3d4E5".repeat(4));
    blobs.store(
        dir.path(),
        "thr_owner",
        "att_secret",
        ".txt",
        token.as_bytes(),
    );
    blobs.store(dir.path(), "thr_other", "att_log2", ".txt", b"not yours");

    let posted = post(&runtime, &board, "See the log.", &["att_log"])
        .await
        .unwrap();
    assert_eq!(posted["event"]["attachmentIds"], json!(["att_log"]));
    assert!(
        blobs.is_kept("thr_owner", "att_log"),
        "a posted upload is kept from the sweep"
    );
    // A replay keeps it as it is.
    post(&runtime, &board, "See the log.", &["att_log"])
        .await
        .unwrap();
    assert!(blobs.is_kept("thr_owner", "att_log"));

    // Refused after the hold (the secret file fails admission): both marks are given back.
    let refused = post(&runtime, &board, "Two files.", &["att_draft", "att_secret"])
        .await
        .unwrap_err();
    assert_eq!(refused.code(), BoardErrorCode::AttachmentRejected);
    assert!(!blobs.is_kept("thr_owner", "att_draft"));
    assert!(!blobs.is_kept("thr_owner", "att_secret"));
    // A mark the earlier post made stays when a later post naming it is refused.
    post(&runtime, &board, "Again.", &["att_log", "att_secret"])
        .await
        .unwrap_err();
    assert!(blobs.is_kept("thr_owner", "att_log"));

    // Refused before any hold: unknown or another thread's handle marks nothing.
    for (text, handle) in [("Unknown.", "att_nope"), ("Other thread.", "att_log2")] {
        let refused = post(&runtime, &board, text, &[handle]).await.unwrap_err();
        assert_eq!(refused.code(), BoardErrorCode::AttachmentRejected);
    }
    assert!(!blobs.is_kept("thr_other", "att_log2"));
}

/// Without a walk through held folders, no attachment is admitted.
#[cfg(not(unix))]
#[test]
fn thread_blobs_admit_nothing_without_a_link_free_open() {
    let dir = tempfile::tempdir().unwrap();
    let blobs = Arc::new(Blobs::default());
    blobs.store(
        dir.path(),
        "thr_owner",
        "att_notes",
        ".txt",
        b"plain build notes",
    );
    assert!(admitted(dir.path(), &blobs, "thr_owner", "att_notes").is_none());
}
#[tokio::test]
async fn a_remote_child_is_enrolled_once_on_its_launchers_board_and_never_after_leaving() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(&dir.path().join("threads"));
    let (owner, child) = (
        ThreadId::new("thr_launcher"),
        ThreadId::new("thr_remote_child"),
    );
    let personal = BoardTrustPartition::Personal;
    let board = BoardId::for_owner(&owner);
    let roster = |runtime: &HostBoardRuntime| {
        let input = goat2_contracts::BoardMembersInput {
            board_id: BoardId::for_owner(&ThreadId::new("thr_launcher")),
            include_inactive: true,
        };
        runtime
            .store()
            .members(&goat2_board::AuthenticatedPrincipal::System, &input)
    };
    // The owner has no board yet: the first use creates it in the owner's partition and enrols.
    runtime
        .enrol_remote_child(owner.clone(), child.clone(), (personal, personal))
        .await
        .unwrap();
    let members = roster(&runtime).unwrap().members;
    let enrolled: Vec<_> = members.iter().filter(|m| m.thread_key == child).collect();
    assert_eq!(enrolled.len(), 1);
    assert!(enrolled[0].active);
    assert_eq!(
        enrolled[0].origin,
        goat2_contracts::BoardMembershipOrigin::ImplicitChild
    );
    // Again: nothing changes.
    runtime
        .enrol_remote_child(owner.clone(), child.clone(), (personal, personal))
        .await
        .unwrap();
    assert_eq!(roster(&runtime).unwrap().members.len(), members.len());
    // After the child leaves, it is never enrolled again implicitly: enrolment leaves the roster
    // alone, so the call that follows is refused as not a member.
    let me = BoardCaller::thread(child.clone(), personal);
    dispatch_tool(
        runtime.service().as_ref(),
        &me,
        BoardTool::Leave,
        json!({"boardId": board}),
    )
    .await
    .unwrap();
    runtime
        .enrol_remote_child(owner.clone(), child.clone(), (personal, personal))
        .await
        .unwrap();
    let active = roster(&runtime)
        .unwrap()
        .members
        .into_iter()
        .filter(|m| m.thread_key == child && m.active)
        .count();
    assert_eq!(active, 0);
    // A worker machine's child acts in the external partition: its posts are untrusted data there.
    let outsider = ThreadId::new("thr_worker_child");
    let external = BoardTrustPartition::External;
    runtime
        .enrol_remote_child(owner, outsider.clone(), (external, personal))
        .await
        .unwrap();
    let members = roster(&runtime).unwrap().members;
    let worker = members.iter().find(|m| m.thread_key == outsider).unwrap();
    assert_eq!(worker.trust_partition, external);
}

#[tokio::test]
async fn prepare_remote_join_auto_creates_only_when_valid_and_enrol_if_exists_never_creates() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(&dir.path().join("threads"));
    let (owner, child) = (
        ThreadId::new("thr_owner_join"),
        ThreadId::new("thr_child_join"),
    );
    let board = BoardId::for_owner(&owner);
    let personal = BoardTrustPartition::Personal;
    let external = BoardTrustPartition::External;

    // enrol_remote_child_if_board_exists must NOT create a missing board.
    runtime
        .enrol_remote_child_if_board_exists(owner.clone(), child.clone(), (personal, personal))
        .await
        .unwrap();
    assert!(
        runtime
            .store()
            .members(
                &goat2_board::AuthenticatedPrincipal::System,
                &goat2_contracts::BoardMembersInput {
                    board_id: board.clone(),
                    include_inactive: true,
                },
            )
            .is_err()
    );

    // Refused join (external alias disabled) must NOT create an unused board.
    let bad = goat2_contracts::BoardJoinInput {
        board_id: board.clone(),
        alias: Some("worker".into()),
        channels: Vec::new(),
    };
    assert!(
        runtime
            .prepare_remote_join(owner.clone(), bad, (external, personal))
            .await
            .is_err()
    );
    assert!(
        runtime
            .store()
            .members(
                &goat2_board::AuthenticatedPrincipal::System,
                &goat2_contracts::BoardMembersInput {
                    board_id: board.clone(),
                    include_inactive: true,
                },
            )
            .is_err()
    );

    // Refused partition (personal member on external board) must NOT create an unused board.
    let ok_input = goat2_contracts::BoardJoinInput {
        board_id: board.clone(),
        alias: None,
        channels: Vec::new(),
    };
    assert!(
        runtime
            .prepare_remote_join(owner.clone(), ok_input.clone(), (personal, external))
            .await
            .is_err()
    );
    assert!(
        runtime
            .store()
            .members(
                &goat2_board::AuthenticatedPrincipal::System,
                &goat2_contracts::BoardMembersInput {
                    board_id: board.clone(),
                    include_inactive: true,
                },
            )
            .is_err()
    );

    // Valid remote join creates the board (without ImplicitChild) so service.join performs ExplicitJoin.
    runtime
        .prepare_remote_join(owner.clone(), ok_input, (personal, personal))
        .await
        .unwrap();
    let roster = runtime
        .store()
        .members(
            &goat2_board::AuthenticatedPrincipal::System,
            &goat2_contracts::BoardMembersInput {
                board_id: board.clone(),
                include_inactive: true,
            },
        )
        .unwrap();
    assert!(!roster.members.iter().any(|m| m.thread_key == child));

    // Once the board exists, enrol_remote_child_if_board_exists enrolls a new remote child.
    let child2 = ThreadId::new("thr_child_existing");
    runtime
        .enrol_remote_child_if_board_exists(owner, child2.clone(), (personal, personal))
        .await
        .unwrap();
    let roster2 = runtime
        .store()
        .members(
            &goat2_board::AuthenticatedPrincipal::System,
            &goat2_contracts::BoardMembersInput {
                board_id: board,
                include_inactive: true,
            },
        )
        .unwrap();
    assert!(
        roster2
            .members
            .iter()
            .any(|m| m.thread_key == child2 && m.active)
    );
}

#[tokio::test]
async fn only_channel_writes_notify_listeners() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let board = owner_board(&runtime, "thr_owner").await;
    let listener = Arc::new(Recorder::default());
    let _id = runtime.effects().register(listener.clone());
    for op in ["create", "list"] {
        let result = dispatch_tool(
            runtime.service().as_ref(),
            &BoardCaller::Person,
            BoardTool::Channel,
            json!({"boardId":board,"op":op,"channel":"release"}),
        )
        .await
        .unwrap();
        assert_eq!(result["channelsRevision"], 1);
        assert_eq!(listener.channels.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test]
async fn stall_tracker_cap_survives_host_board_runtime_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("threads");
    let cfg = StallMonitorConfig {
        grace_ms: 100,
        alert_interval_ms: 200,
        max_alerts_per_signature: 3,
        dormant_after_ms: 60_000,
    };

    let (board, hw) = {
        let rt = runtime(&root);
        rt.set_stall_config(cfg);
        let board = owner_board(&rt, "thr_owner").await;
        let worker = ThreadId::new("thr_worker");
        let member = rt
            .store()
            .add_child(&board, &worker, BoardTrustPartition::Personal)
            .unwrap();
        let as_owner = AuthenticatedPrincipal::personal_thread(ThreadId::new("thr_owner"));
        let instr = goat2_contracts::BoardPostInput {
            board_id: board.clone(),
            kind: goat2_contracts::BoardEventKind::Instruction,
            text: "please reply".into(),
            to: vec![member.member_id],
            broadcast: false,
            reply_to: None,
            urgent: false,
            attachment_ids: Vec::new(),
            client_request_id: "rt-stall-1".into(),
            channel: None,
            outcome_id: None,
        };
        let outcome = rt.service().post(&as_owner, instr).await.unwrap();
        let hw = outcome.event.seq;
        rt.note_board_post(&board, hw, 1_000);
        let (_, snap) = rt.store().stall_snapshot(&board).unwrap();
        assert!(matches!(
            rt.evaluate_stall(&snap, 1_050),
            StallDecision::Pending { alerts_sent: 0, .. }
        ));
        assert!(matches!(
            rt.evaluate_stall(&snap, 1_150),
            StallDecision::EmitWake { alerts_sent: 1, .. }
        ));
        assert!(matches!(
            rt.evaluate_stall(&snap, 1_400),
            StallDecision::EmitWake { alerts_sent: 2, .. }
        ));
        assert!(matches!(
            rt.evaluate_stall(&snap, 1_650),
            StallDecision::EmitWake { alerts_sent: 3, .. }
        ));
        assert!(matches!(
            rt.evaluate_stall(&snap, 1_900),
            StallDecision::Capped { alerts_sent: 3, .. }
        ));
        rt.flush().unwrap();
        (board, hw)
    };

    // Simulate GOAT restart: fresh HostBoardRuntime over the same threads_root.
    let reopened = runtime(&root);
    reopened.set_stall_config(cfg);
    reopened.note_board_post(&board, hw, 5_000);
    assert!(
        reopened.active_stall_boards().is_empty(),
        "restarted HostBoardRuntime must keep exhausted board dormant"
    );
    let (_, snap) = reopened.store().stall_snapshot(&board).unwrap();
    assert!(matches!(
        reopened.evaluate_stall(&snap, 5_500),
        StallDecision::Dormant { alerts_sent: 3, .. }
    ));
}
