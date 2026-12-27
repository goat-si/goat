//! Wave 18-R Lane R-18A Neon x Neon C-Gate Round 1 regression tests:
//! - P0-1: Causal durability of `set_card_sync_cursor` during `Quiescing` & after dropped card writes.
//! - P1-1: Two-state v2->v3 migration sentinel (`"in_progress"` resume + `"done"` anti-resurrection).
//! - P1-2: `get_shell_cards` read error during dirty flush never clobbers v3 rows or poisons `synthetic_only`.
//! - P1-4: Validation parity between `CardIndexes` and SQLite v3 (`prepare_sync_env_v3_records`).
//! - P1-5: Orphaned chunked-cursor nonce discovery & purge on next write.
//! - P2-2 / P2-3: Explicit `hydrate_card_indexes()` queue drain + `pinnedAt` & compound `running`/`needs_you`.

use std::sync::Arc;

use goat2_client_core::pipeline::types::ParsedShellCard;
use serde_json::json;

use crate::cache::{
    CacheReadClass, CacheWriteClass, ConversationCache, default_conversation_cache_config,
};
use crate::cache_shell_ffi::{CacheShellHandle, FfiShellCard, default_cache_shell_config};
use crate::native_client_ffi::{
    FfiNativeClientConfig, NativeClientHandle, default_native_client_config,
    default_root_cards_page_query,
};
use crate::shell_store_ffi::{FfiCacheKvEntry, FfiCardQueryFilter, FfiShellCardRecord};

use super::super::pipeline::MegazordInner;
use super::v3_store::prepare_sync_env_v3_records;

fn test_handle_at(conv_path: &std::path::Path) -> Arc<NativeClientHandle> {
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("new handle")
}

#[test]
fn r18a_cgate_p0_1_cursor_refused_during_resign_and_after_dropped_card_persist() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let handle = test_handle_at(&conv_path);

    let epoch = handle
        .attach_socket("env-p0".into(), "sock-p0".into(), 100)
        .expect("attach")
        .attachment_epoch;

    // 1. Baseline commit succeeds while Active.
    handle
        .ingest_raw_frame(
            "env-p0".into(),
            "sock-p0".into(),
            epoch,
            json!({
                "type": "card_changed",
                "subId": "s1",
                "card": {"id": "thr-base", "title": "Base", "status": "idle", "updatedAtMs": 1_000}
            })
            .to_string(),
            200,
        )
        .expect("ingest base");
    handle
        .set_card_sync_cursor("env-p0".into(), r#"{"seq":1}"#.into())
        .expect("baseline cursor commit");

    // 2. Enter `will_resign_active` (Quiescing): cursor advance MUST be refused, and a card_changed
    //    arriving while paused marks `env-p0` persist-dirty!
    handle.will_resign_active(250).expect("will_resign_active");
    let resign_err = handle.set_card_sync_cursor("env-p0".into(), r#"{"seq":2}"#.into());
    assert!(
        resign_err.is_err(),
        "set_card_sync_cursor must fail during will_resign_active / Quiescing"
    );
    assert_eq!(
        handle
            .get_card_sync_cursor("env-p0".into())
            .expect("get baseline"),
        Some(r#"{"seq":1}"#.to_owned()),
        "rejected cursor write must preserve the earlier durable cursor"
    );

    handle
        .ingest_raw_frame(
            "env-p0".into(),
            "sock-p0".into(),
            epoch,
            json!({
                "type": "card_changed",
                "subId": "s1",
                "card": {"id": "thr-dropped", "title": "Dropped", "status": "idle", "updatedAtMs": 2_000}
            })
            .to_string(),
            300,
        )
        .expect("ingest while resigning");

    // 3. Resume writes: cursor advance MUST STILL be refused because `thr-dropped` was never
    //    persisted to SQLite!
    handle.resume_writes(400).expect("resume_writes");
    let dirty_err = handle.set_card_sync_cursor("env-p0".into(), r#"{"seq":3}"#.into());
    assert!(
        dirty_err.is_err(),
        "set_card_sync_cursor must refuse to advance past a dropped card write"
    );
    assert_eq!(
        handle
            .get_card_sync_cursor("env-p0".into())
            .expect("get still baseline"),
        Some(r#"{"seq":1}"#.to_owned())
    );

    // 4. A clean full `cards` resync (SyncEnvironmentCards) heals SQLite and clears the fence so
    //    subsequent cursor advances succeed again!
    handle
        .ingest_raw_frame(
            "env-p0".into(),
            "sock-p0".into(),
            epoch,
            json!({
                "type": "cards",
                "subId": "s1",
                "cards": [
                    {"id": "thr-base", "title": "Base", "status": "idle", "updatedAtMs": 1_000},
                    {"id": "thr-dropped", "title": "Healed", "status": "idle", "updatedAtMs": 2_500}
                ]
            })
            .to_string(),
            500,
        )
        .expect("full resync");
    handle
        .set_card_sync_cursor("env-p0".into(), r#"{"seq":4}"#.into())
        .expect("cursor commit succeeds after clean full resync");
    assert_eq!(
        handle
            .get_card_sync_cursor("env-p0".into())
            .expect("get healed cursor"),
        Some(r#"{"seq":4}"#.to_owned())
    );
}

#[test]
fn r18a_cgate_p1_1_v2_migration_resumes_in_progress_and_prevents_stale_resurrection() {
    // Subcase A: Interrupted migration (`"in_progress"` sentinel + partial v3 row) MUST resume and
    // import remaining v2 rows on next cold start, then flip sentinel to `"done"`.
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("conversations.sqlite");
        let conv_str = conv_path.to_string_lossy().into_owned();

        {
            let legacy_v2 = CacheShellHandle::from_conversations_path(
                conv_str.clone(),
                default_cache_shell_config(),
            )
            .expect("v2");
            let g = legacy_v2.generation();
            legacy_v2
                .cards_upsert(
                    g,
                    CacheWriteClass::Essential,
                    vec![
                        FfiShellCard {
                            environment_id: "env-m".into(),
                            thread_id: "thr-1".into(),
                            kind: "thread".into(),
                            title: "One".into(),
                            subtitle: String::new(),
                            project_id: "p".into(),
                            status: "idle".into(),
                            owned: true,
                            unread_count: 0,
                            sort_ts_ms: 100,
                            json_blob: r#"{"id":"thr-1"}"#.into(),
                        },
                        FfiShellCard {
                            environment_id: "env-m".into(),
                            thread_id: "thr-2".into(),
                            kind: "thread".into(),
                            title: "Two".into(),
                            subtitle: String::new(),
                            project_id: "p".into(),
                            status: "needs_you".into(),
                            owned: true,
                            unread_count: 1,
                            sort_ts_ms: 200,
                            json_blob: r#"{"id":"thr-2","isRunning":true,"pinnedAt":1700000000000}"#
                                .into(),
                        },
                    ],
                )
                .expect("seed v2");
            let _ = legacy_v2.shutdown();
        }
        {
            let conv = ConversationCache::new(conv_str, default_conversation_cache_config())
                .expect("conv");
            let g = conv.generation();
            conv.upsert_shell_cards(
                g,
                CacheWriteClass::Essential,
                vec![FfiShellCardRecord {
                    machine_id: "env-m".into(),
                    thread_id: "thr-1".into(),
                    project_id: "p".into(),
                    parent_thread_id: None,
                    title: "One".into(),
                    status: "idle".into(),
                    running: false,
                    needs_you: false,
                    archived: false,
                    updated_at_ms: 100,
                    card_seq: 0,
                    payload: br#"{"id":"thr-1"}"#.to_vec(),
                    launcher_key: None,
                    is_root: true,
                    priority_flags: 0,
                }],
            )
            .expect("seed partial page 1");
            conv.put_kv(
                g,
                CacheWriteClass::Essential,
                FfiCacheKvEntry {
                    key: "goat2:v3_shell_migrated_from_v2".into(),
                    value: b"in_progress".to_vec(),
                    version: 1,
                    updated_at_ms: 100,
                    expires_at_ms: None,
                },
            )
            .expect("write in_progress sentinel");
            let _ = conv.shutdown();
        }

        let handle = test_handle_at(&conv_path);
        let summary = handle.shell_summary_counts().expect("summary");
        assert_eq!(
            summary.total_cards, 2,
            "interrupted in_progress v2 migration must resume and import thr-2"
        );
        // P2-3 check: `thr-2` had `isRunning: true`, `status: needs_you`, and `pinnedAt`!
        let page = handle
            .query_root_cards_page(default_root_cards_page_query())
            .expect("query migrated");
        let thr2 = page
            .cards
            .iter()
            .find(|c| c.thread_id == "thr-2")
            .expect("thr-2 present");
        assert!(thr2.running, "v2 -> v3 must preserve compound isRunning");
        assert!(thr2.needs_you, "v2 -> v3 must preserve needs_you");
        assert_ne!(
            thr2.priority_flags & goat2_client_cache::PRIORITY_FLAG_PINNED,
            0,
            "v2 -> v3 must map pinnedAt to PRIORITY_FLAG_PINNED"
        );
        let sentinel = handle
            .conversation_cache()
            .get_kv(
                handle.conversation_cache().generation(),
                CacheReadClass::Required,
                "goat2:v3_shell_migrated_from_v2".into(),
                None,
            )
            .expect("get sentinel")
            .expect("sentinel present");
        assert_eq!(sentinel.value, b"done");
        let _ = handle.shutdown(300);
    }

    // Subcase B: Existing v3 user with stale `shell-store.sqlite` seals `"done"` on first open so
    // clearing all v3 cards later NEVER resurrects stale v2 cards on restart.
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("conversations.sqlite");
        let conv_str = conv_path.to_string_lossy().into_owned();

        {
            let legacy_v2 = CacheShellHandle::from_conversations_path(
                conv_str.clone(),
                default_cache_shell_config(),
            )
            .expect("v2");
            let g = legacy_v2.generation();
            legacy_v2
                .cards_upsert(
                    g,
                    CacheWriteClass::Essential,
                    vec![FfiShellCard {
                        environment_id: "env-x".into(),
                        thread_id: "thr-stale-v2".into(),
                        kind: "thread".into(),
                        title: "Stale V2".into(),
                        subtitle: String::new(),
                        project_id: "p".into(),
                        status: "idle".into(),
                        owned: true,
                        unread_count: 0,
                        sort_ts_ms: 50,
                        json_blob: r#"{"id":"thr-stale-v2"}"#.into(),
                    }],
                )
                .expect("seed stale v2");
            let _ = legacy_v2.shutdown();
        }
        {
            let conv = ConversationCache::new(conv_str, default_conversation_cache_config())
                .expect("conv");
            let g = conv.generation();
            conv.upsert_shell_cards(
                g,
                CacheWriteClass::Essential,
                vec![FfiShellCardRecord {
                    machine_id: "env-x".into(),
                    thread_id: "thr-live-v3".into(),
                    project_id: "p".into(),
                    parent_thread_id: None,
                    title: "Live V3".into(),
                    status: "idle".into(),
                    running: false,
                    needs_you: false,
                    archived: false,
                    updated_at_ms: 500,
                    card_seq: 0,
                    payload: br#"{"id":"thr-live-v3"}"#.to_vec(),
                    launcher_key: None,
                    is_root: true,
                    priority_flags: 0,
                }],
            )
            .expect("seed v3");
            let _ = conv.shutdown();
        }

        // Open #1 sees existing v3 data -> seals `"done"` without importing `thr-stale-v2`.
        {
            let handle = test_handle_at(&conv_path);
            let sum = handle.shell_summary_counts().expect("sum");
            assert_eq!(sum.total_cards, 1);
            let cg = handle.conversation_cache().generation();
            handle
                .conversation_cache()
                .clear_all_shell_cards(cg, CacheWriteClass::Essential)
                .expect("clear v3");
            let _ = handle.shutdown(300);
        }

        // Open #2 after v3 cleared -> MUST stay 0 (stale v2 NEVER resurrected!).
        let handle2 = test_handle_at(&conv_path);
        assert_eq!(
            handle2.shell_summary_counts().expect("sum2").total_cards,
            0,
            "sealed sentinel must prevent stale v2 resurrection after v3 clear"
        );
        let _ = handle2.shutdown(300);
    }

    // Subcase C: Brand-new install streams a live delta (creating the v2 mirror file), then
    // `cards_reset` clears v3, then restart -> mirror file MUST NEVER resurrect stale cards!
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("conversations.sqlite");
        {
            let handle = test_handle_at(&conv_path);
            let epoch = handle
                .attach_socket("env-mir".into(), "sock-mir".into(), 100)
                .expect("attach")
                .attachment_epoch;
            handle
                .ingest_raw_frame(
                    "env-mir".into(),
                    "sock-mir".into(),
                    epoch,
                    json!({
                        "type": "text_append",
                        "threadId": "thr-mir",
                        "itemId": "it-1",
                        "delta": "streaming"
                    })
                    .to_string(),
                    200,
                )
                .expect("stream delta");
            let _ = handle.flush_coalesced(300).expect("flush");
            let _ = handle.shell_summary_counts().expect("drain mirror write");
            let cg = handle.conversation_cache().generation();
            handle
                .conversation_cache()
                .clear_all_shell_cards(cg, CacheWriteClass::Essential)
                .expect("clear v3");
            let _ = handle.shutdown(300);
        }
        let handle2 = test_handle_at(&conv_path);
        assert_eq!(
            handle2.shell_summary_counts().expect("sum3").total_cards,
            0,
            "fresh install mirror file must seal sentinel and never resurrect after clear"
        );
        let _ = handle2.shutdown(300);
    }
}

#[test]
fn r18a_cgate_p1_2_dirty_flush_read_error_does_not_poison_synthetic_only_or_clobber() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

    // Seed an authoritative v3 card with rich lineage & project_id.
    let cg = inner.conversation_cache.generation();
    inner
        .conversation_cache
        .upsert_shell_cards(
            cg,
            CacheWriteClass::Essential,
            vec![FfiShellCardRecord {
                machine_id: "env-ro".into(),
                thread_id: "thr-auth".into(),
                project_id: "proj-keep".into(),
                parent_thread_id: Some("thr-parent".into()),
                title: "Authoritative".into(),
                status: "running".into(),
                running: true,
                needs_you: false,
                archived: false,
                updated_at_ms: 1_000,
                card_seq: 0,
                payload: br#"{"id":"thr-auth","projectId":"proj-keep"}"#.to_vec(),
                launcher_key: Some("env-ro:thr-parent".into()),
                is_root: false,
                priority_flags: goat2_client_cache::PRIORITY_FLAG_RUNNING,
            }],
        )
        .expect("seed authoritative v3");

    // Queue a dirty synthetic streaming card for the same thread, then shut down ONLY
    // `conversation_cache` so `get_shell_cards` returns `Err(Closed)`!
    {
        let mut rt = inner.lock_runtime().expect("rt");
        rt.insert_dirty_shell_card(
            ("env-ro".into(), "thr-auth".into()),
            FfiShellCard {
                environment_id: "env-ro".into(),
                thread_id: "thr-auth".into(),
                kind: "thread".into(),
                title: "Synthetic".into(),
                subtitle: "delta".into(),
                project_id: String::new(),
                status: "running".into(),
                owned: true,
                unread_count: 0,
                sort_ts_ms: 2_000,
                json_blob: r#"{"id":"thr-auth","synthetic":true}"#.into(),
            },
        );
    }
    let _ = inner.conversation_cache.shutdown();

    let flush_res = inner
        .flush_dirty_shell_cards_for_epoch_locked(None)
        .expect("requeue without panic");
    assert_eq!(flush_res, 0);
    assert!(
        !inner
            .shell_cache
            .shell_write_queue()
            .is_synthetic_only("env-ro", "thr-auth"),
        "failed get_shell_cards lookup must NEVER poison synthetic_only for an authoritative card"
    );
    assert!(
        inner
            .lock_runtime()
            .expect("rt")
            .dirty_shell_cards
            .contains_key(&("env-ro".into(), "thr-auth".into())),
        "failed dirty flush must re-queue epoch-current dirty card for retry"
    );
    assert!(
        inner
            .set_card_sync_cursor_internal("env-ro", r#"{"seq":9}"#.into())
            .is_err(),
        "set_card_sync_cursor must refuse while dirty cards failed to flush"
    );
}

#[test]
fn r18a_cgate_p1_4_validation_parity_rejects_mismatched_env_and_empty_kind_filter() {
    let valid_card = ParsedShellCard {
        environment_id: Some("env-a".into()),
        thread_id: "thr-1".into(),
        kind: "thread".into(),
        title: "Ok".into(),
        subtitle: String::new(),
        project_id: String::new(),
        status: "idle".into(),
        owned: true,
        unread_count: 0,
        sort_ts_ms: Some(1_000),
        is_running: false,
        needs_you: false,
        is_archived: false,
        is_pinned: false,
        parent_thread_id: None,
        launcher_key: None,
        json_blob: r#"{"id":"thr-1"}"#.into(),
    };
    let mismatched_card = ParsedShellCard {
        environment_id: Some("env-other".into()),
        ..valid_card.clone()
    };

    assert!(
        prepare_sync_env_v3_records("", &None, std::slice::from_ref(&valid_card), 1_000).is_none()
    );
    assert!(
        prepare_sync_env_v3_records(
            "env-a",
            &Some(String::new()),
            std::slice::from_ref(&valid_card),
            1_000
        )
        .is_none()
    );
    assert!(
        prepare_sync_env_v3_records(
            "env-a",
            &None,
            &[valid_card.clone(), mismatched_card],
            1_000
        )
        .is_none()
    );
    let ok = prepare_sync_env_v3_records("env-a", &Some("thread".into()), &[valid_card], 1_000)
        .expect("valid batch accepted");
    assert_eq!(ok.len(), 1);
}

#[test]
fn r18a_cgate_p1_5_orphaned_chunked_cursor_nonces_purged_and_p2_2_hydrate_drains_queue() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let handle = test_handle_at(&conv_path);

    // 1. P1-5: Plant orphaned nonce index + orphaned chunk rows (simulating a crash mid-write
    //    before manifest swap) and verify the next chunked cursor write cleans them all up!
    let cg = handle.conversation_cache().generation();
    let orphan_nonce_key = "goat2:card_sync_cursor_nonce:7:env-orp:0000000000000042".to_owned();
    let orphan_chunk_key =
        "goat2:card_sync_cursor_chunk:7:env-orp:0000000000000042:000000".to_owned();
    handle
        .conversation_cache()
        .put_kv(
            cg,
            CacheWriteClass::Essential,
            FfiCacheKvEntry {
                key: orphan_nonce_key.clone(),
                value: Vec::new(),
                version: 2,
                updated_at_ms: 100,
                expires_at_ms: None,
            },
        )
        .expect("plant orphan nonce");
    handle
        .conversation_cache()
        .put_kv(
            cg,
            CacheWriteClass::Essential,
            FfiCacheKvEntry {
                key: orphan_chunk_key.clone(),
                value: vec![b'x'; 4096],
                version: 2,
                updated_at_ms: 100,
                expires_at_ms: None,
            },
        )
        .expect("plant orphan chunk");

    let big_cursor = "a".repeat(1_050_000);
    handle
        .set_card_sync_cursor("env-orp".into(), big_cursor.clone())
        .expect("write chunked cursor");
    assert_eq!(
        handle.get_card_sync_cursor("env-orp".into()).expect("read"),
        Some(big_cursor)
    );
    assert!(
        handle
            .conversation_cache()
            .get_kv(cg, CacheReadClass::Required, orphan_chunk_key, None)
            .expect("check orphan chunk")
            .is_none(),
        "orphaned chunked cursor rows must be purged on next chunked write"
    );
    assert!(
        handle
            .conversation_cache()
            .get_kv(cg, CacheReadClass::Required, orphan_nonce_key, None)
            .expect("check orphan nonce")
            .is_none(),
        "orphaned nonce index row must be purged on next chunked write"
    );

    // 2. P2-2 + P2-3: Ingest a card with `pinnedAt` + `card_changed` and immediately call
    //    explicit `hydrate_card_indexes()` -> drains `shell_write_queue` first, preserving the
    //    fresh card & pinned priority flag!
    let epoch = handle
        .attach_socket("env-orp".into(), "sock-orp".into(), 100)
        .expect("attach")
        .attachment_epoch;
    handle
        .ingest_raw_frame(
            "env-orp".into(),
            "sock-orp".into(),
            epoch,
            json!({
                "type": "card_changed",
                "subId": "s1",
                "card": {
                    "id": "thr-pinned",
                    "title": "Pinned Card",
                    "status": "idle",
                    "pinnedAt": 1700000000000u64,
                    "updatedAtMs": 9_000
                }
            })
            .to_string(),
            200,
        )
        .expect("ingest pinned card");

    let hydrated = handle
        .hydrate_card_indexes()
        .expect("explicit hydrate_card_indexes");
    assert_eq!(hydrated, 1);
    let page = handle
        .card_indexes()
        .query_cards(FfiCardQueryFilter::default(), None, 10)
        .expect("query card_indexes");
    assert_eq!(page.cards.len(), 1);
    assert_eq!(page.cards[0].thread_id, "thr-pinned");
    assert_ne!(
        page.cards[0].priority_flags & goat2_client_cache::PRIORITY_FLAG_PINNED,
        0,
        "parsed_card_to_index_record must set PRIORITY_FLAG_PINNED for pinnedAt"
    );
}

#[test]
fn single_pass_card_parsing_extracts_pinned_and_lineage_without_reparsing_json_blob() {
    use super::parser::parse_pipeline_frame_single_pass;
    use super::v3_store::parsed_card_to_index_record;
    use goat2_client_core::pipeline::types::ParsedPipelineFrame;

    let frame = json!({
        "type": "cards",
        "cards": [
            {
                "id": "child-1",
                "title": "Child",
                "status": "idle",
                "pinnedAt": "2026-12-26T00:00:00Z",
                "launchedBy": { "threadId": "parent-1", "environmentId": "env-host" },
                "updatedAtMs": 500
            },
            {
                "id": "child-2",
                "title": "Child 2",
                "status": "idle",
                "pinned": true,
                "launchedBy": "goat2-remote:node%2Da:root-9",
                "updatedAtMs": 600
            }
        ]
    })
    .to_string();

    let ParsedPipelineFrame::CardsSnapshot { cards, .. } = parse_pipeline_frame_single_pass(&frame)
    else {
        panic!("expected CardsSnapshot");
    };
    assert_eq!(cards.len(), 2);
    assert!(cards[0].is_pinned);
    assert_eq!(cards[0].parent_thread_id.as_deref(), Some("parent-1"));
    assert_eq!(cards[0].launcher_key.as_deref(), Some("env-host:parent-1"));
    assert!(cards[1].is_pinned);
    assert_eq!(
        cards[1].parent_thread_id.as_deref(),
        Some("goat2-remote:node%2Da:root-9")
    );
    assert_eq!(
        cards[1].launcher_key.as_deref(),
        Some("goat2-remote:node-a:root-9")
    );

    // Strip json_blob to `{}` to prove parsed_card_to_index_record never re-parses JSON!
    let mut stripped = cards[0].clone();
    stripped.json_blob = "{}".to_owned();
    let rec = parsed_card_to_index_record(&stripped, "env-a", 100);
    assert_ne!(
        rec.priority_flags & goat2_client_cache::PRIORITY_FLAG_PINNED,
        0
    );
    assert_eq!(rec.parent_thread_id.as_deref(), Some("parent-1"));
    assert_eq!(rec.launcher_key.as_deref(), Some("env-host:parent-1"));
    assert!(!rec.is_root);
}
