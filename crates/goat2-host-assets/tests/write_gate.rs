//! Writes into a thread folder from outside the thread store (asset blobs and assets.json, upload
//! records, parts and blobs) run under the store's write gate (goat2_win_store_write_gate, decision
//! 2): refused like an append when the hot log's identity cannot be read or the volume is
//! unsupported, and never re-entering the store while its thread lock is held.
//!
//! An integration test because this crate's unit tests do not build on Windows (unix-only
//! symlink tests in files/tests.rs).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::attachment_upload::AttachmentUploadRequest;
use goat2_contracts::{EngineConfig, FollowUpMode, ThreadCreated, ThreadId, ThreadKind};
use goat2_host_assets::assets::AssetService;
use goat2_host_assets::assets::uploads::{AttachmentUploads, CreateError};
use goat2_host_store::{LaneAStore, StoreFaults, ThreadStore};
use goat2_host_testkit as _;

fn created(title: &str) -> ThreadCreated {
    let engine: EngineConfig = serde_json::from_value(serde_json::json!({
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "test"},
        "runtimeMode": "full-access",
        "cwd": "/tmp"
    }))
    .unwrap();
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: title.into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine,
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    threads: std::path::PathBuf,
    store: Arc<LaneAStore>,
    assets: Arc<AssetService>,
    uploads: Arc<AttachmentUploads>,
    t: ThreadId,
}

/// Threads t and u; t's append handle closed by u's create, so t's next write opens and checks a
/// new handle.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) =
        LaneAStore::open_with_options(dir.path(), goat2_thread_store_options()).unwrap();
    let store = Arc::new(store);
    let t = ThreadId::from("t");
    store.create(&t, created("t")).unwrap();
    store.create(&ThreadId::from("u"), created("u")).unwrap();
    let threads = dir.path().join("threads");
    let assets = Arc::new(AssetService::new(
        threads.clone(),
        store.clone(),
        Some(dir.path().to_path_buf()),
    ));
    let uploads = Arc::new(AttachmentUploads::new(
        threads.clone(),
        assets.clone(),
        Arc::new(|| 1000),
    ));
    Fixture {
        _dir: dir,
        threads,
        store,
        assets,
        uploads,
        t,
    }
}

fn goat2_thread_store_options() -> goat2_thread_store::StoreOptions {
    goat2_thread_store::StoreOptions {
        max_open_logs: 1,
        ..Default::default()
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn request() -> AttachmentUploadRequest {
    AttachmentUploadRequest::File {
        name: "x.txt".into(),
        mime_type: "text/plain".into(),
        size_bytes: 3,
    }
}

fn png() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&[0u8; 64]);
    bytes
}

/// #45, #46: refused with the log identity unreadable (local NTFS/ReFS included) and on an
/// unsupported volume; nothing appears in the thread folder. At 682014fef59 all three wrote.
#[test]
fn thread_folder_writes_are_refused_by_the_write_gate() {
    for faults in [
        StoreFaults {
            fail_file_id: true,
            ..Default::default()
        },
        StoreFaults {
            fake_unsupported_volume: true,
            ..Default::default()
        },
    ] {
        let fx = fixture();
        let folder = fx.threads.join("t");
        let before = names(&folder);
        fx.store.set_faults(faults);
        assert!(
            fx.assets
                .put_thread_blob(&fx.t, "att1", "image/png", &png())
                .is_err()
        );
        assert!(
            fx.assets
                .put_tool_output_image_blob(&fx.t, "att2", &png())
                .is_err()
        );
        assert_eq!(
            fx.uploads
                .create(Some(&fx.t), "key", request())
                .unwrap_err(),
            CreateError::Storage
        );
        assert_eq!(names(&folder), before, "{faults:?}");
        fx.store.set_faults(StoreFaults::default());
        fx.assets
            .put_thread_blob(&fx.t, "att1", "image/png", &png())
            .unwrap();
        fx.assets
            .put_tool_output_image_blob(&fx.t, "att2", &png())
            .unwrap();
        fx.uploads.create(Some(&fx.t), "key", request()).unwrap();
    }
}

/// Decision 2's lock rule: a gated write never calls back into the store for its thread (that
/// would deadlock on the thread lock). Each wired writer runs on its own thread with a deadline, so
/// a re-entry fails the test instead of hanging it. The upload PUT also covers a nested gated
/// write (publish -> asset index adoption) on one OS thread.
#[test]
fn gated_writes_do_not_reenter_the_store() {
    let fx = fixture();
    let (tx, rx) = std::sync::mpsc::channel();
    let (assets, uploads, t) = (fx.assets.clone(), fx.uploads.clone(), fx.t.clone());
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let blob = assets.put_thread_blob(&t, "att1", "image/png", &png());
        let image = assets.put_tool_output_image_blob(&t, "att2", &png());
        let created = uploads.create(Some(&t), "key", request());
        let put = created.as_ref().ok().map(|url| {
            let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
            runtime.block_on(
                uploads
                    .clone()
                    .put(token, Some(3), axum::body::Body::from("abc")),
            )
        });
        let caller = ThreadId::from("caller");
        let mine = uploads.create_for_caller(&t, &caller, "mine", request());
        let discarded = mine
            .as_ref()
            .ok()
            .map(|url| uploads.discard(&t, &caller, &url.attachment_id));
        let swept = uploads.sweep();
        let _ = tx.send((
            blob.is_ok(),
            image.is_ok(),
            created.is_ok(),
            put.map(|p| p.is_ok()),
            discarded.map(|d| d.is_ok()),
            swept.uploads,
        ));
    });
    let outcome = rx
        .recv_timeout(Duration::from_secs(60))
        .expect("a gated write deadlocked (re-entered the store for its thread)");
    assert_eq!(outcome, (true, true, true, Some(true), Some(true), 0));
}

/// Review R1 P1-2: an upload body streams outside the thread folder, so a thread deleted while a
/// body streams is never written to (at 682014fef59 the part file sat in the thread's uploads
/// folder: the delete could not move the folder on Windows, or the stream kept writing into the
/// trash). Every wait is bounded.
#[test]
fn a_thread_deleted_while_an_upload_streams_is_never_written_to() {
    use axum::body::Bytes;
    let fx = fixture();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let url = fx.uploads.create(Some(&fx.t), "key", request()).unwrap();
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let body = axum::body::Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async {
        rx.recv().await.map(|item| (item, rx))
    }));
    let worker = runtime.spawn(fx.uploads.clone().put(token, Some(3), body));
    runtime
        .block_on(tx.send(Ok(Bytes::from_static(b"a"))))
        .unwrap();
    // The part file exists (outside threads/) once the first chunk is in.
    let parts = fx.threads.parent().unwrap().join("upload-parts");
    let start = std::time::Instant::now();
    while !std::fs::read_dir(&parts)
        .map(|entries| entries.count() > 0)
        .unwrap_or(false)
    {
        assert!(start.elapsed() < Duration::from_secs(10), "no part file");
        std::thread::sleep(Duration::from_millis(5));
    }
    let folder = fx.threads.join("t");
    assert!(
        names(&folder).iter().all(|n| n != "uploads")
            || names(&folder.join("uploads"))
                .iter()
                .all(|n| !n.ends_with(".part")),
        "the body streams into the thread folder"
    );
    fx.store
        .delete(&fx.t)
        .expect("the thread deletes mid-upload");
    runtime
        .block_on(tx.send(Ok(Bytes::from_static(b"bc"))))
        .unwrap();
    drop(tx);
    let published = runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(30), worker).await })
        .expect("the upload finished")
        .unwrap();
    assert!(published.is_err(), "{published:?}");
    assert!(
        !folder.exists(),
        "the deleted thread folder was written again"
    );
    let leftovers: Vec<String> = std::fs::read_dir(&fx.threads)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        leftovers.iter().all(|n| n == "u"),
        "left in threads/: {leftovers:?}"
    );
}

/// Every file and folder under `dir` (relative path -> bytes and modification time).
fn snapshot(dir: &Path) -> std::collections::BTreeMap<String, (Vec<u8>, std::time::SystemTime)> {
    fn walk(
        root: &Path,
        dir: &Path,
        out: &mut std::collections::BTreeMap<String, (Vec<u8>, std::time::SystemTime)>,
    ) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            // Read from the file itself: a listing's times can lag on Windows (NTFS updates the
            // copy in the parent's index lazily).
            let meta = std::fs::metadata(&path).unwrap();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if meta.is_dir() {
                out.insert(format!("{rel}/"), (Vec::new(), meta.modified().unwrap()));
                walk(root, &path, out);
            } else {
                out.insert(
                    rel,
                    // store.lock is locked by the open store (Windows refuses the read): its
                    // time is still compared.
                    (
                        std::fs::read(&path).unwrap_or_default(),
                        meta.modified().unwrap(),
                    ),
                );
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// Review R2 P1-2: an upload is refused before anything is staged when its thread's own write
/// gate refuses (here a supported volume whose hot-log identity cannot be read, the thread's
/// append handle evicted). At a1881959aa6 only the volume was checked, so the body was staged in
/// upload-parts and refused only at publication.
#[test]
fn an_upload_is_refused_before_staging_when_its_threads_gate_refuses() {
    let fx = fixture();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let url = fx.uploads.create(Some(&fx.t), "key", request()).unwrap();
    // u's write evicts t's append handle: t's next check opens and identifies a new one.
    fx.uploads
        .create(Some(&ThreadId::from("u")), "evict", request())
        .unwrap();
    fx.store.set_faults(StoreFaults {
        fail_file_id: true,
        ..Default::default()
    });
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    let put = runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(30),
            fx.uploads
                .clone()
                .put(token, Some(3), axum::body::Body::from("abc")),
        )
        .await
        .expect("the upload answered")
    });
    assert!(put.is_err(), "{put:?}");
    let parts = fx.threads.parent().unwrap().join("upload-parts");
    // Nothing was staged at all: upload-parts was never even made (a staged part is removed when
    // the publication is refused, so an empty folder would not tell).
    assert!(!parts.exists(), "staged although the thread's gate refuses");
}

/// Review R2 P1-1: in a read-only data folder the host's upload maintenance (`uploads.sweep()`,
/// the path the host runs on its timer) and draft uploads change nothing anywhere: no stale part,
/// draft or thread upload is removed or rewritten, no draft is created. The whole data folder
/// (bytes and times, upload-parts and the draft area included) is compared before and after. At
/// a1881959aa6 the sweep removed the stale part and the draft area was written.
#[test]
fn a_read_only_data_folder_is_not_swept_and_takes_no_draft() {
    let dir = tempfile::tempdir().unwrap();
    let t = ThreadId::from("t");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        store.create(&t, created("t")).unwrap();
        let threads = dir.path().join("threads");
        let assets = Arc::new(AssetService::new(
            threads.clone(),
            store.clone(),
            Some(dir.path().to_path_buf()),
        ));
        let uploads = Arc::new(AttachmentUploads::new(threads, assets, Arc::new(now_ms)));
        for (thread, key) in [(Some(&t), "thread"), (None, "draft")] {
            let url = uploads.create(thread, key, request()).unwrap();
            let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
            runtime
                .block_on(
                    uploads
                        .clone()
                        .put(token, Some(3), axum::body::Body::from("abc")),
                )
                .unwrap();
        }
        // A stale part file a crash left behind.
        let parts = dir.path().join("upload-parts");
        let _ = std::fs::create_dir(&parts);
        let stale = parts.join("att_stale.0000000000000000.part");
        std::fs::write(&stale, b"ab").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(3 * 3600))
            .unwrap();
    }
    let (store, _) = LaneAStore::open_with_options(
        dir.path(),
        goat2_thread_store::StoreOptions {
            faults: StoreFaults {
                fake_unsupported_volume: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    let store = Arc::new(store);
    let threads = dir.path().join("threads");
    let assets = Arc::new(AssetService::new(
        threads.clone(),
        store,
        Some(dir.path().to_path_buf()),
    ));
    // Far past every upload's age limit.
    let later: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| now_ms() + 30 * 24 * 3600 * 1000);
    let uploads = Arc::new(AttachmentUploads::new(threads, assets, later));
    std::thread::sleep(Duration::from_millis(20));
    let before = snapshot(dir.path());
    let _ = uploads.sweep();
    let changed = |after: &std::collections::BTreeMap<String, (Vec<u8>, std::time::SystemTime)>| {
        before
            .keys()
            .chain(after.keys())
            .filter(|k| before.get(*k) != after.get(*k))
            .cloned()
            .collect::<Vec<String>>()
    };
    let swept = changed(&snapshot(dir.path()));
    assert!(
        swept.is_empty(),
        "the sweep changed the read-only data folder: {swept:?}"
    );
    let draft = uploads.create(None, "draft-2", request());
    let drafted = changed(&snapshot(dir.path()));
    assert!(
        draft.is_err() && drafted.is_empty(),
        "a draft was written in the read-only data folder: {draft:?} {drafted:?}"
    );
}

/// Review R2 delta P2: the draft sentinel id passed explicitly (`create(Some(".draft"))`,
/// `create_for_caller(".draft", ..)`) takes the data folder's refusal like `create(None)`: in a
/// read-only data folder no draft record is written. Before, only `None` was checked.
#[test]
fn an_explicit_draft_id_takes_the_read_only_refusal() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let threads = dir.path().join("threads");
        let assets = Arc::new(AssetService::new(
            threads.clone(),
            store,
            Some(dir.path().to_path_buf()),
        ));
        let uploads = AttachmentUploads::new(threads, assets, Arc::new(now_ms));
        // The draft area exists (a draft was made while the folder was writable).
        uploads.create(None, "first", request()).unwrap();
    }
    let (store, _) = LaneAStore::open_with_options(
        dir.path(),
        goat2_thread_store::StoreOptions {
            faults: StoreFaults {
                fake_unsupported_volume: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    let threads = dir.path().join("threads");
    let assets = Arc::new(AssetService::new(
        threads.clone(),
        Arc::new(store),
        Some(dir.path().to_path_buf()),
    ));
    let uploads = AttachmentUploads::new(threads, assets, Arc::new(now_ms));
    std::thread::sleep(Duration::from_millis(20));
    let before = snapshot(dir.path());
    let sentinel = ThreadId::from(".draft");
    let direct = uploads.create(Some(&sentinel), "second", request());
    let as_caller =
        uploads.create_for_caller(&sentinel, &ThreadId::from("caller"), "third", request());
    let after = snapshot(dir.path());
    let changed: Vec<&String> = before
        .keys()
        .chain(after.keys())
        .filter(|k| before.get(*k) != after.get(*k))
        .collect();
    assert!(
        direct.is_err() && as_caller.is_err() && changed.is_empty(),
        "a draft was written through the explicit sentinel: {direct:?} {as_caller:?} {changed:?}"
    );
}
