//! Wave 18-R Lane R-18A Deliverables 1–3 verification tests:
//! 1. SQLite v3 `shell_store` persistence (`query_root_cards_page`, O(1) `shell_summary_counts`,
//!    zero dual-write to v2 `shell_cache`, backwards-compatible v2 -> v3 cold-start migration).
//! 2. Cold-start `CardIndexes` hydration across handle restart before network sync.
//! 3. Unbounded SQLite `card_sync_cursor` KV (10,000-card / >512 KiB / >1 MiB cursor round-trip).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::cache::{CacheReadClass, CacheWriteClass, default_conversation_cache_config};
use crate::cache_shell_ffi::{CacheShellHandle, FfiShellCard, default_cache_shell_config};
use crate::native_client_ffi::{
    FfiNativeClientConfig, FfiRootCardsPageQuery, NativeClientHandle, default_native_client_config,
    default_root_cards_page_query,
};
use crate::shell_store_ffi::FfiCardQueryFilter;

fn test_handle_at(conv_path: &std::path::Path) -> Arc<NativeClientHandle> {
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("new handle")
}

#[test]
fn r18a_v3_shell_store_indexed_root_priority_search_materialized_counts_and_zero_dual_write() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let handle = test_handle_at(&conv_path);

    let e1 = handle
        .attach_socket("env-mac".into(), "sock-mac".into(), 100)
        .expect("attach env-mac")
        .attachment_epoch;
    let e2 = handle
        .attach_socket("env-linux".into(), "sock-linux".into(), 105)
        .expect("attach env-linux")
        .attachment_epoch;

    handle
        .ingest_raw_frame(
            "env-mac".into(),
            "sock-mac".into(),
            e1,
            json!({
                "type": "cards",
                "subId": "s-mac",
                "cards": [
                    {
                        "id": "root-urgent",
                        "title": "검색 성능 개선",
                        "projectId": "proj-core",
                        "status": "needs_you",
                        "openAsks": 2,
                        "updatedAtMs": 5_000
                    },
                    {
                        "id": "root-idle",
                        "title": "Deploy Release Pipeline",
                        "projectId": "proj-core",
                        "status": "idle",
                        "updatedAtMs": 4_000
                    },
                    {
                        "id": "root-ui",
                        "title": "Sidebar Polish",
                        "projectId": "proj-ui",
                        "status": "running",
                        "updatedAtMs": 4_500
                    },
                    {
                        "id": "child-1",
                        "title": "Subagent Benchmark",
                        "projectId": "proj-core",
                        "launchedBy": { "threadId": "root-urgent", "environmentId": "env-mac" },
                        "status": "running",
                        "updatedAtMs": 4_900
                    },
                    {
                        "id": "child-2",
                        "title": "Subagent Review",
                        "projectId": "proj-core",
                        "launchedBy": { "threadId": "root-urgent", "environmentId": "env-mac" },
                        "status": "needs_you",
                        "openAsks": 1,
                        "updatedAtMs": 4_800
                    },
                    {
                        "id": "root-archived",
                        "title": "Old Archived Root",
                        "projectId": "proj-ui",
                        "archived": true,
                        "updatedAtMs": 6_000
                    }
                ]
            })
            .to_string(),
            200,
        )
        .expect("ingest env-mac");

    handle
        .ingest_raw_frame(
            "env-linux".into(),
            "sock-linux".into(),
            e2,
            json!({
                "type": "cards",
                "subId": "s-linux",
                "cards": [
                    {
                        "id": "linux-root",
                        "title": "Linux Build Runner",
                        "projectId": "proj-ci",
                        "status": "idle",
                        "updatedAtMs": 4_200
                    }
                ]
            })
            .to_string(),
            210,
        )
        .expect("ingest env-linux");

    // 1. O(1) materialized summary counts: machines, launchers, projects!
    let summary = handle.shell_summary_counts().expect("shell_summary_counts");
    assert_eq!(summary.total_cards, 6);
    assert_eq!(summary.archived_cards, 1);
    assert_eq!(summary.total_roots, 4);
    assert_eq!(summary.total_running, 2);
    assert_eq!(summary.total_needs_you, 2);
    assert_eq!(summary.machines.len(), 2);
    assert_eq!(summary.launchers.len(), 1);
    assert_eq!(summary.launchers[0].launcher_key, "env-mac:root-urgent");
    assert_eq!(summary.launchers[0].total_cards, 2);
    assert_eq!(summary.launchers[0].needs_you_cards, 1);
    assert_eq!(summary.launchers[0].running_cards, 1);
    assert_eq!(summary.projects.len(), 3);
    assert!(
        summary
            .projects
            .iter()
            .any(|p| p.machine_id == "env-mac" && p.project_id == "proj-core" && p.root_cards == 2)
    );

    // 2. Indexed root_only + keyset cursor pagination (limit = 2).
    let mut q = default_root_cards_page_query();
    q.limit = 2;
    let page1 = handle.query_root_cards_page(q.clone()).expect("page 1");
    assert_eq!(
        page1
            .cards
            .iter()
            .map(|c| c.thread_id.as_str())
            .collect::<Vec<_>>(),
        vec!["root-urgent", "root-ui"]
    );
    assert!(page1.has_more);
    assert!(page1.next_cursor.is_some());

    q.cursor = page1.next_cursor;
    let page2 = handle.query_root_cards_page(q).expect("page 2");
    assert_eq!(
        page2
            .cards
            .iter()
            .map(|c| c.thread_id.as_str())
            .collect::<Vec<_>>(),
        vec!["linux-root", "root-idle"]
    );
    assert!(!page2.has_more);

    // 3. priority_only + root_only filter hits partial index.
    let priority_roots = handle
        .query_root_cards_page(FfiRootCardsPageQuery {
            root_only: Some(true),
            priority_only: Some(true),
            archived: Some(false),
            limit: 20,
            ..default_root_cards_page_query()
        })
        .expect("priority roots");
    assert_eq!(
        priority_roots
            .cards
            .iter()
            .map(|c| c.thread_id.as_str())
            .collect::<Vec<_>>(),
        vec!["root-urgent", "root-ui"]
    );

    // 4. launcher_key folded children sorted active-first (needs_you rank 0 before running rank 1!).
    let launcher_page = handle
        .query_root_cards_page(FfiRootCardsPageQuery {
            root_only: None,
            launcher_key: Some("env-mac:root-urgent".into()),
            archived: Some(false),
            limit: 20,
            ..default_root_cards_page_query()
        })
        .expect("launcher children");
    assert_eq!(
        launcher_page
            .cards
            .iter()
            .map(|c| c.thread_id.as_str())
            .collect::<Vec<_>>(),
        vec!["child-2", "child-1"]
    );

    // 5. 2-char Korean CJK bigram FTS5 search + project_key filter!
    let cjk_hits = handle
        .query_root_cards_page(FfiRootCardsPageQuery {
            environment_id: Some("env-mac".into()),
            project_key: Some("proj-core".into()),
            root_only: Some(true),
            archived: Some(false),
            search: Some("검색".into()),
            limit: 20,
            ..default_root_cards_page_query()
        })
        .expect("cjk search");
    assert_eq!(cjk_hits.cards.len(), 1);
    assert_eq!(cjk_hits.cards[0].thread_id, "root-urgent");

    // 6. Dual SQLite store split KILLED: legacy v2 `shell_cache` was never opened!
    assert_eq!(
        handle.shell_cache().open_connection_count(),
        0,
        "fresh v3 thread sync must never even open legacy v2 shell-store.sqlite"
    );
}

#[test]
fn r18a_v2_shell_store_migrates_seamlessly_to_v3_and_hydrates_card_indexes_on_cold_start() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let conv_str = conv_path.to_string_lossy().into_owned();

    // 1. Pre-populate a legacy v2 `shell-store.sqlite` (as shipped in Build 17) with ZERO
    //    `conversations.sqlite` file yet!
    {
        let legacy_v2 = CacheShellHandle::from_conversations_path(
            conv_str.clone(),
            default_cache_shell_config(),
        )
        .expect("legacy v2 handle");
        let g = legacy_v2.generation();
        legacy_v2
            .cards_upsert(
                g,
                CacheWriteClass::Essential,
                vec![
                    FfiShellCard {
                        environment_id: "env-legacy".into(),
                        thread_id: "thr-v2-root".into(),
                        kind: "thread".into(),
                        title: "Legacy Root".into(),
                        subtitle: "hello".into(),
                        project_id: "proj-v2".into(),
                        status: "needs_you".into(),
                        owned: true,
                        unread_count: 1,
                        sort_ts_ms: 9_000,
                        json_blob: r#"{"id":"thr-v2-root","title":"Legacy Root","pinned":true}"#
                            .into(),
                    },
                    FfiShellCard {
                        environment_id: "env-legacy".into(),
                        thread_id: "thr-v2-child".into(),
                        kind: "thread".into(),
                        title: "Legacy Child".into(),
                        subtitle: String::new(),
                        project_id: "proj-v2".into(),
                        status: "running".into(),
                        owned: true,
                        unread_count: 0,
                        sort_ts_ms: 8_500,
                        json_blob: r#"{"id":"thr-v2-child","launchedBy":{"threadId":"thr-v2-root","environmentId":"env-legacy"}}"#.into(),
                    },
                    FfiShellCard {
                        environment_id: "env-legacy".into(),
                        thread_id: "bot:main".into(),
                        kind: "bot".into(),
                        title: "GOAT Bot".into(),
                        subtitle: String::new(),
                        project_id: String::new(),
                        status: "idle".into(),
                        owned: true,
                        unread_count: 0,
                        sort_ts_ms: 8_000,
                        json_blob: r#"{"botId":"main"}"#.into(),
                    },
                ],
            )
            .expect("seed v2 cards");
        let rep = legacy_v2.shutdown();
        assert_eq!(rep.open_connections_after, 0);
    }

    // 2. Open fresh `NativeClientHandle`: must automatically migrate v2 thread cards into SQLite
    //    v3 `shell_store` (skipping `bot:` rows) AND hydrate `card_indexes()` immediately!
    {
        let handle = test_handle_at(&conv_path);
        let idx_summary = handle
            .card_indexes()
            .shell_summary()
            .expect("hydrated card_indexes summary");
        assert_eq!(idx_summary.total_cards, 2);
        assert_eq!(idx_summary.total_roots, 1);
        assert_eq!(idx_summary.total_needs_you, 1);
        assert_eq!(idx_summary.total_running, 1);
        assert_eq!(idx_summary.launchers.len(), 1);
        assert_eq!(idx_summary.projects.len(), 1);

        let roots = handle
            .query_root_cards_page(default_root_cards_page_query())
            .expect("v3 root query");
        assert_eq!(roots.cards.len(), 1);
        assert_eq!(roots.cards[0].thread_id, "thr-v2-root");

        // Deleting migrated cards and restarting must NOT re-import from v2 (sentinel held!).
        let conv_gen = handle.conversation_cache().generation();
        handle
            .conversation_cache()
            .clear_all_shell_cards(conv_gen, CacheWriteClass::Essential)
            .expect("clear v3");
        let rep = handle.shutdown(500).expect("shutdown");
        assert!(rep.safe_to_suspend);
    }

    let handle_after = test_handle_at(&conv_path);
    let after_summary = handle_after
        .shell_summary_counts()
        .expect("summary after sentinel");
    assert_eq!(
        after_summary.total_cards, 0,
        "v2 migration sentinel must prevent re-importing cleared v3 cards on subsequent cold starts"
    );
}

#[test]
fn r18a_cold_start_card_indexes_hydration_serves_the_200_newest_roots_of_2000_cards_across_restart()
{
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");

    // 1. Seed 2,000 cards (1,500 roots + 500 folded children) and cleanly shut down handle #1.
    {
        let handle = test_handle_at(&conv_path);
        let epoch = handle
            .attach_socket("env-fleet".into(), "sock-fleet".into(), 100)
            .expect("attach")
            .attachment_epoch;
        let cards: Vec<serde_json::Value> = (0..2_000u64)
            .map(|i| {
                if i < 1_500 {
                    json!({
                        "id": format!("thr-root-{i:04}"),
                        "title": format!("Root Thread {i}"),
                        "projectId": format!("proj-{}", i % 10),
                        "status": if i % 100 == 0 { "needs_you" } else { "idle" },
                        "updatedAtMs": 10_000 + i
                    })
                } else {
                    let parent = i - 1_500;
                    json!({
                        "id": format!("thr-child-{i:04}"),
                        "title": format!("Child Worker {i}"),
                        "projectId": format!("proj-{}", parent % 10),
                        "launchedBy": { "threadId": format!("thr-root-{parent:04}"), "environmentId": "env-fleet" },
                        "status": "running",
                        "updatedAtMs": 20_000 + i
                    })
                }
            })
            .collect();
        handle
            .ingest_raw_frame(
                "env-fleet".into(),
                "sock-fleet".into(),
                epoch,
                json!({
                    "type": "cards",
                    "subId": "s-fleet",
                    "cards": cards
                })
                .to_string(),
                200,
            )
            .expect("ingest 2k cards");
        let summary = handle
            .shell_summary_counts()
            .expect("drain via shell_summary_counts");
        assert_eq!(summary.total_cards, 2_000);
        assert_eq!(summary.total_roots, 1_500);
        let rep = handle.shutdown(300).expect("shutdown");
        assert!(rep.safe_to_suspend);
    }

    // 2. Cold-start handle #2 (ZERO sockets, ZERO network sync): `card_indexes()` is ALREADY
    //    hydrated and serves instant root pages + O(1) counts!
    let handle2 = test_handle_at(&conv_path);
    let idx = handle2.card_indexes();
    let t_query = Instant::now();
    let hydrated_summary = idx.shell_summary().expect("instant shell_summary");
    let first_page = idx
        .query_cards(
            FfiCardQueryFilter {
                root_only: Some(true),
                archived: Some(false),
                ..FfiCardQueryFilter::default()
            },
            None,
            60,
        )
        .expect("instant root page");
    let query_elapsed = t_query.elapsed();

    // The 500 running children are newer than every root, and must not take the places of the list's own rows.
    assert_eq!(hydrated_summary.total_cards, 200);
    assert_eq!(hydrated_summary.total_roots, 200);
    assert_eq!(hydrated_summary.total_running, 0);
    assert_eq!(hydrated_summary.total_needs_you, 2);
    assert_eq!(hydrated_summary.projects.len(), 10);
    assert_eq!(first_page.cards.len(), 60);
    assert!(first_page.has_more);
    assert_eq!(first_page.cards[0].thread_id, "thr-root-1499");
    assert!(
        query_elapsed < Duration::from_millis(50),
        "cold-start hydrated CardIndexes query must be instant: {query_elapsed:?}"
    );
}

#[test]
fn r18a_unbounded_sqlite_cursor_kv_round_trips_10000_card_cursor_without_512kib_cap() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");

    // Build a realistic >1.2 MiB cursor JSON representing a 21-host / 10,000-card fleet
    // (exceeds BOTH the old 512 KiB flat-file cap AND the 1 MiB single KV value cap!).
    let mut remote_entries = serde_json::Map::with_capacity(10_000);
    for i in 0..10_000u64 {
        remote_entries.insert(
            format!("host-{:02}:thr-{i:05}", i % 21),
            json!({
                "epoch": format!("ep-2026-12-21-{:02}", i % 21),
                "seq": 100_000 + i,
                "digest": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            }),
        );
    }
    let huge_cursor = json!({
        "epoch": "ep-hub-master",
        "seq": 999_999,
        "remote": remote_entries
    })
    .to_string();
    assert!(
        huge_cursor.len() > 1_200_000,
        "test cursor must exceed 1 MiB (got {} bytes)",
        huge_cursor.len()
    );

    // 1. Persist cards + huge cursor + sibling-prefix env cursor, then shut down cleanly.
    {
        let handle = test_handle_at(&conv_path);
        let epoch = handle
            .attach_socket("env:hub".into(), "sock-hub".into(), 100)
            .expect("attach")
            .attachment_epoch;
        // Ingest a card right before `set_card_sync_cursor` to verify causal drain ordering!
        handle
            .ingest_raw_frame(
                "env:hub".into(),
                "sock-hub".into(),
                epoch,
                json!({
                    "type": "card_changed",
                    "subId": "s-1",
                    "card": {"id": "thr-causal", "title": "Causal Card", "status": "idle", "updatedAtMs": 500}
                })
                .to_string(),
                200,
            )
            .expect("ingest card");

        handle
            .set_card_sync_cursor("env:hub".into(), huge_cursor.clone())
            .expect("set huge cursor (>1.2 MiB)");
        handle
            .set_card_sync_cursor(
                "env:hub:extra".into(),
                r#"{"epoch":"ep-extra","seq":7}"#.into(),
            )
            .expect("set prefix-adjacent cursor");

        assert_eq!(
            handle
                .get_card_sync_cursor("env:hub".into())
                .expect("get huge cursor"),
            Some(huge_cursor.clone())
        );
        let page = handle
            .query_root_cards_page(default_root_cards_page_query())
            .expect("query cards");
        assert_eq!(page.cards.len(), 1);
        assert_eq!(page.cards[0].thread_id, "thr-causal");

        let rep = handle.shutdown(400).expect("shutdown");
        assert!(rep.safe_to_suspend);
    }

    // 2. Restart handle #2: huge >1.2 MiB cursor MUST survive restart intact!
    let handle2 = test_handle_at(&conv_path);
    assert_eq!(
        handle2
            .get_card_sync_cursor("env:hub".into())
            .expect("get huge cursor after restart"),
        Some(huge_cursor)
    );
    assert_eq!(
        handle2
            .get_card_sync_cursor("env:hub:extra".into())
            .expect("get sibling prefix cursor"),
        Some(r#"{"epoch":"ep-extra","seq":7}"#.to_owned())
    );

    // 3. Overwrite huge chunked cursor with a small single-row cursor -> old chunks cleaned up!
    let small_cursor = r#"{"epoch":"ep-compact","seq":1000001}"#.to_owned();
    handle2
        .set_card_sync_cursor("env:hub".into(), small_cursor.clone())
        .expect("overwrite with small cursor");
    assert_eq!(
        handle2
            .get_card_sync_cursor("env:hub".into())
            .expect("get small cursor"),
        Some(small_cursor)
    );
    let conv_gen = handle2.conversation_cache().generation();
    let leftover_chunks = handle2
        .conversation_cache()
        .list_kv_prefix(
            conv_gen,
            CacheReadClass::Required,
            "goat2:card_sync_cursor_chunk:7:env:hub:".into(),
            None,
            None,
            100,
        )
        .expect("list leftover chunks");
    assert!(
        leftover_chunks.is_empty(),
        "overwriting chunked cursor with small cursor must delete all old chunks"
    );

    // 4. Clear `env:hub` cursor without touching prefix-adjacent `env:hub:extra`!
    handle2
        .clear_card_sync_cursor("env:hub".into())
        .expect("clear env:hub");
    assert_eq!(
        handle2
            .get_card_sync_cursor("env:hub".into())
            .expect("get cleared"),
        None
    );
    assert_eq!(
        handle2
            .get_card_sync_cursor("env:hub:extra".into())
            .expect("sibling must survive clear"),
        Some(r#"{"epoch":"ep-extra","seq":7}"#.to_owned())
    );
}
