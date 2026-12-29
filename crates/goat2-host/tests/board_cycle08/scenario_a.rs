use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    ChildReported, ChildResultStatus, EngineConfig, Epoch, LogEvent, ModelSelection, ParentRef,
    RuntimeMode, ThreadCreated, ThreadCursor, ThreadId, ThreadKind,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};

#[path = "../support/thread_created.rs"]
mod thread_created;
use thread_created::thread_created;

fn seed(path: &Path, pairs: usize) -> Vec<ThreadId> {
    let (store, _) = LaneAStore::open(path).unwrap();
    let mut ids = Vec::new();
    for i in 0..pairs {
        let parent = ThreadId::new(format!("thr_hist_parent_{i}"));
        let child = ThreadId::new(format!("thr_hist_child_{i}"));
        for (id, parent_id) in [(&parent, None), (&child, Some(&parent))] {
            store
                .create(
                    id,
                    ThreadCreated {
                        kind: if parent_id.is_some() {
                            ThreadKind::Worker
                        } else {
                            ThreadKind::User
                        },
                        parent: parent_id.map(|p| ParentRef::new(p.clone(), "item".into())),
                        engine: EngineConfig {
                            additional_workspace_roots: None,
                            interaction_mode: None,
                            provider_instance_id: "codex".into(),
                            model_selection: ModelSelection {
                                instance_id: "codex".into(),
                                model: "test-model".into(),
                                options: None,
                            },
                            runtime_mode: RuntimeMode::FullAccess,
                            cwd: path.to_string_lossy().into_owned(),
                        },
                        ..thread_created(&id.to_string())
                    },
                )
                .unwrap();
            ids.push(id.clone());
        }
        store
            .append(
                &parent,
                vec![LogEvent::ChildReported(ChildReported {
                    child_thread_id: child,
                    child_run_id: None,
                    status: ChildResultStatus::Completed,
                    summary: "old".into(),
                    child_cursor: ThreadCursor {
                        epoch: Epoch::new(""),
                        seq: 0,
                    },
                })],
            )
            .unwrap();
    }
    store.flush().unwrap();
    ids
}

async fn historical_upgrade_in(path: &Path, pairs: usize) -> (usize, usize, usize) {
    let ids = seed(path, pairs);
    assert!(
        std::fs::read_dir(path.join("threads")).unwrap().all(|e| !e
            .unwrap()
            .path()
            .join("board")
            .exists())
    );
    let (store, report) = LaneAStore::open(path).unwrap();
    let settled: Vec<_> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let mut opts = HostOptions::new(
        path.to_path_buf(),
        1,
        "test".into(),
        path.to_string_lossy().into_owned(),
    );
    opts.skills_home_dir = Some(path.join("no-home"));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.start(&settled).await.unwrap();
    assert!(host.board().store().all_owed_wakes().unwrap().is_empty());
    host.shutdown().await;
    let boards = std::fs::read_dir(path.join("threads"))
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().path().join("board").exists())
        .count();
    let mut preserved = 0;
    let mut wakes = 0;
    for id in &ids {
        assert!(host.store().card(id).is_some(), "missing card: {id}");
        let log = host.store().read_after(id, 0).unwrap();
        assert!(!log.is_empty(), "missing log: {id}");
        if let Some(suffix) = id.as_str().strip_prefix("thr_hist_parent_") {
            let child = ThreadId::new(format!("thr_hist_child_{suffix}"));
            assert!(log.iter().any(|line| matches!(&line.event, LogEvent::ChildReported(report) if report.child_thread_id == child && report.summary == "old")), "missing historical child report: {id}");
        }
        wakes += log.iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("board-wake:"))).count();
        assert!(
            !path
                .join("threads")
                .join(id.as_str())
                .join("board")
                .exists()
        );
        preserved += 1;
    }
    assert_eq!(ids.len(), pairs * 2);
    (preserved, boards, wakes)
}

#[tokio::test]
async fn historical_upgrade_preserves_cards_and_logs_without_board_wakes() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(historical_upgrade_in(dir.path(), 3).await, (6, 0, 0));
}
