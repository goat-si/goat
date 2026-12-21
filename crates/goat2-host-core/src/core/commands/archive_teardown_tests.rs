//! Host-level tests for reversible 60 s archive teardown grace wiring across `archive_thread`
//! and `apply_outside_client_organize` (`peer_exec`).

use std::sync::Arc;

use goat2_contracts::{
    ClientFrame, ModelSelection, RuntimeMode, ThreadId, ThreadKind, ThreadOrganizeInput,
};
use goat2_host_kit::archive_teardown::DEFAULT_ARCHIVE_TEARDOWN_GRACE;

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

async fn start_user_thread(host: &Host, key: &str) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: format!("r-{key}"),
        client_request_id: key.to_owned(),
        kind: ThreadKind::User,
        title: Some(key.to_owned()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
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
    .expect("start_thread")
    .thread_id
    .expect("thread_id")
}

#[tokio::test]
async fn archive_schedules_60s_grace_and_unarchive_cancels_pending_teardown() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (store, _) = LaneAStore::open(dir.path()).expect("open store");
    let opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    assert_eq!(opts.archive_teardown_grace, DEFAULT_ARCHIVE_TEARDOWN_GRACE);

    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).expect("stall"),
    )
    .expect("open host");
    host.start(&[]).await.expect("start host");

    let tid = start_user_thread(&host, "grace-undo").await;
    let sched = host.inner.files.archive_teardown();
    assert!(!sched.is_pending(tid.as_str()));

    // Archiving schedules pending teardown under the 60 s grace window.
    host.command(ClientFrame::ArchiveThread {
        req_id: "r-arch-1".into(),
        client_request_id: "c-arch-1".into(),
        thread_id: tid.clone(),
        archived: true,
        machine: None,
    })
    .await
    .expect("archive");
    assert!(sched.is_pending(tid.as_str()));
    let due_before = sched.pending_due_at(tid.as_str()).expect("pending due");

    // Repeated archive is deduplicated without changing the pending deadline.
    host.command(ClientFrame::ArchiveThread {
        req_id: "r-arch-2".into(),
        client_request_id: "c-arch-2".into(),
        thread_id: tid.clone(),
        archived: true,
        machine: None,
    })
    .await
    .expect("repeat archive");
    assert_eq!(sched.pending_due_at(tid.as_str()), Some(due_before));

    // Unarchiving cancels the pending teardown cleanly (reverse state).
    host.command(ClientFrame::ArchiveThread {
        req_id: "r-unarch".into(),
        client_request_id: "c-unarch".into(),
        thread_id: tid.clone(),
        archived: false,
        machine: None,
    })
    .await
    .expect("unarchive");
    assert!(!sched.is_pending(tid.as_str()));

    // Outside-client / peer organize archive + unarchive also uses the same reversible scheduler.
    let res = host.apply_outside_client_organize(
        &tid,
        ThreadOrganizeInput::Archive {
            thread_id: Some(tid.clone()),
            client_request_id: None,
            host: None,
        },
        &RuntimeMode::FullAccess,
    );
    assert!(
        matches!(res, crate::api::SurfaceResult::Ok { .. }),
        "outside organize archive failed: {res:?}"
    );
    assert!(sched.is_pending(tid.as_str()));

    let res_un = host.apply_outside_client_organize(
        &tid,
        ThreadOrganizeInput::Unarchive {
            thread_id: Some(tid.clone()),
            client_request_id: None,
            host: None,
        },
        &RuntimeMode::FullAccess,
    );
    assert!(
        matches!(res_un, crate::api::SurfaceResult::Ok { .. }),
        "outside organize unarchive failed: {res_un:?}"
    );
    assert!(!sched.is_pending(tid.as_str()));

    host.shutdown().await;
}
