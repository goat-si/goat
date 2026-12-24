use super::*;
use crate::memory::context::{FrozenL1Context, persist_session_memory_state};
use crate::memory::receipts::TurnMemoryReceiptStore;
use goat2_contracts::{EngineDriver, EngineRef, ThreadId};

const KEEP: SidecarRetention = SidecarRetention {
    max_idle: Duration::from_secs(14 * 24 * 60 * 60),
    target_bytes: 4_000,
    min_idle: Duration::from_secs(7 * 24 * 60 * 60),
};

fn state(scope: Option<&str>) -> PersistedSessionMemoryState {
    PersistedSessionMemoryState {
        engine_ref: EngineRef {
            driver: EngineDriver::Codex,
            id: "conv".into(),
        },
        frozen_l1: scope.map(|scope| FrozenL1Context {
            rendered: "x".repeat(600),
            l1_hash: "h".into(),
            scope: scope.into(),
            sources: Vec::new(),
            bot_memory_included: false,
            exclude_shared_memory: false,
            slots: Vec::new(),
            policy: None,
        }),
        provided_receipt_recorded: false,
        recalled_chunks: Vec::new(),
        recalled_turns_count: 0,
        last_user_message: None,
    }
}

fn put(root: &Path, rel: &str, bytes: &[u8], idle_days: u64, now: SystemTime) -> PathBuf {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(now - DAY * u32::try_from(idle_days).unwrap())
        .unwrap();
    path
}

fn put_session(root: &Path, name: &str, scope: Option<&str>, days: u64, now: SystemTime) {
    let bytes = serde_json::to_vec(&state(scope)).unwrap();
    put(root, &format!(".sessions/{name}.json"), &bytes, days, now);
}

fn names(root: &Path, folder: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root.join(folder))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn idle_sessions_go_and_recent_ones_stay() {
    let dir = tempfile::tempdir().unwrap();
    let (root, now) = (dir.path(), SystemTime::now());
    for day in 0..30 {
        put_session(root, &format!("t{day:02}"), Some("shared"), day, now);
    }
    let sweep = sweep_sessions(root, KEEP, now).unwrap();
    // Over the target, so everything idle for more than the floor goes; the floor itself stays.
    assert_eq!(sweep.removed, 22);
    let left: Vec<String> = (0..8).map(|d| format!("t{d:02}.json")).collect();
    assert_eq!(names(root, ".sessions"), left);
    assert_eq!(
        sweep_sessions(root, KEEP, now).unwrap(),
        SidecarSweep::default()
    );
}

#[test]
fn below_the_target_only_the_age_limit_counts() {
    let dir = tempfile::tempdir().unwrap();
    let (root, now) = (dir.path(), SystemTime::now());
    for day in [1, 10, 13, 15] {
        put_session(root, &format!("t{day:02}"), Some("shared"), day, now);
    }
    let keep = SidecarRetention {
        target_bytes: u64::MAX,
        ..KEEP
    };
    assert_eq!(sweep_sessions(root, keep, now).unwrap().removed, 1);
    assert_eq!(
        names(root, ".sessions"),
        ["t01.json", "t10.json", "t13.json"]
    );
}

/// Without its sidecar a bot's next message starts a new conversation. A bot with memory off has no
/// L1 block, so its file does not say it is a bot's: whatever is not clearly shared stays.
#[test]
fn a_bots_session_is_kept_whatever_its_file_says() {
    let dir = tempfile::tempdir().unwrap();
    let (root, now) = (dir.path(), SystemTime::now());
    put_session(root, "bot", Some("bot:ops"), 400, now);
    put_session(root, "bot-shared", Some("bot:ops|shared"), 400, now);
    put_session(root, "bot-memory-off", None, 400, now);
    put(root, ".sessions/broken.json", b"{", 400, now);
    put_session(root, "person", Some("shared"), 400, now);
    assert_eq!(sweep_sessions(root, KEEP, now).unwrap().removed, 1);
    assert_eq!(
        names(root, ".sessions"),
        [
            "bot-memory-off.json",
            "bot-shared.json",
            "bot.json",
            "broken.json"
        ]
    );
}

#[test]
fn knowledge_and_other_files_are_never_touched() {
    let dir = tempfile::tempdir().unwrap();
    let (root, now) = (dir.path(), SystemTime::now());
    let kept = [
        "MEMORY.md",
        "USER.md",
        "episodic/2026-01-01.md",
        "projects/p.md",
        "bots/ops/MEMORY.md",
        ".history/page.jsonl",
        ".archive/projects/p.md",
        ".sync/state.json",
        ".sessions/notes.md",
        ".sessions/.hidden.json",
        ".sessions/folder/x.json",
        ".receipts/readme.txt",
    ]
    .map(|rel| (put(root, rel, rel.as_bytes(), 900, now), rel));
    put_session(root, "old", Some("shared"), 900, now);
    put(root, ".receipts/old.json", b"[]", 900, now);
    assert_eq!(sweep_sessions(root, KEEP, now).unwrap().removed, 1);
    let receipts = TurnMemoryReceiptStore::with_memory_root(root.to_path_buf());
    assert_eq!(receipts.sweep_persisted(KEEP, now).unwrap().removed, 1);
    for (path, rel) in kept {
        assert_eq!(fs::read(path).unwrap(), rel.as_bytes(), "{rel}");
    }
}

#[cfg(unix)]
#[test]
fn links_are_not_followed_and_not_removed() {
    use std::os::unix::fs::symlink;
    let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (root, now) = (dir.path(), SystemTime::now());
    put_session(outside.path(), "old", Some("shared"), 900, now);
    let target = outside.path().join(".sessions/old.json");
    fs::create_dir_all(root.join(".sessions")).unwrap();
    symlink(&target, root.join(".sessions/link.json")).unwrap();
    assert_eq!(sweep_sessions(root, KEEP, now).unwrap().removed, 0);
    // The folder itself as a link out of the memory root.
    fs::remove_dir_all(root.join(".sessions")).unwrap();
    symlink(outside.path().join(".sessions"), root.join(".sessions")).unwrap();
    let _ = sweep_sessions(root, KEEP, now);
    assert!(target.exists());
}

/// A thread resumed between the listing and the removal has a new file: it stays.
#[test]
fn a_file_replaced_during_the_sweep_stays() {
    let dir = tempfile::tempdir().unwrap();
    let (root, now) = (dir.path(), SystemTime::now());
    put(root, ".receipts/a.json", b"[1]", 90, now);
    put(root, ".receipts/b.json", b"[2]", 80, now);
    let sweep = sweep_folder(root, ".receipts", KEEP, now, |name, _| {
        if name == "a" {
            fs::write(root.join(".receipts/b.json"), b"[3]").unwrap();
        }
        true
    })
    .unwrap();
    assert_eq!(sweep.removed, 1);
    assert_eq!(fs::read(root.join(".receipts/b.json")).unwrap(), b"[3]");
}

/// A session write waits for a running sweep, and lands after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_write_waits_for_the_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".sessions/t.json");
    let sweeping = SESSION_SIDECARS.lock().unwrap_or_else(|p| p.into_inner());
    persist_session_memory_state(
        dir.path().to_path_buf(),
        ThreadId::new("t"),
        state(Some("shared")),
    );
    // discipline-allow: test-fixed-sleep proves absence: a write that ignored the lock would land in this time
    std::thread::sleep(Duration::from_millis(100));
    assert!(!path.exists());
    drop(sweeping);
    for _ in 0..1_000 {
        if path.exists() {
            return;
        }
        // discipline-allow: test-fixed-sleep poll step of a wait bounded at 10 s
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the write never landed");
}

#[test]
fn receipts_of_a_thread_in_memory_stay_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let (root, now) = (dir.path(), SystemTime::now());
    let receipts = TurnMemoryReceiptStore::with_memory_root(root.to_path_buf());
    let live = ThreadId::new("live");
    receipts.record_provided(&live, Some("turn"), &["USER.md".into()], Some("fact"));
    receipts.save_thread_receipts(root, &live).unwrap();
    let saved = fs::read(root.join(".receipts/live.json")).unwrap();
    put(root, ".receipts/live.json", &saved, 900, now);
    put(root, ".receipts/idle.json", &saved, 900, now);
    assert_eq!(receipts.sweep_persisted(KEEP, now).unwrap().removed, 1);
    assert_eq!(names(root, ".receipts"), ["live.json"]);
    assert_eq!(receipts.receipts_for_thread(&live).len(), 1);
    // After a restart the kept file still loads.
    let reopened = TurnMemoryReceiptStore::with_memory_root(root.to_path_buf());
    let loaded = reopened.load_thread_receipts(root, &live).unwrap();
    assert_eq!(loaded.len(), 1);
}
