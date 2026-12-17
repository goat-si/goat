use std::fs;
use std::io::Write;

use goat2_board::error::ReadOnlyReason;
use goat2_board::store::{journal, layout::BoardLayout, snapshot};
use goat2_contracts::ThreadId;
use serde_json::json;

fn journal_with_tail(tail: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.jsonl");
    let mut file = fs::File::create(&path).unwrap();
    file.write_all(b"{\"v\":1,\"kind\":\"header\",\"journalId\":\"a\",\"epoch\":\"e\",\"basePos\":1,\"retainedFromSeq\":1}\n{\"v\":1,\"pos\":1,\"kind\":\"event\"}\n").unwrap();
    file.write_all(tail).unwrap();
    (dir, path)
}

#[test]
fn f05_torn_tail_is_backed_up_and_last_complete_record_retained() {
    let (dir, path) = journal_with_tail(b"{\"v\":1");
    let recovered = journal::recover(&path).unwrap();
    assert!(recovered.read_only.is_none());
    assert_eq!(recovered.records.len(), 1);
    let backups: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("board.jsonl.torn-")
        })
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read(backups[0].path()).unwrap(), b"{\"v\":1");
    assert!(fs::read(&path).unwrap().ends_with(b"\n"));
    assert_eq!(journal::recover(&path).unwrap().records.len(), 1);
}

#[test]
fn f05_recovery_resumes_after_torn_backup_was_written() {
    use sha2::{Digest, Sha256};

    let fragment = b"{\"v\":1";
    let (dir, path) = journal_with_tail(fragment);
    let digest = format!("{:x}", Sha256::digest(fragment));
    let backup = dir
        .path()
        .join(format!("board.jsonl.torn-{}", &digest[..16]));
    fs::write(&backup, fragment).unwrap();
    let recovery = journal::recover(&path).unwrap();
    assert_eq!(recovery.records.len(), 1);
    assert!(recovery.read_only.is_none());
    assert_eq!(fs::read(backup).unwrap(), fragment);
    assert!(fs::read(path).unwrap().ends_with(b"\n"));
}

#[test]
fn f05_complete_unterminated_record_is_repaired_and_future_is_untouched() {
    let (_dir, path) = journal_with_tail(b"{\"v\":1,\"pos\":2,\"kind\":\"event\"}");
    assert_eq!(journal::recover(&path).unwrap().records.len(), 2);
    assert!(fs::read(&path).unwrap().ends_with(b"\n"));
    let (_dir, path) = journal_with_tail(b"{\"v\":2,\"pos\":2}");
    let before = fs::read(&path).unwrap();
    assert_eq!(
        journal::recover(&path).unwrap().read_only,
        Some(ReadOnlyReason::FutureFormat)
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn f05_complete_corruption_is_read_only_and_untouched() {
    for suffix in [
        b"bad\n".as_slice(),
        b"bad\n{\"v\":1,\"pos\":3}\n".as_slice(),
    ] {
        let (_dir, path) = journal_with_tail(suffix);
        let before = fs::read(&path).unwrap();
        let recovery = journal::recover(&path).unwrap();
        assert_eq!(
            recovery.read_only,
            Some(ReadOnlyReason::CorruptJournal { pos: 2 })
        );
        assert_eq!(recovery.records.len(), 1);
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
fn f16_snapshot_offset_replays_only_tail_and_validates_boundary() {
    let (_dir, path) = journal_with_tail(b"{\"v\":1,\"pos\":2,\"kind\":\"event\"}\n");
    let full = journal::recover(&path).unwrap();
    let offset = full.records[0].end_offset;
    let tail = journal::recover_tail(&path, "a", offset, 2).unwrap();
    assert_eq!(tail.records.len(), 1);
    assert_eq!(tail.records[0].value["pos"], 2);
    assert!(matches!(
        journal::recover_tail(&path, "a", offset - 1, 2),
        Err(goat2_board::BoardError::ReadOnly(
            ReadOnlyReason::SnapshotCorrupt
        ))
    ));
    assert_eq!(
        journal::recover_tail(&path, "a", offset, 3)
            .unwrap()
            .read_only,
        Some(ReadOnlyReason::CorruptJournal { pos: 3 })
    );
    assert!(matches!(
        journal::recover_tail(&path, "different", offset, 2),
        Err(goat2_board::BoardError::ReadOnly(
            ReadOnlyReason::SnapshotCorrupt
        ))
    ));
}

#[test]
fn f16_snapshot_digest_future_version_and_lazy_path() {
    let dir = tempfile::tempdir().unwrap();
    let layout = BoardLayout::for_owner(dir.path(), &ThreadId::new("owner")).unwrap();
    assert!(!layout.dir.exists());
    for id in ["", "..", "a/b", "a\\b"] {
        assert!(BoardLayout::for_owner(dir.path(), &ThreadId::new(id)).is_err());
    }
    let path = dir.path().join("state.json");
    snapshot::write(&path, &json!({"v":1,"items":[1,2]})).unwrap();
    assert_eq!(
        snapshot::read::<serde_json::Value>(&path).unwrap(),
        json!({"v":1,"items":[1,2]})
    );
    let mut altered: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    altered["items"] = json!([3]);
    fs::write(&path, serde_json::to_vec(&altered).unwrap()).unwrap();
    assert!(matches!(
        snapshot::read::<serde_json::Value>(&path),
        Err(goat2_board::BoardError::ReadOnly(
            ReadOnlyReason::SnapshotCorrupt
        ))
    ));
    altered["v"] = json!(3);
    fs::write(&path, serde_json::to_vec(&altered).unwrap()).unwrap();
    assert!(matches!(
        snapshot::read::<serde_json::Value>(&path),
        Err(goat2_board::BoardError::ReadOnly(
            ReadOnlyReason::FutureFormat
        ))
    ));
}

#[test]
fn f16_snapshot_digest_is_independent_of_nested_key_order() {
    use sha2::{Digest, Sha256};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let canonical = br#"{"nested":{"a":1,"z":2},"v":1}"#;
    let digest = format!("{:x}", Sha256::digest(canonical));
    let differently_ordered = format!(r#"{{"v":1,"digest":"{digest}","nested":{{"z":2,"a":1}}}}"#);
    fs::write(&path, differently_ordered).unwrap();
    let read: serde_json::Value = snapshot::read(&path).unwrap();
    assert_eq!(read, json!({"v":1,"nested":{"a":1,"z":2}}));
    snapshot::write(&path, &read).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(written["digest"], digest);
}
