//! Store tests (design section 11): operations, conflicts, idempotency, caps, retention, WAL,
//! migration and the switch-independent store behaviour. Crash tests are in `crash_tests.rs`.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex};

use goat2_contracts::{ArtifactErrorCode as Code, ArtifactKind, ThreadId};

use super::*;

pub(super) fn limits() -> ArtifactLimits {
    ArtifactLimits {
        // Tests must not depend on the free space of the machine they run on.
        min_free_disk_bytes: 0,
        // Tests of the P1-A/P1-B protocol expect GC at once; `gc_tests.rs` sets the real grace.
        blob_gc_grace_ms: 0,
        ..ArtifactLimits::default()
    }
}

pub(super) fn config(dir: &Path) -> ArtifactStoreConfig {
    let mut c = ArtifactStoreConfig::new(dir, "host-a");
    c.limits = limits();
    c
}

pub(super) fn open(dir: &Path) -> ArtifactStore {
    ArtifactStore::open(config(dir)).expect("open").0
}

pub(super) fn create_req(title: &str, text: &str) -> CreateArtifact {
    CreateArtifact {
        request: None,
        title: title.into(),
        kind: ArtifactKind::Html,
        project_id: None,
        project_from_thread: false,
        thread_id: None,
        origin: Default::default(),
        capabilities: Default::default(),
        labels: Default::default(),
        text: text.into(),
    }
}

pub(super) fn key(id: &str) -> Option<RequestKey> {
    Some(RequestKey {
        host_id: "host-a".into(),
        caller_scope: "thr_1".into(),
        client_request_id: id.into(),
    })
}

pub(super) fn replace(id: &ArtifactId, expected: u32, text: &str) -> UpdateArtifact {
    UpdateArtifact {
        request: None,
        artifact_id: id.clone(),
        expected_version: expected,
        edit: ArtifactEdit::Replace { text: text.into() },
    }
}

fn patch(id: &ArtifactId, expected: u32, old: &str, new: &str) -> UpdateArtifact {
    UpdateArtifact {
        request: None,
        artifact_id: id.clone(),
        expected_version: expected,
        edit: ArtifactEdit::Patch {
            old_text: old.into(),
            new_text: new.into(),
        },
    }
}

#[test]
fn retained_and_pinned_counts_follow_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.limits.max_rolling_versions = 2;
    let store = ArtifactStore::open(cfg).unwrap().0;
    let created = store.create(create_req("counts", "one")).unwrap();
    let id = created.artifact.artifact_id;
    assert_eq!(created.artifact.version_count, Some(1));
    store.pin_version(&id, 1).unwrap();
    assert_eq!(store.get(&id).unwrap().pinned_count, 1);
    store.update(replace(&id, 1, "two")).unwrap();
    store.update(replace(&id, 2, "three")).unwrap();
    store.update(replace(&id, 3, "four")).unwrap();
    let record = store.get(&id).unwrap();
    assert_eq!(record.version_count, Some(3));
    assert_eq!(record.pinned_count, 1);
    store.unpin_version(&id, 1).unwrap();
    assert_eq!(store.get(&id).unwrap().pinned_count, 0);
}

#[test]
fn rename_and_star_preserve_versions_and_star_does_not_reorder() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(10));
    let mut cfg = config(dir.path());
    let clock = now.clone();
    cfg.clock = Arc::new(move || clock.load(Ordering::SeqCst));
    let store = ArtifactStore::open(cfg).unwrap().0;
    let id = store
        .create(create_req("original", "one"))
        .unwrap()
        .artifact
        .artifact_id;
    for title in ["", "  ", "bad\u{0}title", &"x".repeat(201)] {
        assert_eq!(
            store.rename(&id, title).unwrap_err().code,
            Code::InvalidRequest
        );
    }
    now.store(20, Ordering::SeqCst);
    let renamed = store.rename(&id, "  renamed  ").unwrap();
    assert_eq!(renamed.artifact.title, "renamed");
    assert_eq!(renamed.artifact.updated_at_ms, 20);
    assert_eq!(renamed.versions.len(), 1);
    now.store(30, Ordering::SeqCst);
    let starred = store.set_starred(&id, true).unwrap();
    assert!(starred.artifact.starred);
    assert_eq!(starred.artifact.updated_at_ms, 20);
    assert_eq!(starred.versions.len(), 1);
    assert!(!store.set_starred(&id, false).unwrap().artifact.starred);
}

#[test]
fn restore_creates_a_version_and_replays_before_checking_the_latest() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let first = store.create(create_req("a", "original")).unwrap();
    let id = first.artifact.artifact_id;
    store.update(replace(&id, 1, "changed")).unwrap();
    let request = UpdateArtifact {
        request: key("restore-1"),
        artifact_id: id.clone(),
        expected_version: 2,
        edit: ArtifactEdit::Restore { version: 1 },
    };
    let restored = store.update(request.clone()).unwrap();
    assert_eq!(restored.version.version, 3);
    assert_eq!(restored.version.change, ArtifactChange::Restore);
    assert_eq!(store.read(&id, Some(3)).unwrap().text, "original");
    assert!(store.update(request.clone()).unwrap().replayed);
    let mut different = request.clone();
    different.edit = ArtifactEdit::Restore { version: 2 };
    assert_eq!(
        store.update(different).unwrap_err().code,
        Code::IdempotencyConflict
    );
    let mut stale = request;
    stale.request = key("restore-2");
    assert_eq!(store.update(stale).unwrap_err().code, Code::VersionConflict);
    let mut missing = replace(&id, 3, "unused");
    missing.edit = ArtifactEdit::Restore { version: 99 };
    assert_eq!(
        store.update(missing.clone()).unwrap_err().code,
        Code::NotFound
    );
    missing.edit = ArtifactEdit::Restore { version: 0 };
    assert_eq!(
        store.update(missing).unwrap_err().code,
        Code::InvalidRequest
    );
}

/// Every final blob file on disk: (hash, size).
pub(super) fn blob_files(root: &Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let sha_dir = blobs::sha_dir(root);
    for ab in std::fs::read_dir(sha_dir).unwrap().flatten() {
        for cd in std::fs::read_dir(ab.path()).unwrap().flatten() {
            for f in std::fs::read_dir(cd.path()).unwrap().flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                out.push((
                    name.trim_end_matches(".zst").to_owned(),
                    f.metadata().unwrap().len(),
                ));
            }
        }
    }
    out.sort();
    out
}

pub(super) fn tmp_files(root: &Path) -> usize {
    std::fs::read_dir(blobs::tmp_dir(root)).unwrap().count()
}

/// The quota invariant at rest: no reservation, every blob row has its file and vice versa, and
/// the committed total equals the bytes of those files exactly.
pub(super) fn assert_exact(store: &ArtifactStore) {
    let usage = store.usage().unwrap();
    assert_eq!(usage.reserved_bytes, 0, "no reservation at rest");
    let files = blob_files(store.root());
    let conn = store.reader().unwrap();
    let mut stmt = conn
        .prepare("SELECT blob_sha256, stored_bytes, ref_count, unreferenced_at_ms FROM blobs ORDER BY blob_sha256")
        .unwrap();
    let rows: Vec<(String, i64, i64, Option<i64>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let row_files: Vec<(String, u64)> = rows
        .iter()
        .map(|(s, b, _, _)| (s.clone(), *b as u64))
        .collect();
    assert_eq!(
        row_files, files,
        "blob rows and blob files match one to one"
    );
    for (sha, _, refs, unreferenced_at) in &rows {
        let versions: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM artifact_versions WHERE blob_sha256 = ?1",
                params![sha],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(*refs, versions, "ref_count matches versions");
        // P1-C: an unreferenced blob at rest is one inside its GC grace, and it says since when.
        assert_eq!(
            *refs == 0,
            unreferenced_at.is_some(),
            "a blob is unreferenced exactly when its grace is stamped"
        );
    }
    assert_eq!(
        usage.committed_bytes,
        files.iter().map(|(_, n)| n).sum::<u64>()
    );
    assert_eq!(tmp_files(store.root()), 0, "no tmp files at rest");
}

pub(super) fn exec(store: &ArtifactStore, statement: &str) {
    store.writer().execute_batch(statement).unwrap();
}

#[test]
fn create_read_patch_and_replace() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let mut req = create_req("  Plan  ", "<h1>Hello</h1>");
    req.thread_id = Some(ThreadId::new("thr_1"));
    req.project_id = Some("proj_1".into());
    let created = store.create(req).unwrap();
    let id = created.artifact.artifact_id.clone();
    assert!(id.is_well_formed() && created.version.version_id.is_well_formed());
    assert_eq!(created.artifact.title, "Plan");
    assert_eq!(created.artifact.latest_version, 1);
    assert_eq!(created.version.change, ArtifactChange::Create);
    assert_eq!(
        created.artifact.capabilities,
        ArtifactCapabilities::default()
    );

    let v2 = store.update(patch(&id, 1, "Hello", "World")).unwrap();
    assert_eq!(v2.version.version, 2);
    assert_eq!(v2.version.change, ArtifactChange::Patch);
    let v3 = store.update(replace(&id, 2, "# Replaced")).unwrap();
    assert_eq!(v3.artifact.latest_version, 3);

    assert_eq!(store.read(&id, None).unwrap().text, "# Replaced");
    assert_eq!(store.read(&id, Some(2)).unwrap().text, "<h1>World</h1>");
    assert_eq!(store.read(&id, Some(1)).unwrap().text, "<h1>Hello</h1>");
    assert_eq!(store.versions(&id).unwrap().len(), 3);
    assert_eq!(
        store.get(&id).unwrap().thread_id,
        Some(ThreadId::new("thr_1"))
    );
    assert_eq!(store.read(&id, Some(9)).unwrap_err().code, Code::NotFound);
    assert_eq!(
        store
            .read(&ArtifactId::new(format!("art_{}", "0".repeat(32))), None)
            .unwrap_err()
            .code,
        Code::NotFound
    );
    assert_exact(&store);

    // Survives a restart.
    drop(store);
    let store = open(dir.path());
    assert_eq!(store.read(&id, None).unwrap().text, "# Replaced");
    assert_exact(&store);
}

#[test]
fn invalid_input_is_refused_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    for title in ["", "   ", "a\u{7}b", &"x".repeat(201)] {
        assert_eq!(
            store.create(create_req(title, "t")).unwrap_err().code,
            Code::InvalidRequest
        );
    }
    let mut bad_kind = create_req("t", "t");
    bad_kind.kind = ArtifactKind::Unknown("react".into());
    assert_eq!(
        store.create(bad_kind).unwrap_err().code,
        Code::InvalidRequest
    );
    let mut bad_key = create_req("t", "t");
    bad_key.request = key("has space");
    assert_eq!(
        store.create(bad_key).unwrap_err().code,
        Code::InvalidRequest
    );
    let id = store
        .create(create_req("t", "abc"))
        .unwrap()
        .artifact
        .artifact_id;
    assert_eq!(
        store.update(patch(&id, 1, "", "x")).unwrap_err().code,
        Code::InvalidRequest
    );
    assert_eq!(store.usage().unwrap().artifacts, 1);
    assert_exact(&store);
}

#[test]
fn stale_version_and_failed_patches_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let id = store
        .create(create_req("t", "one two two"))
        .unwrap()
        .artifact
        .artifact_id;
    store.update(replace(&id, 1, "one two two three")).unwrap();
    let before = (store.usage().unwrap(), blob_files(store.root()));

    assert_eq!(
        store.update(replace(&id, 1, "new")).unwrap_err().code,
        Code::VersionConflict
    );
    assert_eq!(
        store.update(patch(&id, 2, "four", "4")).unwrap_err().code,
        Code::PatchNotFound
    );
    assert_eq!(
        store.update(patch(&id, 2, "two", "2")).unwrap_err().code,
        Code::PatchAmbiguous
    );
    assert_eq!(
        store.update(patch(&id, 1, "one", "1")).unwrap_err().code,
        Code::VersionConflict
    );

    assert_eq!((store.usage().unwrap(), blob_files(store.root())), before);
    assert_eq!(store.get(&id).unwrap().latest_version, 2);
    assert_exact(&store);
}

#[test]
fn client_request_ids_replay_conflict_and_expire() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(1_000));
    let mut cfg = config(dir.path());
    let clock = now.clone();
    cfg.clock = Arc::new(move || clock.load(Ordering::SeqCst));
    cfg.limits.max_rolling_versions = 1;
    cfg.limits.max_request_entries = 3;
    let store = ArtifactStore::open(cfg).unwrap().0;

    let mut create = create_req("t", "v1");
    create.request = key("c-1");
    let first = store.create(create.clone()).unwrap();
    let again = store.create(create.clone()).unwrap();
    assert!(again.replayed && !first.replayed);
    assert_eq!(again.version.version_id, first.version.version_id);
    assert_eq!(store.usage().unwrap().artifacts, 1);

    // Same key, different payload.
    let mut other = create.clone();
    other.text = "different".into();
    assert_eq!(
        store.create(other).unwrap_err().code,
        Code::IdempotencyConflict
    );
    // The key is scoped by caller and operation: another caller may reuse it.
    let mut elsewhere = create.clone();
    elsewhere.request.as_mut().unwrap().caller_scope = "thr_2".into();
    assert!(!store.create(elsewhere).unwrap().replayed);

    // An update retried after newer versions (and after its version was pruned) replays.
    let id = first.artifact.artifact_id.clone();
    let mut up = replace(&id, 1, "v2");
    up.request = key("u-1");
    let v2 = store.update(up.clone()).unwrap();
    store.update(replace(&id, 2, "v3")).unwrap();
    assert!(
        store.read(&id, Some(2)).is_err(),
        "v2 was pruned (one rolling version)"
    );
    let replay = store.update(up.clone()).unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.version, v2.version);

    // After 24 h the key is forgotten: the same request is new again (and stale now).
    now.fetch_add(ARTIFACT_REQUEST_RETENTION_MS, Ordering::SeqCst);
    assert_eq!(store.update(up).unwrap_err().code, Code::VersionConflict);

    // LRU: past three entries the least recently used goes.
    for i in 0..3 {
        let mut c = create_req("t", &format!("lru {i}"));
        c.request = key(&format!("lru-{i}"));
        store.create(c).unwrap();
        now.fetch_add(1, Ordering::SeqCst);
    }
    // Touch lru-0 so lru-1 is the least recently used.
    let mut c0 = create_req("t", "lru 0");
    c0.request = key("lru-0");
    assert!(store.create(c0).unwrap().replayed);
    now.fetch_add(1, Ordering::SeqCst);
    let mut c3 = create_req("t", "lru 3");
    c3.request = key("lru-3");
    store.create(c3).unwrap();
    let mut c1 = create_req("t", "lru 1");
    c1.request = key("lru-1");
    assert!(!store.create(c1).unwrap().replayed, "lru-1 was evicted");
    let ledger: i64 = store
        .reader()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM request_ledger", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ledger, 3);
    assert_exact(&store);
}

#[test]
fn concurrent_writers_on_one_version_commit_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let id = store
        .create(create_req("t", "base"))
        .unwrap()
        .artifact
        .artifact_id;
    let n = 8;
    let barrier = Arc::new(Barrier::new(n));
    let handles: Vec<_> = (0..n)
        .map(|i| {
            let (store, id, barrier) = (store.clone(), id.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                store.update(replace(&id, 1, &format!("writer {i}")))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let ok = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(ok, 1, "exactly one writer commits");
    for r in results.iter().filter_map(|r| r.as_ref().err()) {
        assert_eq!(r.code, Code::VersionConflict);
    }
    assert_eq!(store.get(&id).unwrap().latest_version, 2);
    assert_exact(&store);
}

#[test]
fn identical_text_is_stored_once_and_counted_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let n = 6;
    let barrier = Arc::new(Barrier::new(n));
    let handles: Vec<_> = (0..n)
        .map(|_| {
            let (store, barrier) = (store.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                store.create(create_req("t", "same text")).unwrap()
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let files = blob_files(store.root());
    assert_eq!(files.len(), 1);
    let usage = store.usage().unwrap();
    assert_eq!(usage.artifacts, 6);
    assert_eq!(usage.committed_bytes, files[0].1);
    assert_exact(&store);
}

#[test]
fn caps_fail_closed_and_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.limits.max_artifacts = 3;
    cfg.limits.max_text_bytes = 64;
    let store = ArtifactStore::open(cfg.clone()).unwrap().0;
    assert_eq!(
        store
            .create(create_req("t", &"x".repeat(65)))
            .unwrap_err()
            .code,
        Code::TooLarge
    );
    let id = store
        .create(create_req("t", "a"))
        .unwrap()
        .artifact
        .artifact_id;
    store.create(create_req("t", "b")).unwrap();
    store.create(create_req("t", "c")).unwrap();
    assert_eq!(
        store.create(create_req("t", "d")).unwrap_err().code,
        Code::ArtifactLimitExceeded
    );
    // A patch whose result passes the text cap is refused too.
    store.update(replace(&id, 1, &"y".repeat(60))).unwrap();
    assert_eq!(
        store
            .update(patch(&id, 2, "yy", &"z".repeat(10)))
            .unwrap_err()
            .code,
        Code::PatchAmbiguous
    );
    assert_eq!(
        store
            .update(patch(&id, 2, &"y".repeat(60), &"z".repeat(65)))
            .unwrap_err()
            .code,
        Code::TooLarge
    );
    assert_exact(&store);
    drop(store);
    let store = ArtifactStore::open(cfg).unwrap().0;
    assert_eq!(
        store.create(create_req("t", "d")).unwrap_err().code,
        Code::ArtifactLimitExceeded
    );
    assert_exact(&store);
}

#[test]
fn the_hard_quota_counts_compressed_deduplicated_bytes_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    let one = blobs::compress(b"first text").unwrap().len() as u64;
    let two = blobs::compress(b"second text").unwrap().len() as u64;
    cfg.limits.hard_stored_bytes = one + two;
    cfg.limits.soft_stored_bytes = one;
    let store = ArtifactStore::open(cfg.clone()).unwrap().0;
    store.create(create_req("t", "first text")).unwrap();
    assert!(!store.usage().unwrap().soft_limit_exceeded);
    store.create(create_req("t", "second text")).unwrap();
    let usage = store.usage().unwrap();
    assert_eq!(usage.stored_bytes, one + two);
    assert!(usage.soft_limit_exceeded);
    assert_eq!(
        store
            .create(create_req("t", "third text"))
            .unwrap_err()
            .code,
        Code::QuotaExceeded
    );
    // Deduplicated text reserves nothing and still fits.
    store.create(create_req("t", "first text")).unwrap();
    assert_exact(&store);
    drop(store);
    let store = ArtifactStore::open(cfg).unwrap().0;
    assert_eq!(store.usage().unwrap().stored_bytes, one + two);
    assert_eq!(
        store
            .create(create_req("t", "third text"))
            .unwrap_err()
            .code,
        Code::QuotaExceeded
    );
    assert_exact(&store);
}

#[test]
fn concurrent_writes_at_the_quota_boundary_never_overshoot() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    let each = blobs::compress(b"boundary 0").unwrap().len() as u64;
    cfg.limits.hard_stored_bytes = each * 3;
    let store = ArtifactStore::open(cfg).unwrap().0;
    let n = 8;
    let barrier = Arc::new(Barrier::new(n));
    let handles: Vec<_> = (0..n)
        .map(|i| {
            let (store, barrier) = (store.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                store.create(create_req("t", &format!("boundary {i}")))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let ok = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(ok, 3, "exactly the writes that fit commit");
    assert!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| e.code == Code::QuotaExceeded)
    );
    assert!(store.usage().unwrap().stored_bytes <= each * 3);
    assert_exact(&store);
}

#[test]
fn the_free_space_floor_refuses_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.limits.min_free_disk_bytes = u64::MAX;
    let store = ArtifactStore::open(cfg).unwrap().0;
    assert_eq!(
        store.create(create_req("t", "x")).unwrap_err().code,
        Code::DiskSpaceLow
    );
    assert_eq!(
        store.usage().unwrap(),
        ArtifactUsage {
            artifacts: 0,
            committed_bytes: 0,
            reserved_bytes: 0,
            stored_bytes: 0,
            soft_limit_exceeded: false
        }
    );
    assert_exact(&store);
}

#[test]
fn concurrency_permits_answer_busy() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let id = store
        .create(create_req("t", "x"))
        .unwrap()
        .artifact
        .artifact_id;
    let held: Vec<_> = (0..ARTIFACT_MAX_CONCURRENT_WRITES)
        .map(|_| store.inner.writes.try_acquire().unwrap())
        .collect();
    assert_eq!(
        store.create(create_req("t", "y")).unwrap_err().code,
        Code::Busy
    );
    assert_eq!(
        store.update(replace(&id, 1, "y")).unwrap_err().code,
        Code::Busy
    );
    drop(held);
    let reads: Vec<_> = (0..ARTIFACT_MAX_CONCURRENT_READS)
        .map(|_| store.inner.reads.try_acquire().unwrap())
        .collect();
    assert_eq!(store.read(&id, None).unwrap_err().code, Code::Busy);
    drop(reads);
    assert_eq!(store.read(&id, None).unwrap().text, "x");
    store.update(replace(&id, 1, "y")).unwrap();
}

#[test]
fn retention_keeps_pinned_and_held_versions_and_caps_pins() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.limits.max_rolling_versions = 3;
    cfg.limits.max_pinned_versions = 2;
    let store = ArtifactStore::open(cfg).unwrap().0;
    let id = store
        .create(create_req("t", "v1"))
        .unwrap()
        .artifact
        .artifact_id;
    store.update(replace(&id, 1, "v2")).unwrap();
    store.update(replace(&id, 2, "v3")).unwrap();
    store.pin_version(&id, 1).unwrap();
    store.pin_version(&id, 3).unwrap();
    store.pin_version(&id, 3).unwrap(); // already pinned: no change
    assert_eq!(
        store.pin_version(&id, 2).unwrap_err().code,
        Code::PinnedVersionLimitExceeded
    );
    // A share or snapshot hold (no API in P1-A): seeded.
    exec(
        &store,
        &format!(
            "UPDATE artifact_versions SET hold_count = 1 WHERE artifact_id = '{id}' AND version = 2"
        ),
    );
    for v in 3..13 {
        store
            .update(replace(&id, v, &format!("v{}", v + 1)))
            .unwrap();
    }
    let kept: Vec<u32> = store
        .versions(&id)
        .unwrap()
        .iter()
        .map(|v| v.version)
        .collect();
    // Pinned 1 and 3, held 2, and the three newest rolling versions.
    assert_eq!(kept, vec![1, 2, 3, 11, 12, 13]);
    assert_eq!(store.read(&id, Some(1)).unwrap().text, "v1");
    assert_eq!(store.read(&id, Some(2)).unwrap().text, "v2");
    // Every older version is pinned or held: writes are never refused for retention.
    store.update(replace(&id, 13, "v14")).unwrap();
    // Unpinning makes version 3 rolling again; the next write prunes it.
    store.unpin_version(&id, 3).unwrap();
    store.update(replace(&id, 14, "v15")).unwrap();
    let kept: Vec<u32> = store
        .versions(&id)
        .unwrap()
        .iter()
        .map(|v| v.version)
        .collect();
    assert_eq!(kept, vec![1, 2, 13, 14, 15]);
    assert_exact(&store);
}

#[test]
fn a_decompression_bomb_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let created = store.create(create_req("t", "small")).unwrap();
    let id = created.artifact.artifact_id;
    let sha = created.version.content_sha256;
    let bomb = blobs::compress(&vec![b'a'; 30 << 20]).unwrap();
    std::fs::write(blobs::final_path(store.root(), &sha), &bomb).unwrap();
    exec(
        &store,
        &format!(
            "UPDATE artifact_versions SET stored_bytes = {}, raw_bytes = {} WHERE artifact_id = '{id}'",
            bomb.len(),
            30u64 << 20
        ),
    );
    assert_eq!(
        store.read(&id, None).unwrap_err().code,
        Code::DecodeLimitExceeded
    );
    // A blob that decodes but does not match its version is corrupt, never returned.
    std::fs::write(
        blobs::final_path(store.root(), &sha),
        blobs::compress(b"other").unwrap(),
    )
    .unwrap();
    exec(
        &store,
        &format!("UPDATE artifact_versions SET stored_bytes = 100 WHERE artifact_id = '{id}'"),
    );
    assert_eq!(store.read(&id, None).unwrap_err().code, Code::Corrupt);
}

#[test]
fn a_blocked_checkpoint_keeps_writes_working() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let id = store
        .create(create_req("t", "v1"))
        .unwrap()
        .artifact
        .artifact_id;
    let reader = sqlite::open_raw(&store.inner.db_path, false).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get(0))
        .unwrap();
    for v in 1..20 {
        store
            .update(replace(&id, v, &format!("v{}", v + 1)))
            .unwrap();
    }
    let blocked = store.maintain();
    assert!(blocked.checkpoint_blocked);
    assert!(blocked.wal_bytes > 0);
    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    let clear = store.maintain();
    assert!(!clear.checkpoint_blocked);
    assert_eq!(clear.wal_bytes, 0);
    assert_eq!(store.read(&id, None).unwrap().text, "v20");
    assert_exact(&store);
}

#[test]
fn a_newer_schema_is_refused_untouched_and_a_second_opener_is_locked() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    // A live owner keeps the lock for the whole wait.
    let mut second = config(dir.path());
    second.lock_wait = std::time::Duration::from_millis(100);
    assert_eq!(ArtifactStore::open(second).unwrap_err().code, Code::Locked);
    store.create(create_req("t", "x")).unwrap();
    exec(&store, "PRAGMA user_version = 99");
    store.maintain();
    let db = store.inner.db_path.clone();
    drop(store);
    let before = std::fs::read(&db).unwrap();
    assert_eq!(
        ArtifactStore::open(config(dir.path())).unwrap_err().code,
        Code::SchemaTooNew
    );
    assert_eq!(std::fs::read(&db).unwrap(), before);
}

#[test]
fn detaching_a_thread_keeps_its_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let mut ids = Vec::new();
    for thread in ["thr_1", "thr_1", "thr_2"] {
        let mut req = create_req("t", thread);
        req.thread_id = Some(ThreadId::new(thread));
        ids.push(store.create(req).unwrap().artifact.artifact_id);
    }
    let of = |thread: &str| {
        let mut found = store.artifacts_of(&ThreadId::new(thread)).unwrap();
        found.sort();
        found
    };
    let mut first_two = ids[..2].to_vec();
    first_two.sort();
    assert_eq!(of("thr_1"), first_two);
    assert_eq!(of("thr_2"), ids[2..]);
    assert!(of("thr_3").is_empty());
    assert_eq!(store.detach_thread(&ThreadId::new("thr_1")).unwrap(), 2);
    assert!(of("thr_1").is_empty());
    assert_eq!(store.get(&ids[0]).unwrap().thread_id, None);
    assert_eq!(store.read(&ids[1], None).unwrap().text, "thr_1");
    assert_eq!(
        store.get(&ids[2]).unwrap().thread_id,
        Some(ThreadId::new("thr_2"))
    );
    assert_eq!(store.detach_thread(&ThreadId::new("thr_1")).unwrap(), 0);
}

#[cfg(unix)]
#[test]
fn store_files_are_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let created = store.create(create_req("t", "secret-ish")).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(store.root()), 0o700);
    assert_eq!(mode(&store.inner.db_path), 0o600);
    assert_eq!(
        mode(&blobs::final_path(
            store.root(),
            &created.version.content_sha256
        )),
        0o600
    );
    assert_eq!(mode(&blobs::sha_dir(store.root())), 0o700);
}

/// A fail hook that pauses one named thread at one point until released.
pub(super) struct Pause {
    pub point: FailPoint,
    pub thread: &'static str,
    pub reached: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    pub release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl Pause {
    /// Returns the pause and (reached, release) ends for the test.
    pub fn new(
        point: FailPoint,
        thread: &'static str,
    ) -> (
        Arc<Self>,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (reached_tx, reached_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        (
            Arc::new(Self {
                point,
                thread,
                reached: Mutex::new(Some(reached_tx)),
                release: Mutex::new(Some(release_rx)),
            }),
            reached_rx,
            release_tx,
        )
    }

    pub fn check(&self, point: FailPoint) {
        if point != self.point || std::thread::current().name() != Some(self.thread) {
            return;
        }
        let reached = self.reached.lock().unwrap().take();
        let release = self.release.lock().unwrap().take();
        if let (Some(reached), Some(release)) = (reached, release) {
            reached.send(()).unwrap();
            release.recv().unwrap();
        }
    }
}

#[test]
fn a_retry_racing_its_original_replays() {
    let dir = tempfile::tempdir().unwrap();
    let (pause, reached, release) = Pause::new(FailPoint::AfterRename, "original");
    let mut cfg = config(dir.path());
    let hook = pause.clone();
    cfg.fail = Some(Arc::new(move |p| {
        hook.check(p);
        FailAction::Continue
    }));
    let store = ArtifactStore::open(cfg).unwrap().0;
    let id = store
        .create(create_req("t", "base"))
        .unwrap()
        .artifact
        .artifact_id;
    let mut up = replace(&id, 1, "new text");
    up.request = key("retry-1");
    let original = {
        let (store, up) = (store.clone(), up.clone());
        std::thread::Builder::new()
            .name("original".into())
            .spawn(move || store.update(up))
            .unwrap()
    };
    // The original passed its ledger check and published its blob; the retry runs whole now.
    reached.recv().unwrap();
    let retry = store.update(up).unwrap();
    release.send(()).unwrap();
    let original = original.join().unwrap().unwrap();
    assert_eq!(original.version.version_id, retry.version.version_id);
    assert!(
        original.replayed != retry.replayed,
        "one committed, the other replayed"
    );
    assert_eq!(store.get(&id).unwrap().latest_version, 2);
    assert_exact(&store);
}

#[test]
fn an_abort_beside_a_live_same_hash_writer_leaves_no_tmp_and_keeps_its_blob() {
    let dir = tempfile::tempdir().unwrap();
    let (pause, reached, release) = Pause::new(FailPoint::AfterRename, "live");
    let fail_rename = Arc::new(AtomicBool::new(false));
    let mut cfg = config(dir.path());
    let (hook, fail) = (pause.clone(), fail_rename.clone());
    cfg.fail = Some(Arc::new(move |p| {
        hook.check(p);
        if p == FailPoint::BeforeRename && fail.load(Ordering::SeqCst) {
            FailAction::FailIo
        } else {
            FailAction::Continue
        }
    }));
    let store = ArtifactStore::open(cfg).unwrap().0;
    let live = {
        let store = store.clone();
        std::thread::Builder::new()
            .name("live".into())
            .spawn(move || store.create(create_req("t", "shared text")))
            .unwrap()
    };
    reached.recv().unwrap();
    // The live writer's blob is published; five writers of the same text abort after writing tmp.
    fail_rename.store(true, Ordering::SeqCst);
    for _ in 0..5 {
        assert_eq!(
            store
                .create(create_req("t", "shared text"))
                .unwrap_err()
                .code,
            Code::IoError
        );
        assert_eq!(tmp_files(store.root()), 0);
        assert_eq!(
            blob_files(store.root()).len(),
            1,
            "the live writer's file stays"
        );
    }
    fail_rename.store(false, Ordering::SeqCst);
    release.send(()).unwrap();
    let live = live.join().unwrap().unwrap();
    assert_eq!(
        store.read(&live.artifact.artifact_id, None).unwrap().text,
        "shared text"
    );
    assert_exact(&store);
}

#[test]
fn a_failed_abort_unlink_stays_counted_until_the_next_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let failing = Arc::new(AtomicBool::new(true));
    let mut cfg = config(dir.path());
    let f = failing.clone();
    cfg.fail = Some(Arc::new(move |p| match p {
        FailPoint::BeforeRename | FailPoint::AbortUnlink if f.load(Ordering::SeqCst) => {
            FailAction::FailIo
        }
        _ => FailAction::Continue,
    }));
    let store = ArtifactStore::open(cfg).unwrap().0;
    let size = blobs::compress(b"stuck").unwrap().len() as u64;
    assert_eq!(
        store.create(create_req("t", "stuck")).unwrap_err().code,
        Code::IoError
    );
    let usage = store.usage().unwrap();
    assert_eq!(
        usage.reserved_bytes, size,
        "the aborted intent keeps its bytes counted"
    );
    assert_eq!(tmp_files(store.root()), 1);
    failing.store(false, Ordering::SeqCst);
    store.maintain();
    assert_exact(&store);
    assert_eq!(store.usage().unwrap().stored_bytes, 0);
}

#[test]
fn gc_removes_pruned_blobs_and_keeps_shared_ones() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.limits.max_rolling_versions = 1;
    let store = ArtifactStore::open(cfg).unwrap().0;
    let a = store
        .create(create_req("a", "shared"))
        .unwrap()
        .artifact
        .artifact_id;
    let b = store
        .create(create_req("b", "shared"))
        .unwrap()
        .artifact
        .artifact_id;
    store.update(replace(&a, 1, "a2")).unwrap();
    // "shared" is still referenced by b.
    assert_eq!(store.read(&b, None).unwrap().text, "shared");
    store.update(replace(&b, 1, "b2")).unwrap();
    let shas: BTreeSet<String> = blob_files(store.root())
        .into_iter()
        .map(|(s, _)| s)
        .collect();
    assert_eq!(shas.len(), 2, "only a2 and b2 remain");
    assert_exact(&store);
}

#[test]
fn a_gc_failure_after_unlink_never_lets_a_row_claim_a_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let fail_once = Arc::new(AtomicBool::new(true));
    let mut cfg = config(dir.path());
    cfg.limits.max_rolling_versions = 1;
    let f = fail_once.clone();
    cfg.fail = Some(Arc::new(move |p| {
        if p == FailPoint::GcAfterUnlink && f.swap(false, Ordering::SeqCst) {
            FailAction::FailIo
        } else {
            FailAction::Continue
        }
    }));
    let store = ArtifactStore::open(cfg).unwrap().0;
    let a = store
        .create(create_req("a", "old text"))
        .unwrap()
        .artifact
        .artifact_id;
    let old_size = blobs::compress(b"old text").unwrap().len() as u64;
    // Prunes "old text"; GC unlinks its file and then fails before dropping the row.
    store.update(replace(&a, 1, "new text")).unwrap();
    let old_sha = sha256_hex(b"old text");
    assert!(!blobs::final_path(store.root(), &old_sha).exists());
    let row = blob_row(&store.reader().unwrap(), &old_sha).unwrap();
    assert_eq!(
        row,
        Some((old_size, 0, false)),
        "the row stays, counted and marked deleting"
    );
    // The same text again: no dedup onto the deleting row; a fresh file, the row revived.
    let b = store
        .create(create_req("b", "old text"))
        .unwrap()
        .artifact
        .artifact_id;
    assert_eq!(store.read(&b, None).unwrap().text, "old text");
    assert_exact(&store);
    // And without a rewrite, the next pass finishes the deletion.
    store.update(replace(&b, 1, "b2")).unwrap();
    store.maintain();
    assert!(
        blob_row(&store.reader().unwrap(), &old_sha)
            .unwrap()
            .is_none()
    );
    assert_exact(&store);
}

#[cfg(unix)]
#[test]
fn a_data_dir_below_a_symlink_opens_and_a_symlinked_store_dir_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    // As on macOS, where temp and home paths run through /var -> /private/var.
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let store = open(&link);
    let id = store
        .create(create_req("t", "through a link"))
        .unwrap()
        .artifact
        .artifact_id;
    drop(store);
    let store = open(&real);
    assert_eq!(store.read(&id, None).unwrap().text, "through a link");
    assert_exact(&store);
    drop(store);

    // The store's own directory must not be a symlink.
    let other = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(real.join(ARTIFACTS_DIR), other.path().join(ARTIFACTS_DIR)).unwrap();
    assert_eq!(
        ArtifactStore::open(config(other.path())).unwrap_err().code,
        Code::IoError
    );
}

#[test]
fn pre_migration_sqlite_safety_backup_captures_v3_snapshot_and_sweeps_stale_temps() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let created = store
        .create(create_req("keep-me", "pre-migration text"))
        .unwrap();
    let db_path = store.inner.db_path.clone();
    let root = store.inner.root.clone();
    // Downgrade on-disk schema to v3 (drop the v4 `starred` column and set user_version = 3)
    // to exercise the real v3 -> v4 migration path with WAL checkpoint + safety backup.
    drop(store);
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        schema_v5::undo(&conn);
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             CREATE TABLE artifacts_v3 (
                 artifact_id TEXT PRIMARY KEY NOT NULL,
                 title TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 status TEXT NOT NULL,
                 project_id TEXT,
                 thread_id TEXT,
                 latest_version INTEGER NOT NULL,
                 latest_version_id TEXT NOT NULL,
                 capabilities_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 origin TEXT NOT NULL DEFAULT 'local'
             ) STRICT;
             INSERT INTO artifacts_v3 SELECT artifact_id, title, kind, status, project_id, thread_id, latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms, origin FROM artifacts;
             DROP TABLE artifacts;
             ALTER TABLE artifacts_v3 RENAME TO artifacts;
             PRAGMA user_version = 3;",
        )
        .unwrap();
    }

    // Plant a crash-torn sibling temp file in the artifact store root.
    let stale_tmp = root.join(".artifacts.sqlite.99999991.deadbeef.tmp");
    std::fs::write(&stale_tmp, b"torn-sqlite-tmp").unwrap();

    // Open triggers WAL checkpoint -> pre-v4 backup -> v3->v4 migration + stale temp sweep.
    let migrated = open(dir.path());
    assert!(!stale_tmp.exists(), "stale temp must be swept on open");
    assert_eq!(
        migrated
            .read(&created.artifact.artifact_id, None)
            .unwrap()
            .text,
        "pre-migration text"
    );

    let backup_path = root.join(format!(
        "artifacts.sqlite.pre-v{ARTIFACT_SCHEMA_VERSION}.bak"
    ));
    assert!(backup_path.is_file(), "pre-migration backup must exist");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&backup_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    // Verify the backup is a valid, self-contained v3 SQLite snapshot with the original row.
    let bak_conn = rusqlite::Connection::open_with_flags(
        &backup_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let bak_version: i64 = bak_conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(bak_version, 3);
    let bak_title: String = bak_conn
        .query_row(
            "SELECT title FROM artifacts WHERE artifact_id = ?1",
            [created.artifact.artifact_id.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bak_title, "keep-me");
    drop(bak_conn);
    drop(migrated);

    // Retry with an already-existing regular `.pre-v4.bak` preserves the original snapshot
    // (never clobbering it with a later state).
    let original_bak_bytes = std::fs::read(&backup_path).unwrap();
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        schema_v5::undo(&conn);
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             CREATE TABLE artifacts_v3_retry (
                 artifact_id TEXT PRIMARY KEY NOT NULL,
                 title TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 status TEXT NOT NULL,
                 project_id TEXT,
                 thread_id TEXT,
                 latest_version INTEGER NOT NULL,
                 latest_version_id TEXT NOT NULL,
                 capabilities_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 origin TEXT NOT NULL DEFAULT 'local'
             ) STRICT;
             INSERT INTO artifacts_v3_retry SELECT artifact_id, 'mutated-title', kind, status, project_id, thread_id, latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms, origin FROM artifacts;
             DROP TABLE artifacts;
             ALTER TABLE artifacts_v3_retry RENAME TO artifacts;
             PRAGMA user_version = 3;",
        )
        .unwrap();
    }
    let retried = open(dir.path());
    assert_eq!(
        std::fs::read(&backup_path).unwrap(),
        original_bak_bytes,
        "existing regular pre-migration backup must not be clobbered on retry"
    );
    drop(retried);

    // A symlink at the pre-migration backup path must be refused fail-closed.
    #[cfg(unix)]
    {
        std::fs::remove_file(&backup_path).unwrap();
        let decoy = dir.path().join("decoy.txt");
        std::fs::write(&decoy, b"decoy").unwrap();
        std::os::unix::fs::symlink(&decoy, &backup_path).unwrap();
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch("PRAGMA user_version = 3;").unwrap();
        }
        assert_eq!(
            ArtifactStore::open(config(dir.path())).unwrap_err().code,
            Code::IoError
        );
        assert_eq!(std::fs::read(&decoy).unwrap(), b"decoy");
        std::fs::remove_file(&backup_path).unwrap();
    }

    // SchemaTooNew must refuse completely untouched without sweeping temps.
    let newer_tmp = root.join(".artifacts.sqlite.99999992.keepme.tmp");
    std::fs::write(&newer_tmp, b"untouched").unwrap();
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("PRAGMA user_version = 99;").unwrap();
    }
    assert_eq!(
        ArtifactStore::open(config(dir.path())).unwrap_err().code,
        Code::SchemaTooNew
    );
    assert!(
        newer_tmp.exists(),
        "SchemaTooNew refusal must leave store folder untouched"
    );
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(
        dir.path(),
        super::sqlite::DB_FILE,
        |dir| {
            drop(open(dir));
        },
    );
}
