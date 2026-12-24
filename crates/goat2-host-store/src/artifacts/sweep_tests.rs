//! The background sweep, the running totals and the byte limit.

use super::tests::{assert_exact, blob_files, config, create_req, open, replace};
use super::*;

/// Runs a whole sweep without pauses and adds what it found to `report`.
pub(super) fn finish(store: &ArtifactStore, report: RecoveryReport) -> RecoveryReport {
    let mut sweep = Sweep::default();
    sweep.report = report;
    while !sweep.is_done() {
        store.sweep_step(&mut sweep).unwrap();
    }
    sweep.report
}

/// The running totals next to what the rows add up to.
fn totals(store: &ArtifactStore) -> [(i64, i64); 3] {
    let conn = store.writer();
    let get = |text: &str| -> i64 { conn.query_row(text, [], |r| r.get(0)).unwrap() };
    [
        (
            get("SELECT artifacts FROM store_totals"),
            get("SELECT COUNT(*) FROM artifacts"),
        ),
        (
            get("SELECT committed_bytes FROM store_totals"),
            get("SELECT COALESCE(SUM(stored_bytes), 0) FROM blobs"),
        ),
        (
            get("SELECT reserved_bytes FROM store_totals"),
            get("SELECT COALESCE(SUM(stored_bytes), 0) FROM pending_blob_writes"),
        ),
    ]
}

fn assert_totals(store: &ArtifactStore, what: &str) {
    for (kept, counted) in totals(store) {
        assert_eq!(kept, counted, "{what}: {:?}", totals(store));
    }
}

fn delete(store: &ArtifactStore, id: &ArtifactId) {
    let req = DeleteArtifact {
        request: None,
        artifact_id: id.clone(),
        expected_version: None,
    };
    store.delete(&req).unwrap();
}

#[test]
fn totals_follow_every_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.limits.max_rolling_versions = 2;
    let store = ArtifactStore::open(cfg).unwrap().0;
    let a = store
        .create(create_req("a", "one"))
        .unwrap()
        .artifact
        .artifact_id;
    assert_totals(&store, "create");
    let b = store
        .create(create_req("b", "one"))
        .unwrap()
        .artifact
        .artifact_id;
    assert_totals(&store, "dedup");
    for n in 1..5 {
        store.update(replace(&a, n, &format!("text {n}"))).unwrap();
        assert_totals(&store, "update and prune");
    }
    assert!(store.update(replace(&a, 1, "stale")).is_err());
    assert_totals(&store, "refused");
    delete(&store, &a);
    assert_totals(&store, "delete");
    delete(&store, &b);
    store.maintain();
    assert_totals(&store, "gc");
    assert_eq!(store.usage().unwrap().stored_bytes, 0);
}

#[test]
fn totals_are_exact_after_a_crash_at_any_point() {
    for point in [
        FailPoint::BeforeTmp,
        FailPoint::BeforeRename,
        FailPoint::AfterRename,
        FailPoint::AfterCommit,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(dir.path());
        cfg.fail = Some(Arc::new(move |at| {
            if at == point {
                FailAction::Crash
            } else {
                FailAction::Continue
            }
        }));
        let store = ArtifactStore::open(cfg).unwrap().0;
        assert!(store.create(create_req("t", "crashing")).is_err());
        assert_totals(&store, "right after the crash");
        drop(store);
        let store = open(dir.path());
        assert_totals(&store, "after open");
        assert_exact(&store);
    }
}

#[test]
fn a_wrong_total_and_a_wrong_count_are_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let id = store
        .create(create_req("a", "kept"))
        .unwrap()
        .artifact
        .artifact_id;
    store
        .writer()
        .execute_batch("UPDATE store_totals SET artifacts = 9, committed_bytes = 1, reserved_bytes = 5; UPDATE blobs SET ref_count = 0, unreferenced_at_ms = 1;")
        .unwrap();
    // GC may run before the sweep gets here: the version still names its blob.
    store.maintain();
    assert_eq!(store.read(&id, None).unwrap().text, "kept");
    let report = finish(&store, RecoveryReport::default());
    assert_eq!(report.ref_counts_repaired, 1);
    assert_totals(&store, "repaired");
    let stamp: Option<i64> = store
        .writer()
        .query_row("SELECT unreferenced_at_ms FROM blobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stamp, None);
    assert_exact(&store);
}

#[test]
fn a_limit_below_the_use_refuses_new_text_and_deletes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let id = store
        .create(create_req("a", "kept"))
        .unwrap()
        .artifact
        .artifact_id;
    assert_eq!(store.byte_limits(), (10 << 30, 8 << 30));
    assert_eq!(store.limits().max_artifacts, 100_000);
    store.set_byte_limit(1);
    assert!(store.usage().unwrap().soft_limit_exceeded);
    let refused = store.create(create_req("b", "more")).unwrap_err();
    assert_eq!(refused.code, ArtifactErrorCode::QuotaExceeded);
    assert_eq!(store.read(&id, None).unwrap().text, "kept");
    for gib in [1, 1024] {
        let hard = goat2_contracts::artifact_limit_bytes(gib);
        store.set_byte_limit(hard);
        let (_, soft) = store.byte_limits();
        assert!(soft > hard / 100 * 79 && soft <= hard / 100 * 81, "{gib}");
        assert!(!store.usage().unwrap().soft_limit_exceeded);
    }
    store.create(create_req("b", "more")).unwrap();
}

#[test]
fn the_sweep_leaves_the_file_of_a_writer_at_work() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.fail = Some(Arc::new(|at| {
        if at == FailPoint::AfterRename {
            FailAction::Crash
        } else {
            FailAction::Continue
        }
    }));
    // Stopped after it published its file and before its row: only the intent names the file.
    let store = ArtifactStore::open(cfg).unwrap().0;
    assert!(store.create(create_req("t", "in flight")).is_err());
    assert_eq!(
        finish(&store, RecoveryReport::default()).orphan_blobs_removed,
        0
    );
    assert_eq!(blob_files(store.root()).len(), 1);
}

#[test]
fn a_leftover_file_is_replaced_by_the_writer_of_the_same_text() {
    for leftover in [&b"damaged"[..], &[7_u8; 4_096][..]] {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let path = blobs::final_path(store.root(), &sha256_hex(b"same text"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, leftover).unwrap();
        let id = store
            .create(create_req("a", "same text"))
            .unwrap()
            .artifact
            .artifact_id;
        assert_eq!(store.read(&id, None).unwrap().text, "same text");
        assert_eq!(
            finish(&store, RecoveryReport::default()).orphan_blobs_removed,
            0
        );
        assert_exact(&store);
    }
}

#[test]
fn only_the_storage_of_deleted_artifacts_is_swept() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let with_storage = |title: &str| {
        let mut req = create_req(title, title);
        req.capabilities.storage = true;
        let made = store.create(req).unwrap().artifact;
        store.kv().set(&made.artifact_id, "k", "v").unwrap();
        made.artifact_id
    };
    let kept = with_storage("kept");
    let gone = with_storage("gone");
    delete(&store, &gone);
    store.kv().set(&gone, "k", "left behind").unwrap();
    // Listed first, then a new artifact stores something before the files are looked at.
    let mut sweep = Sweep::default();
    while !sweep.listed_storage() {
        store.sweep_step(&mut sweep).unwrap();
    }
    let new = with_storage("new");
    while !sweep.is_done() {
        store.sweep_step(&mut sweep).unwrap();
    }
    assert_eq!(sweep.report.kv_orphans_removed, 1);
    let report = finish(&store, RecoveryReport::default());
    assert_eq!(report.kv_orphans_removed, 0);
    for id in [&kept, &new] {
        assert_eq!(store.kv().get(id, "k").unwrap().as_deref(), Some("v"));
    }
    assert_eq!(store.kv().stored_ids().unwrap().len(), 2);
}

#[test]
#[ignore = "benchmark: cargo test --release -p goat2-host-store --lib open_bench -- --ignored --nocapture"]
fn open_bench() {
    use super::library_bench_tests::{Mix, seed};
    const ROWS: usize = 100_000;
    let dir = tempfile::tempdir().unwrap();
    {
        let store = open(dir.path());
        seed(&store, ROWS, Mix::Even);
        // One blob row and file per artifact, as a store of different texts has.
        let mut conn = store.writer();
        let tx = conn.transaction().unwrap();
        for n in 0..ROWS {
            let sha = sha256_hex(n.to_string().as_bytes());
            tx.execute("INSERT INTO blobs (blob_sha256, stored_bytes, raw_bytes, ref_count, created_at_ms) VALUES (?1, 1, 1, 1, 1)", params![sha]).unwrap();
            tx.execute(
                "UPDATE artifact_versions SET blob_sha256 = ?1 WHERE version_id = ?2",
                params![sha, format!("artv_{n:032x}")],
            )
            .unwrap();
            let path = blobs::final_path(store.root(), &sha);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        tx.execute(
            "DELETE FROM blobs WHERE blob_sha256 = ?1",
            params!["0".repeat(64)],
        )
        .unwrap();
        tx.commit().unwrap();
    }
    let mut opens = Vec::new();
    for _ in 0..7 {
        let start = std::time::Instant::now();
        let store = open(dir.path());
        opens.push(start.elapsed().as_millis());
        drop(store);
    }
    opens.sort_unstable();
    let store = open(dir.path());
    let mut sweep = Sweep::default();
    let (mut steps, mut slowest) = (0, 0);
    let start = std::time::Instant::now();
    while !sweep.is_done() {
        let step = std::time::Instant::now();
        store.sweep_step(&mut sweep).unwrap();
        slowest = slowest.max(step.elapsed().as_millis());
        steps += 1;
    }
    println!(
        "open at {ROWS}: median {} ms, slowest {} ms; sweep {} ms of work in {steps} steps, slowest step {slowest} ms",
        opens[3],
        opens[6],
        start.elapsed().as_millis(),
    );
    assert!(opens[6] <= 500, "open took {} ms", opens[6]);
}
