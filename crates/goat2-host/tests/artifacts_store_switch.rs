//! GOAT Artifacts P1-A: the `artifacts_store_enabled` switch on the live host (AGENTS.md: every
//! capability flag has a host-handler test). Off: the host never creates or opens
//! `<dataDir>/artifacts`. On: the host opens the store at open, runs its recovery, and detaches
//! artifacts from a thread deleted for good while a soft-deleted thread keeps its links. A store
//! that cannot open leaves the host running without it.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{ArtifactKind, ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_store::artifacts::{ARTIFACTS_DIR, CreateArtifact};

async fn open_at(path: &Path, artifacts: Option<bool>, soft_delete: Option<bool>) -> Host {
    let mut opts = HostOptions::new(path.to_path_buf(), 1, "ui-token".into(), "/tmp".into());
    opts.artifacts_store_enabled = artifacts;
    opts.soft_delete_receipts = soft_delete;
    let (store, _) = LaneAStore::open(path).unwrap();
    let stall = StallRecorder::open(path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: true,
        turn_ms: 10,
        ..FakeScript::default()
    });
    let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
    host.start(&[]).await.unwrap();
    host
}

async fn start_thread(host: &Host, key: &str) -> ThreadId {
    host.command(ClientFrame::StartThread {
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: format!("start-{key}"),
        client_request_id: format!("start-{key}"),
        kind: ThreadKind::User,
        title: Some("Artifacts".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

async fn delete_thread(host: &Host, id: &ThreadId, key: &str) {
    host.command(ClientFrame::DeleteThread {
        req_id: format!("delete-{key}"),
        client_request_id: format!("delete-{key}"),
        thread_id: id.clone(),
        machine: None,
    })
    .await
    .unwrap();
}

fn artifact_for(thread: &ThreadId) -> CreateArtifact {
    CreateArtifact {
        request: None,
        title: "Chart".into(),
        kind: ArtifactKind::ChartJson,
        project_id: None,
        thread_id: Some(thread.clone()),
        origin: Default::default(),
        capabilities: Default::default(),
        text: "{\"type\":\"bar\"}".into(),
    }
}

#[tokio::test]
async fn switch_off_creates_and_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_at(dir.path(), Some(false), None).await;
    assert!(host.artifact_store().is_none());
    assert!(!dir.path().join(ARTIFACTS_DIR).exists());
    assert_eq!(host.detach_gone_artifact_threads(), 0);
    host.shutdown().await;
}

#[tokio::test]
async fn switch_on_opens_the_store_with_recovery_and_keeps_data_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    // A writer that died left a tmp file: the host's open runs recovery and removes it.
    let stale = dir.path().join(ARTIFACTS_DIR).join("blobs").join("tmp");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("dead.tmp"), b"half").unwrap();

    let host = open_at(dir.path(), Some(true), None).await;
    let store = host.artifact_store().expect("store opened").clone();
    assert!(
        !stale.join("dead.tmp").exists(),
        "recovery ran at host open"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let db = dir.path().join(ARTIFACTS_DIR).join("artifacts.sqlite");
        assert_eq!(
            std::fs::metadata(db).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let created = store.create(artifact_for(&ThreadId::new("thr_x"))).unwrap();
    let id = created.artifact.artifact_id;
    drop(store);
    host.shutdown().await;
    drop(host);

    // Turned off, the data stays on disk untouched; turned on again, it is there.
    let off = open_at(dir.path(), Some(false), None).await;
    assert!(off.artifact_store().is_none());
    off.shutdown().await;
    drop(off);
    let on = open_at(dir.path(), Some(true), None).await;
    let text = on.artifact_store().unwrap().read(&id, None).unwrap().text;
    assert_eq!(text, "{\"type\":\"bar\"}");
    on.shutdown().await;
}

#[tokio::test]
async fn a_store_that_cannot_open_leaves_the_host_running_without_it() {
    let dir = tempfile::tempdir().unwrap();
    // The artifacts path is a file, not a directory.
    std::fs::write(dir.path().join(ARTIFACTS_DIR), b"not a dir").unwrap();
    let host = open_at(dir.path(), Some(true), None).await;
    assert!(host.artifact_store().is_none());
    let thread = start_thread(&host, "still-works").await;
    assert!(host.store().card(&thread).is_some());
    host.shutdown().await;
}

#[tokio::test]
async fn deleting_a_thread_for_good_detaches_its_artifacts_and_a_soft_delete_keeps_them_linked() {
    // Permanent delete (soft-delete receipts off).
    let dir = tempfile::tempdir().unwrap();
    let host = open_at(dir.path(), Some(true), Some(false)).await;
    let thread = start_thread(&host, "hard").await;
    let store = host.artifact_store().unwrap().clone();
    let id = store
        .create(artifact_for(&thread))
        .unwrap()
        .artifact
        .artifact_id;
    delete_thread(&host, &thread, "hard").await;
    let record = store.get(&id).unwrap();
    assert_eq!(record.thread_id, None, "detached");
    assert_eq!(
        store.read(&id, None).unwrap().version.version,
        1,
        "the artifact stays"
    );
    drop(store);
    host.shutdown().await;

    // Soft delete (7-day receipt): the link stays so a restore finds it.
    let dir = tempfile::tempdir().unwrap();
    let host = open_at(dir.path(), Some(true), Some(true)).await;
    let thread = start_thread(&host, "soft").await;
    let store = host.artifact_store().unwrap().clone();
    let id = store
        .create(artifact_for(&thread))
        .unwrap()
        .artifact
        .artifact_id;
    delete_thread(&host, &thread, "soft").await;
    assert_eq!(host.detach_gone_artifact_threads(), 0);
    assert_eq!(store.get(&id).unwrap().thread_id, Some(thread.clone()));
    // An artifact whose thread never existed here (and has no receipt) is detached by the sweep.
    let orphan = store
        .create(artifact_for(&ThreadId::new("thr_gone")))
        .unwrap()
        .artifact
        .artifact_id;
    assert_eq!(host.detach_gone_artifact_threads(), 1);
    assert_eq!(store.get(&orphan).unwrap().thread_id, None);
    assert_eq!(store.get(&id).unwrap().thread_id, Some(thread));
    drop(store);
    host.shutdown().await;
}
