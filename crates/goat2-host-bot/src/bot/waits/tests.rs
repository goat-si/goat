//! Tests of the bot waits file: load, save and legacy records.

use std::fs;

use super::*;

#[test]
fn corrupt_file_is_moved_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot-waits.json");
    fs::write(&path, b"invalid").unwrap();
    let state = load(&path).unwrap();
    assert!(state.entries.is_empty());
    assert!(!path.exists());
    assert!(fs::read_dir(dir.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("bot-waits.json.corrupt-")
    }));
}

#[test]
fn empty_state_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot-waits.json");
    save(&path, &WaitsState::default()).unwrap();
    let state = load(&path).unwrap();
    assert!(state.loaded);
    assert!(state.entries.is_empty());
    assert!(state.pending.is_empty());
}

/// A reader holding bot-waits.json without delete sharing (a virus scanner, the search indexer,
/// a backup tool) makes Windows refuse the rename over it with ERROR_ACCESS_DENIED; the save
/// waits it out instead of dropping the waits (docs/design/windows-landmine-audit.md
/// atomic-rename-loses-to-scanner).
#[cfg(windows)]
#[test]
fn save_waits_out_a_reader_without_delete_sharing() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot-waits.json");
    save(&path, &WaitsState::default()).unwrap();
    // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE.
    let reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(1 | 2)
        .open(&path)
        .unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(reader);
    });
    let saved = save(&path, &WaitsState::default());
    release.join().unwrap();
    saved.unwrap();
    assert!(load(&path).unwrap().loaded);
    assert!(!dir.path().join("bot-waits.json.tmp").exists());
}

#[test]
fn wrong_version_is_moved_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot-waits.json");
    fs::write(&path, br#"{"version":2,"waits":[],"pendingWakes":[]}"#).unwrap();
    let state = load(&path).unwrap();
    assert!(state.entries.is_empty());
    assert!(!path.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn unreadable_wait_file_is_not_moved_as_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot-waits.json");
    fs::create_dir(&path).unwrap();
    assert!(load(&path).is_err());
    assert!(path.is_dir());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn oversized_legacy_wait_is_skipped_and_pending_fields_are_truncated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot-waits.json");
    let valid = serde_json::json!({"waitId":"good","botId":"b","thread":"t","worker":null,"idemKey":null,"condition":{"kind":"file_exists","path":"/tmp/x"},"label":"ok","createdAt":"2026-01-01T00:00:00Z","expiresAt":"2026-01-02T00:00:00Z","sawText":false,"baseline":null,"processStartId":null,"backoffMs":0,"nextPollAt":"2026-01-01T00:00:00Z","lastError":null});
    let mut invalid = valid.clone();
    invalid["waitId"] = "bad".into();
    invalid["condition"]["path"] = format!("/{}", "x".repeat(4 * 1024 * 1024)).into();
    let contents = serde_json::json!({"version":1,"waits":[valid,invalid],"pendingWakes":[{"waitId":"wake","botId":"b","thread":"t","reason":"matched","kind":"file_exists","target":"x".repeat(200),"label":"y".repeat(150),"attempts":0,"nextAttemptAt":"2026-01-01T00:00:00Z"}]}).to_string();
    fs::write(&path, &contents).unwrap();
    let state = load(&path).unwrap();
    assert_eq!(state.entries.len(), 1);
    assert_eq!(state.entries[0].wait_id, "good");
    assert_eq!(state.pending.len(), 1);
    assert_eq!(state.pending[0].target.chars().count(), 160);
    assert_eq!(
        state.pending[0].label.as_ref().unwrap().chars().count(),
        120
    );
    assert_eq!(fs::read_to_string(path).unwrap(), contents);
}

#[test]
fn oversized_pending_identities_round_trip_without_retargeting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot-waits.json");
    let wait_id = format!("wait-{}", "é".repeat(300));
    let bot_id = format!("bot-{}", "a".repeat(600));
    let thread = format!("thread-{}", "b".repeat(600));
    let reason = format!("reason-{}", "c".repeat(600));
    let mut wake = PendingWake {
        wait_id: wait_id.clone(),
        bot_id: BotId::new(bot_id.clone()),
        thread: ThreadId::new(thread.clone()),
        reason: reason.clone(),
        kind: "file_exists".into(),
        target: String::new(),
        label: None,
        attempts: 0,
        next_attempt_at: "2026-01-01T00:00:00Z".into(),
        fired_at: None,
        legacy_identity: None,
    };
    normalize_legacy_wake(&mut wake);
    assert!(
        wake.wait_id.len() <= 512
            && wake.bot_id.as_str().len() <= 512
            && wake.thread.as_str().len() <= 512
            && wake.reason.len() <= 512
    );
    let state = WaitsState {
        pending: vec![wake],
        loaded: true,
        ..Default::default()
    };
    save(&path, &state).unwrap();
    let loaded = load(&path).unwrap();
    let wake = &loaded.pending[0];
    assert_eq!(wake.effective_wait_id(), wait_id);
    assert_eq!(wake.effective_bot_id().as_str(), bot_id);
    assert_eq!(wake.effective_thread().as_str(), thread);
    assert_eq!(wake.effective_reason(), reason);
    let mut other = wake.clone();
    other.legacy_identity.as_mut().unwrap().wait_id =
        Some(split_bounded(&(wait_id + "-other"), 512));
    assert_ne!(wake_message(wake), wake_message(&other));
}
