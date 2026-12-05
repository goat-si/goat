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

fn created(title: &str) -> ThreadCreated {
    let engine: EngineConfig = serde_json::from_value(serde_json::json!({
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "test"},
        "runtimeMode": "full-access",
        "cwd": "/tmp"
    }))
    .unwrap();
    ThreadCreated {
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
