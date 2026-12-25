//! Crash tests (design section 11): in-process fail points that stop the store as if the process
//! died (no abort path, no cleanup), recovery interrupted on both sides of an unlink, and real
//! child processes that exit at a fail point. Each case reopens the store and checks that the
//! totals are exact and every blob row matches its file.
//!
//! The child is this test binary running [crash_child_entry] with a cleared environment (it inherits
//! no host runtime variables). The parent only waits for it to exit; there is no deadline to race,
//! and the exit code 77 proves the child reached the fail point.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use goat2_contracts::ArtifactErrorCode as Code;

use super::tests::{assert_exact, blob_files, config, create_req, open, replace, tmp_files};
use super::*;

fn crash_at(dir: &Path, point: FailPoint) -> ArtifactStore {
    let mut cfg = config(dir);
    cfg.fail = Some(Arc::new(move |p| {
        if p == point {
            FailAction::Crash
        } else {
            FailAction::Continue
        }
    }));
    ArtifactStore::open(cfg).expect("open").0
}

/// One crash point during a create of a new text: after reopening, the create either never
/// happened (before commit) or is whole (after commit), and nothing is left over.
fn crash_during_create(point: FailPoint) -> (RecoveryReport, ArtifactUsage) {
    let dir = tempfile::tempdir().unwrap();
    {
        let store = open(dir.path());
        store.create(create_req("keep", "kept text")).unwrap();
    }
    {
        let store = crash_at(dir.path(), point);
        let result = store.create(create_req("t", "crashing text"));
        assert_eq!(result.unwrap_err().detail, "simulated crash");
    }
    let (store, report) = ArtifactStore::open(config(dir.path())).unwrap();
    assert_exact(&store);
    (report, store.usage().unwrap())
}

#[test]
fn crash_before_the_tmp_file_releases_the_reservation() {
    let (report, usage) = crash_during_create(FailPoint::BeforeTmp);
    assert_eq!(report.intents_released, 1);
    assert_eq!(usage.artifacts, 1);
}

#[test]
fn crash_before_rename_removes_the_tmp_file() {
    let (report, usage) = crash_during_create(FailPoint::BeforeRename);
    assert_eq!(report.tmp_files_removed, 1);
    assert_eq!(report.intents_released, 1);
    assert_eq!(usage.artifacts, 1);
}

#[test]
fn crash_after_rename_before_commit_removes_the_orphan_blob() {
    let (report, usage) = crash_during_create(FailPoint::AfterRename);
    assert_eq!(report.intents_released, 1);
    assert_eq!(report.tmp_files_removed, 0);
    assert_eq!(usage.artifacts, 1);
}

#[test]
fn crash_after_commit_keeps_the_version() {
    let (report, usage) = crash_during_create(FailPoint::AfterCommit);
    assert_eq!(report.intents_released, 0);
    assert_eq!(usage.artifacts, 2);
}

#[test]
fn an_orphan_file_without_any_row_is_removed_after_open() {
    let dir = tempfile::tempdir().unwrap();
    let sha = sha256_hex(b"lost");
    {
        let store = open(dir.path());
        let fin = blobs::final_path(store.root(), &sha);
        std::fs::create_dir_all(fin.parent().unwrap()).unwrap();
        std::fs::write(&fin, blobs::compress(b"lost").unwrap()).unwrap();
        // A file the store never writes is left alone and reported.
        std::fs::write(blobs::blobs_dir(store.root()).join("notes.txt"), b"mine").unwrap();
    }
    let (store, report) = ArtifactStore::open(config(dir.path())).unwrap();
    let report = super::sweep_tests::finish(&store, report);
    assert_eq!(report.orphan_blobs_removed, 1);
    assert_eq!(report.unknown_files, 1);
    assert_eq!(report.unknown_file_bytes, 4);
    assert!(blobs::blobs_dir(store.root()).join("notes.txt").exists());
    assert_exact(&store);
}

#[test]
fn a_crashed_dedup_write_never_removes_the_committed_blob() {
    let dir = tempfile::tempdir().unwrap();
    let id = {
        let store = open(dir.path());
        store
            .create(create_req("t", "shared"))
            .unwrap()
            .artifact
            .artifact_id
    };
    {
        let store = crash_at(dir.path(), FailPoint::AfterRename);
        assert!(store.create(create_req("t2", "shared")).is_err());
    }
    let (store, report) = ArtifactStore::open(config(dir.path())).unwrap();
    assert_eq!(report.intents_released, 1);
    assert_eq!(store.read(&id, None).unwrap().text, "shared");
    assert_exact(&store);
}

#[test]
fn a_dedup_write_that_loses_its_conflict_rolls_back_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let a = store
        .create(create_req("a", "one"))
        .unwrap()
        .artifact
        .artifact_id;
    store.create(create_req("b", "two")).unwrap();
    store.update(replace(&a, 1, "two")).unwrap();
    // Stale, dedup on "two": refused before any intent, and the shared blob stays.
    assert_eq!(
        store.update(replace(&a, 1, "two")).unwrap_err().code,
        Code::VersionConflict
    );
    assert_exact(&store);
    assert_eq!(blob_files(store.root()).len(), 2);
}

#[test]
fn crash_during_gc_is_finished_at_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.limits.max_rolling_versions = 1;
    let id = {
        let store = ArtifactStore::open(cfg.clone()).unwrap().0;
        store
            .create(create_req("t", "old"))
            .unwrap()
            .artifact
            .artifact_id
    };
    {
        let mut crash = cfg.clone();
        crash.fail = Some(Arc::new(|p| {
            if p == FailPoint::GcUnlink {
                FailAction::Crash
            } else {
                FailAction::Continue
            }
        }));
        let store = ArtifactStore::open(crash).unwrap().0;
        // The update commits, then GC "dies" before unlinking the pruned blob.
        store.update(replace(&id, 1, "new")).unwrap();
        assert_eq!(blob_files(store.root()).len(), 2);
    }
    let (store, report) = ArtifactStore::open(cfg).unwrap();
    assert_eq!(report.unreferenced_blobs_removed, 1);
    assert_eq!(store.read(&id, None).unwrap().text, "new");
    assert_exact(&store);
}

#[test]
fn recovery_interrupted_on_either_side_of_an_unlink_finishes_next_time() {
    for point in [
        FailPoint::RecoveryBeforeUnlink,
        FailPoint::RecoveryAfterUnlink,
    ] {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = crash_at(dir.path(), FailPoint::AfterRename);
            assert!(store.create(create_req("t", "orphan")).is_err());
            assert_eq!(blob_files(store.root()).len(), 1);
        }
        let mut cfg = config(dir.path());
        cfg.fail = Some(Arc::new(move |p| {
            if p == point {
                FailAction::Crash
            } else {
                FailAction::Continue
            }
        }));
        assert_eq!(
            ArtifactStore::open(cfg).unwrap_err().detail,
            "simulated crash"
        );
        let (store, report) = ArtifactStore::open(config(dir.path())).unwrap();
        assert_eq!(report.intents_released, 1, "{point:?}");
        assert_eq!(store.usage().unwrap().stored_bytes, 0, "{point:?}");
        assert_exact(&store);
    }
}

#[cfg(unix)]
#[test]
fn recovery_fails_closed_when_a_tmp_file_cannot_be_removed() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let tmp_dir = {
        let store = crash_at(dir.path(), FailPoint::BeforeRename);
        assert!(store.create(create_req("t", "tmp text")).is_err());
        blobs::tmp_dir(store.root())
    };
    assert_eq!(tmp_files(&dir.path().join(ARTIFACTS_DIR)), 1);
    std::fs::set_permissions(&tmp_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    // A file mode cannot stop root; the check only means something for other users.
    let is_root = std::fs::write(tmp_dir.join("probe"), b"").is_ok();
    if !is_root {
        assert_eq!(
            ArtifactStore::open(config(dir.path())).unwrap_err().code,
            Code::IoError
        );
    }
    std::fs::set_permissions(&tmp_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = std::fs::remove_file(tmp_dir.join("probe"));
    let (store, report) = ArtifactStore::open(config(dir.path())).unwrap();
    assert_eq!(report.tmp_files_removed, 1);
    assert_exact(&store);
}

#[test]
fn recovery_fails_closed_when_a_directory_entry_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let reserved = {
        let store = crash_at(dir.path(), FailPoint::BeforeRename);
        assert!(store.create(create_req("t", "tmp text")).is_err());
        store.usage().unwrap().reserved_bytes
    };
    assert!(reserved > 0);
    let mut cfg = config(dir.path());
    cfg.fail = Some(Arc::new(|p| {
        if p == FailPoint::RecoveryScanEntry {
            FailAction::FailIo
        } else {
            FailAction::Continue
        }
    }));
    assert_eq!(ArtifactStore::open(cfg).unwrap_err().code, Code::IoError);
    // Nothing was released: the tmp file and its reservation are both still there.
    assert_eq!(tmp_files(&dir.path().join(ARTIFACTS_DIR)), 1);
    let (store, report) = ArtifactStore::open(config(dir.path())).unwrap();
    assert_eq!((report.tmp_files_removed, report.intents_released), (1, 1));
    assert_exact(&store);
}

// ---------- child processes ----------

const CHILD_ENV: &str = "GOAT2_ARTIFACTS_TEST_CRASH_CHILD";
const CHILD_TEST: &str = "artifacts::crash_tests::crash_child_entry";

fn point_named(name: &str) -> FailPoint {
    match name {
        "after_rename" => FailPoint::AfterRename,
        "after_commit" => FailPoint::AfterCommit,
        "recovery_after_unlink" => FailPoint::RecoveryAfterUnlink,
        other => panic!("unknown fail point {other}"),
    }
}

/// Runs only as a child (with [CHILD_ENV] set): opens the store with an exit at the named point
/// and, for `create`, writes one artifact. Reaching the end means the fail point never fired.
#[test]
fn crash_child_entry() {
    let Ok(spec) = std::env::var(CHILD_ENV) else {
        return;
    };
    let mut parts = spec.splitn(3, '|');
    let (mode, point, dir) = (
        parts.next().unwrap(),
        parts.next().unwrap(),
        parts.next().unwrap(),
    );
    let point = point_named(point);
    let mut cfg = config(Path::new(dir));
    cfg.fail = Some(Arc::new(move |p| {
        if p == point {
            FailAction::Exit
        } else {
            FailAction::Continue
        }
    }));
    let store = ArtifactStore::open(cfg).expect("child open").0;
    if mode == "create" {
        let _ = store.create(create_req("child", "child text"));
    }
    panic!("the child did not reach its fail point");
}

fn run_child(mode: &str, point: &str, dir: &Path) -> std::process::ExitStatus {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([CHILD_TEST, "--exact", "--test-threads=1", "--nocapture"])
        .env_clear()
        .env(CHILD_ENV, format!("{mode}|{point}|{}", dir.display()));
    // Windows needs these to start a process; they carry no host identity.
    for name in ["SYSTEMROOT", "SystemRoot", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.status().expect("start the crash child")
}

#[test]
fn a_child_dying_after_rename_and_again_during_recovery_leaves_exact_totals() {
    let dir = tempfile::tempdir().unwrap();
    {
        let store = open(dir.path());
        store.create(create_req("keep", "kept")).unwrap();
    }
    assert_eq!(
        run_child("create", "after_rename", dir.path()).code(),
        Some(77)
    );
    assert_eq!(
        blob_files(&dir.path().join(ARTIFACTS_DIR)).len(),
        2,
        "the orphan is on disk"
    );
    assert_eq!(
        run_child("open", "recovery_after_unlink", dir.path()).code(),
        Some(77)
    );
    let (store, report) = ArtifactStore::open(config(dir.path())).unwrap();
    assert_eq!(report.intents_released, 1);
    assert_eq!(store.usage().unwrap().artifacts, 1);
    assert_eq!(tmp_files(store.root()), 0);
    assert_exact(&store);
}

#[test]
fn a_child_dying_after_commit_keeps_its_artifact() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        run_child("create", "after_commit", dir.path()).code(),
        Some(77)
    );
    let (store, report) = ArtifactStore::open(config(dir.path())).unwrap();
    assert_eq!(report.intents_released, 0);
    assert_eq!(store.usage().unwrap().artifacts, 1);
    assert_exact(&store);
}
