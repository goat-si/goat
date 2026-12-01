use goat2_contracts::limits::{
    MEMORY_EPISODIC_SHARD_MAX_BYTES, MEMORY_L1_FILE_MAX_BYTES, MEMORY_PAGE_MAX_BYTES,
};
use goat2_memory::episodic::EpisodicRecord;
use goat2_memory::{EditRequest, ForgetRequest, MemoryError, MemoryStore, MemoryStoreConfig};
use tempfile::TempDir;

fn edit(path: &str, content: &str, allow_shrink: bool) -> EditRequest {
    EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink,
        actor: "tester".to_owned(),
        source: None,
    }
}

#[test]
fn l1_page_and_episodic_shard_caps() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    // L1 8 KiB cap
    let ok_l1 = "a".repeat(MEMORY_L1_FILE_MAX_BYTES);
    store.write_file(edit("MEMORY.md", &ok_l1, true)).unwrap();

    let over_l1 = "a".repeat(MEMORY_L1_FILE_MAX_BYTES + 1);
    assert!(matches!(
        store.write_file(edit("MEMORY.md", &over_l1, true)),
        Err(MemoryError::FileTooLarge { .. })
    ));

    // Topic/project page 64 KiB cap
    let ok_page = "b".repeat(MEMORY_PAGE_MAX_BYTES);
    store
        .write_file(edit("concepts/cap.md", &ok_page, true))
        .unwrap();

    let over_page = "b".repeat(MEMORY_PAGE_MAX_BYTES + 1);
    assert!(matches!(
        store.write_file(edit("concepts/cap.md", &over_page, true)),
        Err(MemoryError::FileTooLarge { .. })
    ));

    // Episodic shard 256 KiB cap
    let chunk_text = "e".repeat(60 * 1024);
    for i in 0..4 {
        store
            .append_episodic_record(
                "2026-12-01",
                EpisodicRecord {
                    id: format!("ep-{i}"),
                    at: format!("2026-12-01T00:0{i}:00.000Z"),
                    device_id: "dev-a".to_owned(),
                    actor: "agent".to_owned(),
                    scope: "user".to_owned(),
                    path: None,
                    source_id: None,
                    text: chunk_text.clone(),
                },
            )
            .unwrap();
    }
    // 5th 60 KiB record pushes total over 256 KiB -> FileTooLarge
    let err = store
        .append_episodic_record(
            "2026-12-01",
            EpisodicRecord {
                id: "ep-overflow".to_owned(),
                at: "2026-12-01T00:05:00.000Z".to_owned(),
                device_id: "dev-a".to_owned(),
                actor: "agent".to_owned(),
                scope: "user".to_owned(),
                path: None,
                source_id: None,
                text: chunk_text,
            },
        )
        .unwrap_err();
    assert!(matches!(
        err,
        MemoryError::FileTooLarge { max_bytes, .. } if max_bytes == MEMORY_EPISODIC_SHARD_MAX_BYTES as u64
    ));
}

#[test]
fn hard_file_budget_refuses_growth_but_allows_shrinking_and_forget() {
    let dir = TempDir::new().unwrap();
    let cfg = MemoryStoreConfig {
        files_target_bytes: 64 * 1024,
        files_hard_bytes: 128 * 1024,
        ..Default::default()
    };

    let mut store = MemoryStore::open_with_config(dir.path(), "dev-a", cfg).unwrap();

    // Fill to 120 KiB (two 60 KiB pages)
    let page = "p".repeat(60 * 1024);
    store
        .write_file(edit("concepts/p1.md", &page, true))
        .unwrap();
    store
        .write_file(edit("concepts/p2.md", &page, true))
        .unwrap();

    let snap = store.budget_snapshot().unwrap();
    assert!(snap.over_target);
    assert!(!snap.over_hard_cap);

    // Growing write of 20 KiB pushes projected > 128 KiB hard cap -> BudgetExceeded
    assert!(matches!(
        store.write_file(edit("concepts/p3.md", &"q".repeat(20 * 1024), true)),
        Err(MemoryError::BudgetExceeded { .. })
    ));

    // Shrinking write (`new_bytes <= old_bytes`) on p1.md is ALWAYS allowed!
    store
        .write_file(edit("concepts/p1.md", &"p".repeat(10 * 1024), true))
        .unwrap();

    // Now growing write fits again
    store
        .write_file(edit("concepts/p3.md", &"q".repeat(20 * 1024), true))
        .unwrap();

    // Refill close to cap, then verify `forget` is ALWAYS allowed
    store
        .write_file(edit("concepts/p1.md", &"p".repeat(45 * 1024), true))
        .unwrap();
    assert!(matches!(
        store.write_file(edit("concepts/p4.md", &"r".repeat(20 * 1024), true)),
        Err(MemoryError::BudgetExceeded { .. })
    ));
    let fg = store
        .forget(ForgetRequest {
            memory_id: None,
            sentence: None,
            source_id: None,
            path: Some("concepts/p2.md".to_owned()),
            actor: "user".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
    assert!(fg.removed_files.iter().any(|p| p == "concepts/p2.md"));
}
