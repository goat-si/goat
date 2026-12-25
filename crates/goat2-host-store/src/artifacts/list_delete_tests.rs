//! P1-B store additions (`docs/design/artifacts-p1b.md`): `list`, `delete`, the artifact origin
//! and the schema 1 -> 2 migration.

use goat2_contracts::{ArtifactErrorCode as Code, ArtifactKind, ArtifactOrigin, ThreadId};

use super::tests::{assert_exact, blob_files, config, create_req, exec, key, open, replace};
use super::*;

/// A store whose clock the test sets.
fn open_with_clock(dir: &Path) -> (ArtifactStore, Arc<AtomicU64>) {
    let now = Arc::new(AtomicU64::new(1_000));
    let mut cfg = config(dir);
    let clock = now.clone();
    cfg.clock = Arc::new(move || clock.load(Ordering::SeqCst));
    (ArtifactStore::open(cfg).unwrap().0, now)
}

fn ids(page: &ArtifactPage) -> Vec<ArtifactId> {
    page.artifacts
        .iter()
        .map(|a| a.artifact_id.clone())
        .collect()
}

#[test]
fn list_pages_newest_first_with_filters_and_a_stable_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let (store, now) = open_with_clock(dir.path());
    let mut made = Vec::new();
    // Two share a timestamp: the id breaks the tie.
    for (ms, thread, kind) in [
        (1_000, "thr_a", ArtifactKind::Html),
        (2_000, "thr_b", ArtifactKind::Markdown),
        (2_000, "thr_a", ArtifactKind::Html),
        (3_000, "thr_a", ArtifactKind::Svg),
        (4_000, "thr_b", ArtifactKind::Html),
    ] {
        now.store(ms, Ordering::SeqCst);
        let mut req = create_req("t", &format!("{ms}{thread}"));
        req.thread_id = Some(ThreadId::new(thread));
        req.kind = kind;
        made.push(store.create(req).unwrap().artifact);
    }
    let mut expected = made.clone();
    expected
        .sort_by(|a, b| (b.created_at_ms, &b.artifact_id).cmp(&(a.created_at_ms, &a.artifact_id)));
    let expected: Vec<ArtifactId> = expected.into_iter().map(|a| a.artifact_id).collect();

    let all = store.list(&ListArtifacts::default()).unwrap();
    assert_eq!(ids(&all), expected);
    assert_eq!(all.next_cursor, None);

    // Pages of 2 walk the same order without repeats or gaps, also after a newer artifact lands.
    let mut walked = Vec::new();
    let mut cursor = None;
    loop {
        let page = store
            .list(&ListArtifacts {
                limit: Some(2),
                cursor: cursor.clone(),
                ..Default::default()
            })
            .unwrap();
        assert!(page.artifacts.len() <= 2);
        walked.extend(ids(&page));
        if walked.len() == 2 {
            now.store(9_000, Ordering::SeqCst);
            store.create(create_req("newer", "newer")).unwrap();
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(walked, expected);

    let thread_a = store
        .list(&ListArtifacts {
            thread_id: Some(ThreadId::new("thr_a")),
            kind: Some(ArtifactKind::Html),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(thread_a.artifacts.len(), 2);
    assert!(
        thread_a
            .artifacts
            .iter()
            .all(|a| a.kind == ArtifactKind::Html && a.thread_id == Some(ThreadId::new("thr_a")))
    );

    for bad in [
        ListArtifacts {
            limit: Some(0),
            ..Default::default()
        },
        ListArtifacts {
            limit: Some(LIST_MAX_LIMIT + 1),
            ..Default::default()
        },
        ListArtifacts {
            cursor: Some("c1.1000.art_nothex".into()),
            ..Default::default()
        },
        ListArtifacts {
            cursor: Some(format!("c1.+1.art_{}", "a".repeat(32))),
            ..Default::default()
        },
        ListArtifacts {
            kind: Some(ArtifactKind::Unknown("react".into())),
            ..Default::default()
        },
    ] {
        assert_eq!(store.list(&bad).unwrap_err().code, Code::InvalidRequest);
    }
}

#[test]
fn delete_removes_every_version_and_frees_only_unshared_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let a = store.create(create_req("a", "shared")).unwrap().artifact;
    let b = store.create(create_req("b", "shared")).unwrap().artifact;
    store.update(replace(&a.artifact_id, 1, "a only")).unwrap();
    store.pin_version(&a.artifact_id, 1).unwrap();
    assert_eq!(blob_files(store.root()).len(), 2);

    let deleted = store
        .delete(&DeleteArtifact {
            request: None,
            artifact_id: a.artifact_id.clone(),
            expected_version: Some(2),
        })
        .unwrap();
    assert_eq!(deleted.artifact.latest_version, 2);
    assert!(!deleted.replayed);
    assert_eq!(store.get(&a.artifact_id).unwrap_err().code, Code::NotFound);
    assert_eq!(
        store.read(&a.artifact_id, Some(1)).unwrap_err().code,
        Code::NotFound
    );
    // "shared" stays for b; "a only" is gone with its row.
    assert_eq!(store.read(&b.artifact_id, None).unwrap().text, "shared");
    assert_eq!(blob_files(store.root()).len(), 1);
    assert_eq!(store.usage().unwrap().artifacts, 1);
    assert_exact(&store);
    let again = DeleteArtifact {
        request: None,
        artifact_id: a.artifact_id,
        expected_version: None,
    };
    assert_eq!(store.delete(&again).unwrap_err().code, Code::NotFound);

    // The last reference goes too, and the store is empty and exact.
    store
        .delete(&DeleteArtifact {
            request: None,
            artifact_id: b.artifact_id,
            expected_version: None,
        })
        .unwrap();
    assert!(blob_files(store.root()).is_empty());
    assert_eq!(store.usage().unwrap().stored_bytes, 0);
    assert_exact(&store);
}

#[test]
fn delete_checks_the_expected_version_and_holds() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let a = store.create(create_req("a", "one")).unwrap().artifact;
    store.update(replace(&a.artifact_id, 1, "two")).unwrap();
    let stale = DeleteArtifact {
        request: None,
        artifact_id: a.artifact_id.clone(),
        expected_version: Some(1),
    };
    assert_eq!(
        store.delete(&stale).unwrap_err().code,
        Code::VersionConflict
    );
    for bad in [
        DeleteArtifact {
            request: None,
            artifact_id: a.artifact_id.clone(),
            expected_version: Some(0),
        },
        DeleteArtifact {
            request: None,
            artifact_id: ArtifactId::new("art_1"),
            expected_version: None,
        },
    ] {
        assert_eq!(store.delete(&bad).unwrap_err().code, Code::InvalidRequest);
    }
    exec(
        &store,
        "UPDATE artifact_versions SET hold_count = 1 WHERE version = 1",
    );
    let held = DeleteArtifact {
        request: None,
        artifact_id: a.artifact_id.clone(),
        expected_version: None,
    };
    assert_eq!(store.delete(&held).unwrap_err().code, Code::InvalidRequest);
    // Nothing changed.
    assert_eq!(store.versions(&a.artifact_id).unwrap().len(), 2);
    exec(&store, "UPDATE artifact_versions SET hold_count = 0");
    store.delete(&held).unwrap();
    assert_exact(&store);
}

#[test]
fn origin_is_stored_and_a_local_create_keeps_the_p1a_request_hash() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let mut imported = create_req("file", "text");
    imported.origin = ArtifactOrigin::Imported;
    imported.request = key("k1");
    let made = store.create(imported.clone()).unwrap().artifact;
    assert_eq!(made.origin, ArtifactOrigin::Imported);
    assert_eq!(
        store.get(&made.artifact_id).unwrap().origin,
        ArtifactOrigin::Imported
    );
    assert_eq!(
        store.list(&ListArtifacts::default()).unwrap().artifacts[0].origin,
        ArtifactOrigin::Imported
    );
    // Same key, other origin: a different request.
    let mut local = imported.clone();
    local.origin = ArtifactOrigin::Local;
    assert_eq!(
        store.create(local.clone()).unwrap_err().code,
        Code::IdempotencyConflict
    );
    assert!(store.create(imported).unwrap().replayed);
    // A local create hashes exactly as P1-A did, so keys recorded before the upgrade replay.
    let p1a = payload_hash(&serde_json::json!([
        "create",
        "file",
        "html",
        None::<String>,
        None::<String>,
        sha256_hex(b"text"),
    ]));
    assert_eq!(create_payload(&local, "file"), p1a);
    let mut unknown = create_req("t", "x");
    unknown.origin = ArtifactOrigin::Unknown("pasted".into());
    assert_eq!(
        store.create(unknown).unwrap_err().code,
        Code::InvalidRequest
    );
}

#[test]
fn a_schema_1_database_migrates_with_every_artifact_local() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let id = store
        .create(create_req("old", "x"))
        .unwrap()
        .artifact
        .artifact_id;
    // Back to the P1-A schema, as a P1-A build left it (also without the P1-C column).
    schema_v5::undo(&store.writer());
    exec(
        &store,
        "ALTER TABLE artifacts DROP COLUMN starred; ALTER TABLE artifacts DROP COLUMN origin; ALTER TABLE blobs DROP COLUMN unreferenced_at_ms; PRAGMA user_version = 1;",
    );
    drop(store);
    let store = open(dir.path());
    assert_eq!(
        sqlite::user_version(&store.writer()).unwrap(),
        ARTIFACT_SCHEMA_VERSION
    );
    assert_eq!(store.get(&id).unwrap().origin, ArtifactOrigin::Local);
    assert_eq!(store.read(&id, None).unwrap().text, "x");
}

#[test]
fn a_keyed_delete_replays_after_the_artifact_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let a = store.create(create_req("a", "one")).unwrap().artifact;
    let keyed = DeleteArtifact {
        request: key("same-id"),
        artifact_id: a.artifact_id.clone(),
        expected_version: Some(1),
    };
    let first = store.delete(&keyed).unwrap();
    assert!(!first.replayed);
    // The answer was lost; the retry finds the artifact gone and still gets the first answer.
    let retry = store.delete(&keyed).unwrap();
    assert!(retry.replayed);
    assert_eq!(retry.artifact, first.artifact);
    // The same key with another payload is a different request.
    let other = DeleteArtifact {
        expected_version: None,
        ..keyed.clone()
    };
    assert_eq!(
        store.delete(&other).unwrap_err().code,
        Code::IdempotencyConflict
    );
    // Keys are per operation: a create may use the same client request id.
    let mut create = create_req("b", "two");
    create.request = key("same-id");
    assert!(!store.create(create).unwrap().replayed);
    // A failed delete records nothing, so its key can be retried.
    let missing = DeleteArtifact {
        request: key("missing"),
        artifact_id: a.artifact_id,
        expected_version: None,
    };
    assert_eq!(store.delete(&missing).unwrap_err().code, Code::NotFound);
    assert_eq!(store.delete(&missing).unwrap_err().code, Code::NotFound);
    assert_exact(&store);
}

#[test]
fn a_promote_replays_by_its_arguments_never_by_the_file_text() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let k = key("p-1").unwrap();
    assert_eq!(store.promote_replay(&k, "args-1").unwrap(), None);
    let mut req = create_req("report.html", "<p>v1</p>");
    req.request = Some(k.clone());
    req.origin = ArtifactOrigin::Imported;
    let first = store.create_promoted(req.clone(), "args-1").unwrap();
    assert!(!first.replayed);
    // The answer was lost: the lookup before the file is read replays it.
    let replay = store.promote_replay(&k, "args-1").unwrap().unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.artifact.artifact_id, first.artifact.artifact_id);
    // The file changed before a racing duplicate committed: it replays, it never writes again.
    let mut changed = req.clone();
    changed.text = "<p>v2</p>".into();
    let raced = store.create_promoted(changed, "args-1").unwrap();
    assert!(raced.replayed);
    assert_eq!(raced.artifact.artifact_id, first.artifact.artifact_id);
    // The same key with other arguments (another path) is a different request.
    assert_eq!(
        store.promote_replay(&k, "args-2").unwrap_err().code,
        Code::IdempotencyConflict
    );
    assert_eq!(
        store
            .create_promoted(req.clone(), "args-2")
            .unwrap_err()
            .code,
        Code::IdempotencyConflict
    );
    // A create may reuse the client request id: it is another operation.
    assert!(!store.create(req.clone()).unwrap().replayed);
    // A promote always has a key.
    let mut unkeyed = req;
    unkeyed.request = None;
    assert_eq!(
        store.create_promoted(unkeyed, "args-3").unwrap_err().code,
        Code::InvalidRequest
    );
    assert_eq!(store.usage().unwrap().artifacts, 2);
    assert_exact(&store);
}

/// P1-C review r1 P1: a storage write in flight when the artifact is deleted either finishes before
/// the delete removes the file, or is refused; it never recreates the file afterwards.
#[test]
fn a_delete_waits_for_an_in_flight_storage_write_and_leaves_no_file() {
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let mut req = create_req("kv", "<p>x</p>");
    req.capabilities.storage = true;
    let written = store.create(req).unwrap();
    let id = written.artifact.artifact_id.clone();
    let version_id = written.version.version_id.clone();
    let file = store
        .root()
        .join(kv::KV_DIR)
        .join(format!("{}.sqlite", id.as_str()));

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let writer = {
        let store = store.clone();
        let id = id.clone();
        let version_id = version_id.clone();
        std::thread::spawn(move || {
            store
                .with_kv(
                    &id,
                    &version_id,
                    || true,
                    |kv, _| {
                        entered_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        kv.set(&id, "k", "v")
                    },
                )
                .unwrap()
                .unwrap();
        })
    };
    entered_rx.recv().unwrap();
    let deleted = Arc::new(AtomicBool::new(false));
    let deleter = {
        let store = store.clone();
        let id = id.clone();
        let deleted = deleted.clone();
        std::thread::spawn(move || {
            store
                .delete(&DeleteArtifact {
                    request: None,
                    artifact_id: id,
                    expected_version: None,
                })
                .unwrap();
            deleted.store(true, Ordering::SeqCst);
        })
    };
    // The delete is queued on the gate (proved, not assumed) and cannot finish while the write
    // holds it.
    let queued = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while store.inner.kv_gate_waiters.load(Ordering::SeqCst) == 0 {
        assert!(
            std::time::Instant::now() < queued,
            "the delete never asked for the gate"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(
        !deleted.load(Ordering::SeqCst),
        "the delete waited for the write"
    );
    release_tx.send(()).unwrap();
    writer.join().unwrap();
    deleter.join().unwrap();
    assert!(!file.exists(), "the delete removed the file the write made");
    // A later call is refused before it touches anything.
    assert_eq!(
        store
            .with_kv(&id, &version_id, || true, |kv, _| kv.set(&id, "k", "v"))
            .unwrap_err(),
        KvRefusal::NotFound
    );
    assert!(!file.exists());
}

/// P1-C review r2: an update that prunes the version a frame shows waits for that frame's storage
/// call in flight; after it, the frame's calls are stale.
#[test]
fn an_update_that_prunes_a_frame_s_version_waits_for_its_storage_call() {
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.limits.max_rolling_versions = 1;
    let store = ArtifactStore::open(cfg).unwrap().0;
    let mut req = create_req("kv", "<p>v1</p>");
    req.capabilities.storage = true;
    let written = store.create(req).unwrap();
    let id = written.artifact.artifact_id.clone();
    let v1 = written.version.version_id.clone();

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let writer = {
        let store = store.clone();
        let id = id.clone();
        let v1 = v1.clone();
        std::thread::spawn(move || {
            store
                .with_kv(
                    &id,
                    &v1,
                    || true,
                    |kv, _| {
                        entered_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        kv.set(&id, "k", "v")
                    },
                )
                .unwrap()
                .unwrap();
        })
    };
    entered_rx.recv().unwrap();
    let updated = Arc::new(AtomicBool::new(false));
    let updater = {
        let store = store.clone();
        let id = id.clone();
        let updated = updated.clone();
        std::thread::spawn(move || {
            store.update(replace(&id, 1, "<p>v2</p>")).unwrap();
            updated.store(true, Ordering::SeqCst);
        })
    };
    // The update cannot commit (and prune v1) while v1's storage call runs. A negative check:
    // under any load a correct gate keeps it false.
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!updated.load(Ordering::SeqCst));
    release_tx.send(()).unwrap();
    writer.join().unwrap();
    updater.join().unwrap();
    assert!(updated.load(Ordering::SeqCst));
    assert_eq!(
        store
            .with_kv(&id, &v1, || true, |kv, _| kv.set(&id, "k", "w"))
            .unwrap_err(),
        KvRefusal::Stale
    );
    assert_eq!(store.kv().get(&id, "k").unwrap().as_deref(), Some("v"));
}
