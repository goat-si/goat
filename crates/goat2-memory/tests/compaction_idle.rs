//! Periodic compaction does nothing while the store is idle and runs again on any new input.

use goat2_contracts::{MemoryHlc, MemoryOpKind, MemoryScope, MemorySyncOp};
use goat2_memory::compaction::COMPACTION_IDLE_SWEEP_MS;
use goat2_memory::sync_db::SyncLimits;
use goat2_memory::{EditRequest, MemoryStore, MemoryStoreConfig, RememberRequest};
use tempfile::TempDir;

const T0: u64 = 1_800_000_000_000;
const TICK: u64 = 60_000;

fn remember(store: &mut MemoryStore, text: &str) {
    store
        .remember(RememberRequest {
            taxonomy: None,
            scope: MemoryScope::User,
            text: text.to_owned(),
            memory_id: None,
            project_key: None,
            thread_id: None,
            source_id: None,
            actor: "agent".to_owned(),
            provenance: None,
        })
        .unwrap();
}

#[test]
fn compaction_is_idle_until_something_changes() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    remember(&mut store, "User prefers dark mode");

    assert!(
        store.compact_if_needed(T0).unwrap().is_some(),
        "first tick compacts"
    );
    // Its own trims, deletes and checkpoints do not count as new work.
    for i in 1..=10 {
        assert!(
            store.compact_if_needed(T0 + i * TICK).unwrap().is_none(),
            "idle tick {i} compacted"
        );
    }

    remember(&mut store, "User drinks green tea");
    assert!(store.compact_if_needed(T0 + 11 * TICK).unwrap().is_some());
    assert!(store.compact_if_needed(T0 + 12 * TICK).unwrap().is_none());

    store
        .write_file(EditRequest {
            path: "people/jun.md".to_owned(),
            content: "# Jun\n- likes tea\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: None,
        })
        .unwrap();
    assert!(store.compact_if_needed(T0 + 13 * TICK).unwrap().is_some());
    assert!(store.compact_if_needed(T0 + 14 * TICK).unwrap().is_none());
}

#[test]
fn history_written_outside_the_store_wakes_compaction() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    remember(&mut store, "User prefers dark mode");
    assert!(store.compact_if_needed(T0).unwrap().is_some());
    assert!(store.compact_if_needed(T0 + TICK).unwrap().is_none());

    let history = dir.path().join(".history");
    std::fs::create_dir_all(&history).unwrap();
    std::fs::write(history.join("people__extra.jsonl"), "{}\n").unwrap();
    assert!(store.compact_if_needed(T0 + 2 * TICK).unwrap().is_some());
    assert!(store.compact_if_needed(T0 + 3 * TICK).unwrap().is_none());
}

#[test]
fn idle_store_still_sweeps_once_per_period() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    assert!(store.compact_if_needed(T0).unwrap().is_some());
    let just_before = T0 + COMPACTION_IDLE_SWEEP_MS - 1;
    assert!(store.compact_if_needed(just_before).unwrap().is_none());
    let sweep = T0 + COMPACTION_IDLE_SWEEP_MS;
    assert!(store.compact_if_needed(sweep).unwrap().is_some());
    assert!(store.compact_if_needed(sweep + TICK).unwrap().is_none());
}

#[test]
fn expired_inbox_op_is_pruned_without_waiting_for_the_sweep() {
    let dir = TempDir::new().unwrap();
    let config = MemoryStoreConfig {
        sync_limits: SyncLimits {
            inbox_ttl_secs: 120,
            ..SyncLimits::default()
        },
        ..MemoryStoreConfig::default()
    };
    let mut store = MemoryStore::open_with_config(dir.path(), "dev-a", config).unwrap();
    // seq 5 from a new origin arrives before seq 1..4, so it waits in the inbox.
    let op = MemorySyncOp {
        op_id: "dev-z:5".to_owned(),
        origin: "dev-z".to_owned(),
        seq: 5,
        hlc: MemoryHlc { ms: T0, c: 0 },
        path: "concepts/temp.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some("- buffered\n".to_owned()),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    assert_eq!(store.apply_remote_ops(&[op], T0).unwrap().buffered_ops, 1);
    let first = store
        .compact_if_needed(T0)
        .unwrap()
        .expect("new op compacts");
    assert_eq!(first.inbox_pruned_ops, 0);
    assert!(store.compact_if_needed(T0 + TICK).unwrap().is_none());

    let expired = store
        .compact_if_needed(T0 + 3 * TICK)
        .unwrap()
        .expect("expired inbox op compacts before the idle sweep");
    assert_eq!(expired.inbox_pruned_ops, 1);
    assert!(store.compact_if_needed(T0 + 4 * TICK).unwrap().is_none());
}
