use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use goat2_contracts::{
    ChildReported, ChildResultStatus, EngineConfig, Epoch, FollowUpMode, LogEvent, ModelSelection,
    ParentRef, RuntimeMode, ThreadCreated, ThreadCursor, ThreadId, ThreadKind,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};

use super::common::*;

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
                        capability_ceiling: None,
                        kind: if parent_id.is_some() {
                            ThreadKind::Worker
                        } else {
                            ThreadKind::User
                        },
                        title: id.to_string(),
                        project_id: None,
                        bot_id: None,
                        parent: parent_id.map(|p| ParentRef::new(p.clone(), "item".into())),
                        launched_by: None,
                        side_chat_of: None,
                        forked_from: None,
                        engine_ref: None,
                        workspace: None,
                        client_request_id: None,
                        request_hash: None,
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
                        follow_up_mode: FollowUpMode::Steer,
                        bot_work_kind: None,
                        google_workspace_connectors: None,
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

pub(super) fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for item in std::fs::read_dir(from).unwrap() {
        let item = item.unwrap();
        let ty = item.file_type().unwrap();
        let target = to.join(item.file_name());
        if ty.is_dir() {
            copy_tree(&item.path(), &target);
        } else if ty.is_file() {
            std::fs::copy(item.path(), target).unwrap();
        } else {
            panic!("unexpected non-file in historical data");
        }
    }
}

/// Opens the host on `path` (store open through the return of `Host::start`) and answers the time
/// that took, the time the board subsystem's own startup scan takes on the started host (every board
/// folder's owed wakes, the work the actor-wake lane runs as recovery ends), and the host.
async fn open_timed(path: &Path) -> (f64, f64, f64, Host) {
    let start = Instant::now();
    let (store, report) = LaneAStore::open(path).unwrap();
    let store_ms = start.elapsed().as_secs_f64() * 1000.0;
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
    let open_ms = start.elapsed().as_secs_f64() * 1000.0;
    let scan = Instant::now();
    let owed = host
        .board()
        .with_store(|s| s.all_owed_wakes())
        .await
        .unwrap();
    let scan_ms = scan.elapsed().as_secs_f64() * 1000.0;
    assert!(owed.is_empty(), "a historical store owes no board wake");
    (open_ms, store_ms, scan_ms, host)
}

/// Scenario A, full size: 1,134 pre-upgrade threads (567 parents, each with a child and the child's
/// old result in its log; Format v1 lines, no board folder). Invariants: every card and log is kept,
/// no board folder appears and no wake is written.
///
/// Startup: 21 fresh copies of the seeded data. On each copy the host opens twice: the upgrade open
/// (the first time a board-enabled host sees the data) and a normal reopen right after. The paired
/// delta is upgrade open minus reopen (store open through `Host::start` returning), so it shows what
/// the first board-enabled start adds over a normal start of the same data. No pre-board build runs
/// here, so it is not a comparison against the host before boards; each open also times
/// LaneAStore::open alone, so the delta is reported with and without the store's part, and it is
/// reported, not held to the SLO. The board subsystem's own startup work (the owed-wake scan over
/// every board folder, the one pass it adds to a start; opening its runtime touches no disk) is
/// timed on each started host and held to the < 50 ms SLO.
/// Median and p95 are nearest-rank over the 21 pairs (p95 = the 20th smallest).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Cycle 08 A: 1,134-thread historical upgrade"]
async fn c08_a_full() {
    let scratch = Scratch::open("a");
    let invariants = scratch.path().join("invariants");
    std::fs::create_dir_all(&invariants).unwrap();
    let (preserved, boards, wakes) = historical_upgrade_in(&invariants, 567).await;
    let source = scratch.path().join("source");
    assert_eq!(seed(&source, 567).len(), 1134);
    let (mut deltas, mut upgrades, mut reopens, mut scans) = (vec![], vec![], vec![], vec![]);
    let (mut outside_store, mut store_deltas) = (vec![], vec![]);
    for pair in 0..21 {
        let copy = scratch.path().join(format!("copy-{pair}"));
        copy_tree(&source, &copy);
        let (upgrade, store_a, scan_a, host) = open_timed(&copy).await;
        host.shutdown().await;
        drop(host);
        let (reopen, store_b, scan_b, host) = open_timed(&copy).await;
        host.shutdown().await;
        drop(host);
        assert_eq!(board_dirs(&copy), 0);
        deltas.push(upgrade - reopen);
        outside_store.push((upgrade - store_a) - (reopen - store_b));
        store_deltas.push(store_a - store_b);
        upgrades.push(upgrade);
        reopens.push(reopen);
        scans.extend([scan_a, scan_b]);
        std::fs::remove_dir_all(&copy).unwrap();
    }
    let (d50, d95) = (percentile(&deltas, 50.0), percentile(&deltas, 95.0));
    let (s50, s95) = (percentile(&scans, 50.0), percentile(&scans, 95.0));
    let rows = [
        (
            "threads_preserved",
            preserved as f64,
            "count",
            "=1134",
            preserved == 1134,
        ),
        (
            "board_directories_created",
            boards as f64,
            "count",
            "=0",
            boards == 0,
        ),
        ("historical_wakes", wakes as f64, "count", "=0", wakes == 0),
        (
            "upgrade_open_median",
            percentile(&upgrades, 50.0),
            "ms",
            "info",
            true,
        ),
        (
            "reopen_median",
            percentile(&reopens, 50.0),
            "ms",
            "info",
            true,
        ),
        ("upgrade_vs_reopen_delta_median", d50, "ms", "info", true),
        ("upgrade_vs_reopen_delta_p95", d95, "ms", "info", true),
        (
            "store_open_delta_median",
            percentile(&store_deltas, 50.0),
            "ms",
            "info",
            true,
        ),
        (
            "delta_outside_store_median",
            percentile(&outside_store, 50.0),
            "ms",
            "info",
            true,
        ),
        (
            "delta_outside_store_p95",
            percentile(&outside_store, 95.0),
            "ms",
            "info",
            true,
        ),
        ("board_startup_scan_median", s50, "ms", "<50", s50 < 50.0),
        ("board_startup_scan_p95", s95, "ms", "<50", s95 < 50.0),
        (
            "pairs",
            deltas.len() as f64,
            "count",
            ">=21",
            deltas.len() >= 21,
        ),
    ];
    for (metric, value, unit, slo, pass) in rows {
        result("A", metric, value, unit, slo, pass);
    }
    let failed: Vec<_> = rows.iter().filter(|r| !r.4).map(|r| r.0).collect();
    assert!(failed.is_empty(), "Scenario A SLOs missed: {failed:?}");
}

fn board_dirs(path: &Path) -> usize {
    std::fs::read_dir(path.join("threads"))
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().path().join("board").exists())
        .count()
}

#[tokio::test]
async fn historical_upgrade_preserves_cards_and_logs_without_board_wakes() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(historical_upgrade_in(dir.path(), 3).await, (6, 0, 0));
}
