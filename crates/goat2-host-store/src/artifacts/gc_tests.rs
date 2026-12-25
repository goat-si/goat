//! P1-C blob GC (`docs/design/artifacts-p1c.md` section 6): a blob no version names stays on disk
//! for the grace, then goes; pinned and held versions keep theirs across GC and restart; GC trusts
//! the version rows, not only the counter.

use goat2_contracts::ArtifactErrorCode as Code;

use super::tests::{assert_exact, blob_files, config, create_req, exec, replace};
use super::*;

const HOUR: u64 = 60 * 60 * 1000;
const T0: u64 = 1_000_000;

/// A store with the real one-hour grace, one rolling version (so every update prunes the version
/// before it) and a clock the test sets.
fn open_gc(dir: &Path, now: &Arc<AtomicU64>) -> ArtifactStore {
    let mut cfg = config(dir);
    cfg.limits.blob_gc_grace_ms = ARTIFACT_BLOB_GC_GRACE_MS;
    cfg.limits.max_rolling_versions = 1;
    let clock = now.clone();
    cfg.clock = Arc::new(move || clock.load(Ordering::SeqCst));
    ArtifactStore::open(cfg).expect("open").0
}

fn has_blob(store: &ArtifactStore, text: &str) -> bool {
    let sha = sha256_hex(text.as_bytes());
    blob_files(store.root())
        .iter()
        .any(|(name, _)| name == &sha)
}

fn blob_row_count(store: &ArtifactStore) -> i64 {
    store
        .reader()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM blobs", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn the_grace_is_one_hour() {
    assert_eq!(ArtifactLimits::default().blob_gc_grace_ms, HOUR);
}

#[test]
fn an_unreferenced_blob_stays_for_the_grace_then_goes() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(T0));
    let store = open_gc(dir.path(), &now);
    let a = store
        .create(create_req("a", "first text"))
        .unwrap()
        .artifact;
    // v1 is pruned by v2: its blob has no version any more.
    store
        .update(replace(&a.artifact_id, 1, "second text"))
        .unwrap();
    assert!(
        has_blob(&store, "first text"),
        "inside the grace the file stays"
    );
    let committed = store.usage().unwrap().committed_bytes;
    assert_exact(&store);

    now.store(T0 + HOUR - 1, Ordering::SeqCst);
    store.maintain();
    assert!(
        has_blob(&store, "first text"),
        "one ms before the grace ends"
    );
    assert_eq!(
        store.usage().unwrap().committed_bytes,
        committed,
        "still counted"
    );

    now.store(T0 + HOUR, Ordering::SeqCst);
    store.maintain();
    assert!(
        !has_blob(&store, "first text"),
        "past the grace GC unlinks it"
    );
    assert!(has_blob(&store, "second text"));
    assert_eq!(blob_row_count(&store), 1);
    assert_exact(&store);
}

#[test]
fn a_blob_inside_its_grace_is_a_dedup_target_and_comes_back_to_life() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(T0));
    let store = open_gc(dir.path(), &now);
    let a = store
        .create(create_req("a", "shared text"))
        .unwrap()
        .artifact;
    store
        .update(replace(&a.artifact_id, 1, "other text"))
        .unwrap();
    now.store(T0 + HOUR / 2, Ordering::SeqCst);
    // The same text again, inside the grace: it reuses the blob and ends its grace.
    let b = store
        .create(create_req("b", "shared text"))
        .unwrap()
        .artifact;
    now.store(T0 + 3 * HOUR, Ordering::SeqCst);
    store.maintain();
    assert!(has_blob(&store, "shared text"));
    assert_eq!(
        store.read(&b.artifact_id, None).unwrap().text,
        "shared text"
    );
    let stamp: Option<i64> = store
        .reader()
        .unwrap()
        .query_row(
            "SELECT unreferenced_at_ms FROM blobs WHERE blob_sha256 = ?1",
            params![sha256_hex(b"shared text")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stamp, None);
    assert_exact(&store);
}

#[test]
fn pinned_and_held_blobs_survive_gc_and_restart_while_pruned_ones_keep_their_grace() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(T0));
    let a_id = {
        let store = open_gc(dir.path(), &now);
        let a = store
            .create(create_req("a", "pinned text"))
            .unwrap()
            .artifact;
        store.pin_version(&a.artifact_id, 1).unwrap();
        store
            .update(replace(&a.artifact_id, 1, "held text"))
            .unwrap();
        // A share or offline snapshot holds v2 (P2/P4 set holds; the store has no setter yet).
        exec(
            &store,
            "UPDATE artifact_versions SET hold_count = 1 WHERE version = 2",
        );
        store
            .update(replace(&a.artifact_id, 2, "pruned text"))
            .unwrap();
        store
            .update(replace(&a.artifact_id, 3, "latest text"))
            .unwrap();
        // v3 was rolling and is pruned by v4; v1 (pinned) and v2 (held) are not.
        let versions: Vec<u32> = store
            .versions(&a.artifact_id)
            .unwrap()
            .iter()
            .map(|v| v.version)
            .collect();
        assert_eq!(versions, vec![1, 2, 4]);
        a.artifact_id
    };

    // Restart inside the grace: the stamp is durable, so the pruned blob stays.
    now.store(T0 + HOUR / 2, Ordering::SeqCst);
    let store = open_gc(dir.path(), &now);
    store.maintain();
    assert!(has_blob(&store, "pruned text"));
    drop(store);

    // Restart past the grace: the pruned blob goes, pinned and held ones stay readable.
    now.store(T0 + 5 * HOUR, Ordering::SeqCst);
    let store = open_gc(dir.path(), &now);
    store.maintain();
    assert!(!has_blob(&store, "pruned text"));
    for (version, text) in [(1, "pinned text"), (2, "held text"), (4, "latest text")] {
        assert!(has_blob(&store, text), "{text}");
        assert_eq!(store.read(&a_id, Some(version)).unwrap().text, text);
    }
    assert_exact(&store);
}

#[test]
fn deleted_artifact_blobs_wait_out_the_grace_too() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(T0));
    let store = open_gc(dir.path(), &now);
    let a = store
        .create(create_req("a", "doomed text"))
        .unwrap()
        .artifact;
    store
        .delete(&DeleteArtifact {
            request: None,
            artifact_id: a.artifact_id.clone(),
            expected_version: Some(1),
        })
        .unwrap();
    assert_eq!(
        store.read(&a.artifact_id, None).unwrap_err().code,
        Code::NotFound
    );
    assert!(has_blob(&store, "doomed text"));
    now.store(T0 + HOUR, Ordering::SeqCst);
    store.maintain();
    assert!(!has_blob(&store, "doomed text"));
    assert_exact(&store);
}

#[test]
fn gc_trusts_the_version_rows_over_a_counter_that_says_zero() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(T0));
    let store = open_gc(dir.path(), &now);
    let a = store.create(create_req("a", "kept text")).unwrap().artifact;
    // A wrong counter with an old stamp (recovery repairs it at the next open).
    exec(
        &store,
        "UPDATE blobs SET ref_count = 0, unreferenced_at_ms = 1",
    );
    now.store(T0 + 10 * HOUR, Ordering::SeqCst);
    store.maintain();
    assert!(has_blob(&store, "kept text"));
    assert_eq!(store.read(&a.artifact_id, None).unwrap().text, "kept text");
}

#[test]
fn a_schema_2_store_upgrades_and_its_unreferenced_blobs_start_the_grace_at_open() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(T0));
    {
        let store = open_gc(dir.path(), &now);
        let a = store.create(create_req("a", "old text")).unwrap().artifact;
        store
            .update(replace(&a.artifact_id, 1, "new text"))
            .unwrap();
        // Back to schema 2: no stamp column, a zero row left by a P1-B build that died before GC.
        schema_v5::undo(&store.writer());
        exec(
            &store,
            "ALTER TABLE artifacts DROP COLUMN starred; ALTER TABLE blobs DROP COLUMN unreferenced_at_ms; PRAGMA user_version = 2;",
        );
    }
    now.store(T0 + 2 * HOUR, Ordering::SeqCst);
    let store = open_gc(dir.path(), &now);
    let version: i64 = store
        .reader()
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, i64::from(ARTIFACT_SCHEMA_VERSION));
    // The grace starts at the upgrade, not at the unknown time the version was pruned.
    store.maintain();
    assert!(has_blob(&store, "old text"));
    now.store(T0 + 3 * HOUR, Ordering::SeqCst);
    store.maintain();
    assert!(!has_blob(&store, "old text"));
    assert_exact(&store);
}
