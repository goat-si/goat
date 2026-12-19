//! FFI contract tests for the unified Rust shell store on both `ConversationCache` (SQLite WAL)
//! and `CardIndexes` (in-memory secondary indexes): KV entries, delta upserts, cursor-paged
//! `query_cards`, `shell_summary`, and `trim_memory`.

use std::collections::BTreeSet;

use goat2_client_ffi::{
    CacheReadClass, CacheWriteClass, CardIndexes, ConversationCache, FfiCacheKvEntry,
    FfiCacheShellCardKey, FfiCardQueryCursor, FfiCardQueryFilter, FfiShellCardRecord,
    default_conversation_cache_config,
};

fn card(machine_idx: usize, idx: usize) -> FfiShellCardRecord {
    let archived = (idx / 100) % 20 == 19;
    let needs_you = (idx / 100).is_multiple_of(20);
    let running = !archived && idx.is_multiple_of(7);
    FfiShellCardRecord {
        machine_id: format!("machine-{machine_idx:03}"),
        thread_id: format!("thr-{idx:05}"),
        project_id: format!("proj-{:02}", idx % 10),
        parent_thread_id: None,
        title: if idx.is_multiple_of(50) {
            format!("Release hotfix #{idx}")
        } else {
            format!("Thread #{idx} on machine-{machine_idx:03}")
        },
        status: if running {
            "running".into()
        } else if needs_you {
            "waiting".into()
        } else {
            "idle".into()
        },
        running,
        needs_you,
        archived,
        updated_at_ms: 1_700_000_000_000 + (idx as i64) * 1_000,
        card_seq: idx as u64 + 1,
        payload: Vec::new(),
    }
}

#[test]
fn conversation_cache_and_card_indexes_agree_across_100_machines_and_trim_memory() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("conversations.sqlite");
    let cache = ConversationCache::new(
        db.to_string_lossy().into_owned(),
        default_conversation_cache_config(),
    )
    .expect("new cache");
    let indexes = CardIndexes::new(None);
    let gen_id = cache.generation();

    let cards: Vec<FfiShellCardRecord> = (0..2_000).map(|i| card(i % 100, i)).collect();
    for chunk in cards.chunks(400) {
        cache
            .upsert_shell_cards(gen_id, CacheWriteClass::Essential, chunk.to_vec())
            .expect("cache upsert");
        indexes
            .upsert_shell_cards(chunk.to_vec())
            .expect("index upsert");
    }

    // Atomic sync_shell_delta updates KV + card delta in one transaction.
    let mut updated_card = cards[0].clone();
    updated_card.title = "Release hotfix #0 [triaged]".into();
    updated_card.needs_you = true;
    updated_card.updated_at_ms += 999_999;
    let deleted_key = FfiCacheShellCardKey {
        machine_id: cards[201].machine_id.clone(),
        thread_id: cards[201].thread_id.clone(),
    };
    cache
        .sync_shell_delta(
            gen_id,
            CacheWriteClass::Essential,
            vec![updated_card.clone()],
            vec![deleted_key.clone()],
            vec![FfiCacheKvEntry {
                key: "shell:cursor:fleet".into(),
                value: b"seq:2001".to_vec(),
                version: 1,
                updated_at_ms: 1_700_010_000_000,
                expires_at_ms: None,
            }],
            vec![],
        )
        .expect("sync_shell_delta");
    indexes
        .upsert_shell_cards(vec![updated_card])
        .expect("index update");
    indexes
        .remove_shell_cards(vec![deleted_key])
        .expect("index delete");

    // Verify both engines return identical summary & paged needs_you results across all 100 machines.
    let cache_summary = cache
        .shell_summary(gen_id, CacheReadClass::Required)
        .expect("cache summary");
    let index_summary = indexes.shell_summary().expect("index summary");
    assert_eq!(cache_summary, index_summary);
    assert_eq!(cache_summary.machines.len(), 100);

    let filter = FfiCardQueryFilter {
        archived: Some(false),
        needs_you: Some(true),
        ..FfiCardQueryFilter::default()
    };
    let mut cache_all = Vec::new();
    let mut index_all = Vec::new();
    let mut cur_c: Option<FfiCardQueryCursor> = None;
    let mut cur_i: Option<FfiCardQueryCursor> = None;
    loop {
        let p_c = cache
            .query_cards(gen_id, CacheReadClass::Required, filter.clone(), cur_c, 50)
            .expect("cache page");
        let p_i = indexes
            .query_cards(filter.clone(), cur_i, 50)
            .expect("index page");
        assert_eq!(p_c, p_i);
        cache_all.extend(p_c.cards);
        index_all.extend(p_i.cards);
        cur_c = p_c.next_cursor;
        cur_i = p_i.next_cursor;
        if !p_c.has_more {
            break;
        }
    }
    let machines: BTreeSet<&str> = cache_all.iter().map(|c| c.machine_id.as_str()).collect();
    assert_eq!(machines.len(), 100);

    // trim_memory across both ConversationCache and CardIndexes preserves all data.
    let trim = cache.trim_memory();
    assert!(trim.ran);
    assert_eq!(trim.wal_bytes_after, 0);
    indexes.trim_memory().expect("index trim");

    let kv = cache
        .get_kv(
            gen_id,
            CacheReadClass::Required,
            "shell:cursor:fleet".into(),
            None,
        )
        .expect("get kv")
        .expect("kv preserved");
    assert_eq!(kv.value, b"seq:2001");
    assert_eq!(
        cache
            .shell_summary(gen_id, CacheReadClass::Required)
            .expect("summary after trim"),
        cache_summary
    );
    assert_eq!(
        indexes.shell_summary().expect("index summary after trim"),
        index_summary
    );
    assert!(cache.verify_consistency(gen_id).expect("verify").is_empty());
}

#[test]
fn background_suspend_and_trim_memory_keep_zero_leaked_locks_and_preserve_10k_cards() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("conversations-10k.sqlite");
    let cache = ConversationCache::new(
        db.to_string_lossy().into_owned(),
        default_conversation_cache_config(),
    )
    .expect("new cache");
    let indexes = CardIndexes::new(None);
    let gen_id = cache.generation();

    let cards: Vec<FfiShellCardRecord> = (0..10_000).map(|i| card(i % 100, i)).collect();
    for chunk in cards.chunks(500) {
        cache
            .upsert_shell_cards(gen_id, CacheWriteClass::Essential, chunk.to_vec())
            .expect("cache upsert 10k");
        indexes
            .upsert_shell_cards(chunk.to_vec())
            .expect("index upsert 10k");
    }
    cache
        .put_kv(
            gen_id,
            CacheWriteClass::Essential,
            FfiCacheKvEntry {
                key: "goat.catalog.metadata.v2".into(),
                value: br#"{"schemaVersion":2}"#.to_vec(),
                version: 1,
                updated_at_ms: 1_700_000_000_000,
                expires_at_ms: None,
            },
        )
        .expect("put catalog kv");

    let search_filter = FfiCardQueryFilter {
        archived: Some(false),
        search_query: Some("Release hotfix".into()),
        ..FfiCardQueryFilter::default()
    };
    let cache_page = cache
        .query_cards(
            gen_id,
            CacheReadClass::Required,
            search_filter.clone(),
            None,
            50,
        )
        .expect("cache search");
    let index_page = indexes
        .query_cards(search_filter, None, 50)
        .expect("index search");
    assert_eq!(cache_page.cards.len(), 50);
    assert!(cache_page.has_more);
    assert_eq!(cache_page, index_page);

    let trim = cache.trim_memory();
    assert!(trim.ran);
    assert_eq!(trim.wal_bytes_after, 0);
    indexes.trim_memory().expect("index trim");

    // Background suspend closes every SQLite handle and transaction cleanly.
    let _ = cache.will_resign_active();
    let quiesce = cache.did_enter_background();
    assert_eq!(quiesce.open_connections_after, 0);
    assert_eq!(quiesce.active_transactions_after, 0);
    assert_eq!(cache.open_connection_count(), 0);
    assert_eq!(cache.active_transaction_count(), 0);
    assert!(!cache.trim_memory().ran);
    assert_eq!(cache.open_connection_count(), 0);

    // Foreground resume reopens lazily with zero data loss.
    let _ = cache.will_enter_foreground();
    let _ = cache.did_become_active();
    let next_gen = cache.generation();
    let summary = cache
        .shell_summary(next_gen, CacheReadClass::Required)
        .expect("summary after resume");
    assert_eq!(summary.machines.len(), 100);
    assert_eq!(summary, indexes.shell_summary().expect("index summary"));
    let meta = cache
        .get_kv(
            next_gen,
            CacheReadClass::Required,
            "goat.catalog.metadata.v2".into(),
            None,
        )
        .expect("get catalog kv")
        .expect("catalog kv preserved");
    assert_eq!(meta.value, br#"{"schemaVersion":2}"#);
    assert!(
        cache
            .verify_consistency(next_gen)
            .expect("verify")
            .is_empty()
    );
}
