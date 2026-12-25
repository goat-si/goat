//! P0 2026-12-05 (macmini, nightly.20261204.8): a thread whose folder never answers (a wedged USB
//! volume; there a macOS privacy prompt nobody could answer) parked every runtime worker in a
//! synchronous read from peer panel requests, and the whole host stopped answering (/health, peers).
//! A deterministic stuck folder (`goat2_host_worktree::fs_gate::test_hooks`) stands in for the disk.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, CommandError, FollowUpMode, ThreadCard, ThreadCreated, ThreadEnvMode, ThreadId,
    ThreadKind, ThreadWorkspace,
};
use goat2_host_worktree::fs_gate::test_hooks::stick;
use serde_json::json;

use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use goat2_host_core::core::{Host, HostOptions};

const STUCK_REQUESTS: usize = 8;

fn created(
    title: &str,
    cwd: &std::path::Path,
    workspace: Option<ThreadWorkspace>,
) -> ThreadCreated {
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = cwd.to_string_lossy().into_owned();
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
        workspace,
        client_request_id: None,
        request_hash: None,
        engine: card.engine,
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

fn frame(value: serde_json::Value) -> Box<ClientFrame> {
    Box::new(serde_json::from_value(value).unwrap())
}

/// N panel requests for a thread whose worktree never answers must not stop the host: a plain task
/// (what /health needs) and a panel request for another thread answer within a bound, and every
/// stuck request answers the typed "workspace folder is not responding" error instead of hanging.
#[test]
fn a_stuck_thread_folder_does_not_stop_unrelated_requests() {
    // One worker: the old code parks it with the first stuck probe, as every worker was parked on
    // macmini (with more workers tokio also strands queued tasks behind a parked worker).
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let volume = dir.path().join("usb");
    let stuck = volume.join("worktrees").join("wt-stuck");
    let healthy = dir.path().join("healthy");
    for d in [&data, &stuck, &healthy] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(healthy.join("a.txt"), "a\n").unwrap();
    let stuck_s = stuck.to_string_lossy().into_owned();
    let (store, _) = LaneAStore::open(&data).unwrap();
    let store = Arc::new(store);
    store
        .create(
            &ThreadId::new("thr-stuck"),
            created(
                "stuck",
                &stuck,
                Some(ThreadWorkspace {
                    mode: ThreadEnvMode::Worktree,
                    root: volume.to_string_lossy().into_owned(),
                    worktree_path: Some(stuck_s.clone()),
                    branch: Some("goat/stuck".into()),
                    base_ref: Some("HEAD".into()),
                    managed: true,
                    preparation: None,
                    note: None,
                    repository: None,
                    same_repository: None,
                }),
            ),
        )
        .unwrap();
    store
        .create(&ThreadId::new("thr-ok"), created("ok", &healthy, None))
        .unwrap();
    let host = {
        let _guard = rt.enter();
        let opts = HostOptions::new(data.clone(), 1, "token".into(), "/tmp".into());
        Host::open(
            opts,
            store.clone(),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap()
    };

    // host_status names folders that stop answering (the watch Host::start runs).
    let mut status = crate::api::WsHost::watch_host_status(&host);
    status.borrow_and_update();
    {
        let _guard = rt.enter();
        host.spawn_folder_status_watch();
    }

    // From here every probe of the stuck worktree hangs until the guard is released or dropped.
    let folder = stick(&stuck);
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Result<serde_json::Value, CommandError>>();
    let started = Instant::now();
    for i in 0..STUCK_REQUESTS {
        let request = if i % 2 == 0 {
            frame(json!({
                "type": "thread_pull_request",
                "reqId": format!("pr-{i}"),
                "clientRequestId": format!("pr-{i}"),
                "threadId": "thr-stuck",
            }))
        } else {
            frame(json!({
                "type": "workspace_git_status",
                "reqId": format!("gs-{i}"),
                "clientRequestId": format!("gs-{i}"),
                "cwd": stuck_s,
                "threadId": "thr-stuck",
            }))
        };
        let host = host.clone();
        let done_tx = done_tx.clone();
        rt.spawn(async move {
            let reply = super::execute_peer_panel_frame(&host, request, None, "node-test").await;
            let _ = done_tx.send(reply);
        });
    }
    // Wait (bounded) until a probe is parked in the stuck folder, then arm the deadline below.
    assert!(
        folder.wait_entered(1, Duration::from_secs(10)),
        "the stuck folder was never probed ({} probes)",
        folder.entered()
    );

    let (ping_tx, ping_rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let _ = ping_tx.send(());
    });
    let (ok_tx, ok_rx) = std::sync::mpsc::channel();
    let ok_host = host.clone();
    let healthy_s = healthy.to_string_lossy().into_owned();
    rt.spawn(async move {
        let request = frame(json!({
            "type": "workspace_list_entries",
            "reqId": "ls-ok",
            "clientRequestId": "ls-ok",
            "cwd": healthy_s,
            "directoryPath": "",
            "threadId": "thr-ok",
        }));
        let _ =
            ok_tx.send(super::execute_peer_panel_frame(&ok_host, request, None, "node-test").await);
    });
    let ping = ping_rx.recv_timeout(Duration::from_secs(3));
    let listing = ok_rx.recv_timeout(Duration::from_secs(3));
    assert!(
        ping.is_ok(),
        "an unrelated task did not run within 3 s: the stuck folder parked the runtime workers ({} probes parked)",
        folder.parked()
    );
    let listing = listing.expect("a panel request for a healthy thread did not answer within 3 s");
    assert!(listing.is_ok(), "healthy listing failed: {listing:?}");

    // Every stuck request answers the typed error within the probe bound (plus scheduling slack).
    let bound = goat2_host_worktree::fs_gate::PROBE_TIMEOUT + Duration::from_secs(10);
    for _ in 0..STUCK_REQUESTS {
        let reply = done_rx
            .recv_timeout(bound.saturating_sub(started.elapsed()))
            .expect("a request for the stuck folder never answered");
        let err = reply.expect_err("a request for the stuck folder cannot succeed");
        assert_eq!(err.reason, "workspace_not_responding", "{err:?}");
        assert!(err.retryable, "{err:?}");
    }
    // The stuck folder holds at most a few blocking threads, however many requests came.
    assert!(
        folder.parked() <= goat2_host_worktree::fs_gate::PROBES_PER_FOLDER,
        "{} probes parked on one folder",
        folder.parked()
    );
    // Every client sees it: host_status (and the fleet sample) lists the folder with the host's hint,
    // and the host_status feed woke for it.
    let listed = crate::api::WsHost::host_status(&host)
        .unwrap()
        .folders_not_responding;
    assert!(
        listed
            .iter()
            .any(|f| f.path == stuck_s && !f.hint.is_empty()),
        "{listed:?}"
    );
    assert_eq!(
        listed.iter().any(|f| f.likely_macos_permission),
        cfg!(target_os = "macos")
    );
    assert!(
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(10), status.changed()).await
        })
        .is_ok_and(|changed| changed.is_ok()),
        "host_status subscribers were not woken"
    );

    // A later request does not wait again: the folder is known not to answer.
    let again = Instant::now();
    let reply = rt.block_on(super::execute_peer_panel_frame(
        &host,
        frame(json!({
            "type": "workspace_git_status",
            "reqId": "gs-again",
            "clientRequestId": "gs-again",
            "cwd": stuck_s,
            "threadId": "thr-stuck",
        })),
        None,
        "node-test",
    ));
    assert_eq!(reply.unwrap_err().reason, "workspace_not_responding");
    assert!(
        again.elapsed() < Duration::from_secs(1),
        "{:?}",
        again.elapsed()
    );

    drop(folder);
    rt.block_on(host.shutdown());
    rt.shutdown_timeout(Duration::from_secs(5));
}
