//! Unified Rust shell store (`kv_entries` + indexed `shell_cards` + `shell_machine_counts` + FTS5):
//! v1->v2 migration, atomic delta upserts with zero-WAL no-ops, 10,000-card indexed paging & search across
//! 100 machines, O(1) `shell_summary`, and `trim_memory` preservation.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_client_cache::{
    CacheConfig, CacheWrite, CardQueryCursor, CardQueryFilter, ClientCache,
    PRIORITY_FLAG_ACTIVE_OVERRIDE, PRIORITY_FLAG_NEEDS_YOU, PRIORITY_FLAG_PINNED,
    PRIORITY_FLAG_PROVIDER_WAIT, PRIORITY_FLAG_REMOTE_DELEGATED, PRIORITY_FLAG_RUNNING,
    PRIORITY_FLAG_UNREAD, PRIORITY_FLAG_WOKE, QuiesceOutcome, ReadClass, ShellCardKey,
    ShellCardRecord, WriteClass, card_child_sort_rank, effective_priority_flags,
};

const SMALL_WAL_LIMIT: i64 = 64 * 1024;

fn wal_path(db: &Path) -> PathBuf {
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    PathBuf::from(wal)
}

fn wal_bytes(db: &Path) -> u64 {
    std::fs::metadata(wal_path(db)).map_or(0, |meta| meta.len())
}

fn wait_for_wal_at_most(db: &Path, limit: u64, after: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while wal_bytes(db) > limit {
        assert!(
            Instant::now() < deadline,
            "the -wal is still {} bytes after {after} (limit {limit})",
            wal_bytes(db)
        );
        std::thread::yield_now();
    }
}

fn sample_card(machine_idx: usize, card_idx: usize) -> ShellCardRecord {
    let machine_id = format!("machine-{machine_idx:03}");
    let thread_id = format!("thr-{card_idx:05}");
    let project_id = format!("proj-{:02}", card_idx % 10);
    let archived = (card_idx / 100) % 20 == 19; // 5 archived cards per machine across all 100 machines (500 of 10,000)
    let needs_you = (card_idx / 100).is_multiple_of(20); // 5 active needs_you cards per machine across all 100 machines (500 total)
    let running = !archived && card_idx.is_multiple_of(7);
    let title = if card_idx.is_multiple_of(50) {
        format!("Urgent deploy pipeline #{card_idx} 배포")
    } else if card_idx.is_multiple_of(17) {
        format!("Review auth token rotation #{card_idx}")
    } else {
        format!("Build task #{card_idx} on {machine_id}")
    };
    ShellCardRecord {
        machine_id,
        thread_id,
        project_id,
        parent_thread_id: card_idx
            .is_multiple_of(11)
            .then(|| format!("parent-{:03}", card_idx % 25)),
        title,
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
        updated_at_ms: 1_700_000_000_000 + (card_idx as i64) * 1_000,
        card_seq: card_idx as u64 + 1,
        payload: format!(r#"{{"seq":{card_idx}}}"#).into_bytes(),
        launcher_key: None,
        is_root: true,
        priority_flags: 0,
    }
}

#[test]
fn delta_upsert_modifies_only_changed_rows_with_bounded_wal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");
    let config = CacheConfig {
        journal_size_limit_bytes: SMALL_WAL_LIMIT,
        ..CacheConfig::default()
    };
    let cache = ClientCache::open(&db, 1, config).expect("open");

    let cards: Vec<ShellCardRecord> = (0..2_000).map(|i| sample_card(i % 20, i)).collect();
    for chunk in cards.chunks(250) {
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::UpsertShellCards {
                    cards: chunk.to_vec(),
                },
            )
            .expect("seed chunk");
    }
    wait_for_wal_at_most(&db, SMALL_WAL_LIMIT as u64, "2000 card seed");

    // Re-upserting 500 unchanged rows must write 0 WAL bytes (zero full-table rewrite).
    let wal_before = wal_bytes(&db);
    cache
        .write(
            1,
            WriteClass::Optional,
            CacheWrite::UpsertShellCards {
                cards: cards[..500].to_vec(),
            },
        )
        .expect("unchanged delta");
    assert_eq!(
        wal_bytes(&db),
        wal_before,
        "unchanged shell card delta must add 0 WAL bytes"
    );

    // Modify 3 cards and verify only those 3 change.
    let mut modified = cards[0..3].to_vec();
    for card in &mut modified {
        card.title = format!("{} [updated]", card.title);
        card.needs_you = true;
        card.archived = false;
        card.updated_at_ms += 500_000;
    }
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::UpsertShellCards {
                cards: modified.clone(),
            },
        )
        .expect("delta 3 cards");
    let page = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                search_query: Some("[updated]".into()),
                ..CardQueryFilter::default()
            },
            None,
            10,
        )
        .expect("query updated")
        .value;
    assert_eq!(page.cards.len(), 3);
    assert!(!page.has_more);

    // Delete 2 cards and verify summary & consistency stay exact.
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::DeleteShellCards {
                keys: vec![
                    ShellCardKey {
                        machine_id: modified[0].machine_id.clone(),
                        thread_id: modified[0].thread_id.clone(),
                    },
                    ShellCardKey {
                        machine_id: modified[1].machine_id.clone(),
                        thread_id: modified[1].thread_id.clone(),
                    },
                ],
            },
        )
        .expect("delete 2");
    let summary = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary")
        .value;
    assert_eq!(summary.total_cards + summary.archived_cards, 1_998);
    assert!(cache.verify_consistency(1).expect("verify").is_empty());
}

#[test]
fn ten_thousand_cards_indexed_query_and_needs_you_across_100_machines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");
    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open");

    let mut expected_needs_you: Vec<ShellCardRecord> = Vec::new();
    let mut expected_active_total = 0u64;
    let mut expected_archived_total = 0u64;
    let mut expected_running_total = 0u64;
    let mut expected_by_machine: BTreeMap<String, (u64, u64, u64, u64)> = BTreeMap::new();

    let mut all_cards = Vec::with_capacity(10_000);
    for i in 0..10_000 {
        let card = sample_card(i % 100, i);
        let entry = expected_by_machine
            .entry(card.machine_id.clone())
            .or_insert((0, 0, 0, 0));
        if card.archived {
            expected_archived_total += 1;
            entry.1 += 1;
        } else {
            expected_active_total += 1;
            entry.0 += 1;
            if card.running {
                expected_running_total += 1;
                entry.2 += 1;
            }
            if card.needs_you {
                entry.3 += 1;
                expected_needs_you.push(card.clone());
            }
        }
        all_cards.push(card);
    }
    expected_needs_you.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.thread_id.cmp(&b.thread_id))
            .then_with(|| a.machine_id.cmp(&b.machine_id))
    });

    for chunk in all_cards.chunks(500) {
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::UpsertShellCards {
                    cards: chunk.to_vec(),
                },
            )
            .expect("seed 500");
    }

    // 1. Verify indexed query plans (zero full-table SCAN on shell_cards).
    let plan_checks: [(&str, CardQueryFilter); 5] = [
        (
            "active all",
            CardQueryFilter {
                archived: Some(false),
                ..CardQueryFilter::default()
            },
        ),
        (
            "needs_you",
            CardQueryFilter {
                archived: Some(false),
                needs_you: Some(true),
                ..CardQueryFilter::default()
            },
        ),
        (
            "running",
            CardQueryFilter {
                archived: Some(false),
                running: Some(true),
                ..CardQueryFilter::default()
            },
        ),
        (
            "machine + project",
            CardQueryFilter {
                machine_id: Some("machine-042".into()),
                project_id: Some("proj-02".into()),
                archived: Some(false),
                ..CardQueryFilter::default()
            },
        ),
        (
            "fts5 search",
            CardQueryFilter {
                archived: Some(false),
                search_query: Some("deploy".into()),
                ..CardQueryFilter::default()
            },
        ),
    ];
    for (label, filter) in &plan_checks {
        let plan = cache
            .explain_query_plan(1, ReadClass::Required, filter, None, 50)
            .expect("explain")
            .value;
        let joined = plan.join(" | ");
        assert!(
            !plan.iter().any(|line| {
                (line.starts_with("SCAN c") || line.starts_with("SCAN shell_cards "))
                    && !line.contains("USING INDEX")
            }),
            "{label} fell back to full-table scan: {joined}"
        );
        if *label == "fts5 search" {
            assert!(
                plan.iter()
                    .any(|line| line.contains("shell_cards_fts VIRTUAL TABLE INDEX")),
                "fts5 search must use FTS5 virtual table index: {joined}"
            );
            assert!(
                plan.iter()
                    .any(|line| line.contains("SEARCH c USING INTEGER PRIMARY KEY")),
                "fts5 search must lookup shell_cards by INTEGER PRIMARY KEY: {joined}"
            );
        }
    }

    // 2. Page through ALL needs_you active items in pages of 50 -> 100% recall across all 100 machines.
    let mut collected = Vec::new();
    let mut cursor: Option<CardQueryCursor> = None;
    let mut pages = 0usize;
    loop {
        let page = cache
            .query_cards(
                1,
                ReadClass::Required,
                &CardQueryFilter {
                    archived: Some(false),
                    needs_you: Some(true),
                    ..CardQueryFilter::default()
                },
                cursor.as_ref(),
                50,
            )
            .expect("page needs_you")
            .value;
        assert!(page.cards.len() <= 50);
        pages += 1;
        collected.extend(page.cards);
        cursor = page.next_cursor;
        if !page.has_more {
            assert!(cursor.is_none());
            break;
        }
        assert!(cursor.is_some());
    }
    assert!(pages > 1, "must actually paginate");
    assert_eq!(collected.len(), expected_needs_you.len());
    assert_eq!(collected, expected_needs_you);
    let covered_machines: BTreeSet<&str> =
        collected.iter().map(|c| c.machine_id.as_str()).collect();
    assert_eq!(
        covered_machines.len(),
        100,
        "needs_you must cover all 100 machines"
    );

    // 3. FTS5 search with Unicode + special FTS5 operators (must never error or inject).
    let deploy_page = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                archived: Some(false),
                search_query: Some("urgent deploy 배포".into()),
                ..CardQueryFilter::default()
            },
            None,
            50,
        )
        .expect("search deploy")
        .value;
    assert_eq!(deploy_page.cards.len(), 50);
    assert!(deploy_page.has_more);
    assert!(deploy_page.cards.iter().all(|c| c.title.contains("배포")));

    // Hostile FTS5 syntax characters and embedded NUL bytes are safely sanitized.
    let hostile = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                archived: Some(false),
                search_query: Some("\"deploy\0\" OR NOT * (invalid:syntax)".into()),
                ..CardQueryFilter::default()
            },
            None,
            50,
        )
        .expect("hostile fts5 query must not fail")
        .value;
    assert!(hostile.cards.is_empty());

    // Negative timestamps preserve exact materialized latest_updated_at_ms consistency.
    let mut negative = sample_card(101, 10_001);
    negative.machine_id = "machine-neg".into();
    negative.updated_at_ms = -5_000;
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::UpsertShellCards {
                cards: vec![negative],
            },
        )
        .expect("negative ts");
    assert!(cache.verify_consistency(1).expect("verify neg").is_empty());
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::ClearShellMachine {
                machine_id: "machine-neg".into(),
            },
        )
        .expect("clear neg");

    // 4. O(1) materialized shell_summary matches ground truth across all 100 machines.
    let summary = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary")
        .value;
    assert_eq!(summary.total_cards, expected_active_total);
    assert_eq!(summary.archived_cards, expected_archived_total);
    assert_eq!(summary.total_running, expected_running_total);
    assert_eq!(summary.total_needs_you, expected_needs_you.len() as u64);
    assert_eq!(summary.machines.len(), 100);
    for m in &summary.machines {
        let (act, arch, run, ny) = expected_by_machine[&m.machine_id];
        assert_eq!(
            (
                m.total_cards,
                m.archived_cards,
                m.running_cards,
                m.needs_you_cards
            ),
            (act, arch, run, ny),
            "machine {}",
            m.machine_id
        );
    }
    assert!(cache.verify_consistency(1).expect("verify").is_empty());
}

#[test]
fn trim_memory_shrinks_wal_and_preserves_kv_and_shell_cards() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");
    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open");

    let cards: Vec<ShellCardRecord> = (0..600).map(|i| sample_card(i % 10, i)).collect();
    for chunk in cards.chunks(200) {
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::UpsertShellCards {
                    cards: chunk.to_vec(),
                },
            )
            .expect("seed");
    }
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::PutKv {
                key: "boot:active-machine".into(),
                value: b"machine-003".to_vec(),
                version: 2,
                updated_at_ms: 42_000,
                expires_at_ms: None,
            },
        )
        .expect("put kv");

    // Delete 300 cards to create free pages for incremental_vacuum.
    let del_keys: Vec<ShellCardKey> = cards[300..]
        .iter()
        .map(|c| ShellCardKey {
            machine_id: c.machine_id.clone(),
            thread_id: c.thread_id.clone(),
        })
        .collect();
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::DeleteShellCards { keys: del_keys },
        )
        .expect("delete half");

    // Open a reader connection.
    let before_summary = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary")
        .value;
    assert_eq!(
        before_summary.total_cards + before_summary.archived_cards,
        300
    );
    assert!(wal_bytes(&db) > 0);

    let trim = cache.trim_memory();
    assert!(trim.ran);
    assert!(trim.closed_readers >= 1);
    assert_eq!(trim.wal_bytes_after, 0);
    assert_eq!(wal_bytes(&db), 0);

    // All committed kv_entries and shell_cards survive trim_memory and quiesce/resume!
    let kv = cache
        .get_kv(1, ReadClass::Required, "boot:active-machine", None)
        .expect("kv after trim")
        .value
        .expect("kv preserved");
    assert_eq!(kv.value, b"machine-003");
    assert_eq!(
        cache
            .shell_summary(1, ReadClass::Required)
            .expect("summary after trim")
            .value,
        before_summary
    );

    let quiesce = cache.quiesce_and_close(1, 5_000);
    assert_eq!(quiesce.outcome, QuiesceOutcome::Closed);
    assert_eq!(quiesce.open_connections_after, 0);
    cache.resume_writes(2);
    assert_eq!(
        cache
            .shell_summary(2, ReadClass::Required)
            .expect("summary after resume")
            .value,
        before_summary
    );
    assert!(cache.verify_consistency(2).expect("verify").is_empty());
}

#[test]
fn trim_memory_and_background_suspend_release_all_sqlite_locks_for_exclusive_external_open() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("unified-shell.sqlite");
    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open");

    // Seed migrated KV entries (catalog metadata, crash-latches, migration sentinel) + 10,000 cards.
    let kv_batch = CacheWrite::Batch(vec![
        CacheWrite::PutKv {
            key: "goat.catalog.metadata.v2".into(),
            value: br#"{"schemaVersion":2,"metadataDocumentRaw":"{}"}"#.to_vec(),
            version: 1,
            updated_at_ms: 1_700_000_000_000,
            expires_at_ms: None,
        },
        CacheWrite::PutKv {
            key: "goat.mobile.pen_transport.v1".into(),
            value: br#"{"v":1,"configured":"rust","pendingActivation":false,"crashes":1,"rolledBackAtMs":null}"#.to_vec(),
            version: 1,
            updated_at_ms: 1_700_000_000_001,
            expires_at_ms: None,
        },
        CacheWrite::PutKv {
            key: "goat2:legacy-hot-shell-migrated:v1".into(),
            value: br#"{"v":1,"migratedAtMs":1700000000002,"importedCount":2,"skippedCount":0}"#.to_vec(),
            version: 1,
            updated_at_ms: 1_700_000_000_002,
            expires_at_ms: None,
        },
    ]);
    cache
        .write(1, WriteClass::Essential, kv_batch)
        .expect("seed migrated kv");

    let cards: Vec<ShellCardRecord> = (0..10_000).map(|i| sample_card(i % 100, i)).collect();
    for chunk in cards.chunks(500) {
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::UpsertShellCards {
                    cards: chunk.to_vec(),
                },
            )
            .expect("seed 10k cards");
    }

    // Exercise reader pool via FTS5 search + O(machines) summary.
    let search_page = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                archived: Some(false),
                search_query: Some("Urgent deploy".into()),
                ..CardQueryFilter::default()
            },
            None,
            50,
        )
        .expect("fts5 search")
        .value;
    assert_eq!(search_page.cards.len(), 50);
    assert!(search_page.has_more);

    let summary_before = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary before suspend")
        .value;
    assert_eq!(summary_before.machines.len(), 100);
    assert_eq!(
        summary_before.total_cards + summary_before.archived_cards,
        10_000
    );

    // Memory pressure trims readers & empties WAL.
    let trim = cache.trim_memory();
    assert!(trim.ran);
    assert!(trim.closed_readers >= 1);
    assert_eq!(trim.wal_bytes_after, 0);

    // Background suspend drains and closes EVERY SQLite handle (0 open connections, 0 active tx).
    let _ = cache.pause_writes(1);
    let quiesce = cache.quiesce_and_close(1, 5_000);
    assert_eq!(quiesce.outcome, QuiesceOutcome::Closed);
    assert_eq!(quiesce.open_connections_after, 0);
    assert_eq!(quiesce.active_transactions_after, 0);
    assert_eq!(cache.open_connection_count(), 0);
    assert_eq!(cache.active_transaction_count(), 0);

    // trim_memory while quiescent must NEVER reopen SQLite or re-acquire locks.
    let quiescent_trim = cache.trim_memory();
    assert!(!quiescent_trim.ran);
    assert_eq!(cache.open_connection_count(), 0);

    // Prove ZERO leaked SQLite locks on disk: an independent connection with busy_timeout=0
    // immediately acquires an EXCLUSIVE lock.
    {
        let external = rusqlite::Connection::open(&db).expect("external open");
        external
            .busy_timeout(std::time::Duration::from_millis(0))
            .expect("zero busy timeout");
        external
            .execute_batch("BEGIN EXCLUSIVE; COMMIT;")
            .expect("exclusive lock must succeed immediately with zero leaked locks");
    }

    // Resume on foreground and confirm 100% of KV metadata + 10,000 cards survive intact.
    cache.resume_writes(2);
    let latch = cache
        .get_kv(2, ReadClass::Required, "goat.mobile.pen_transport.v1", None)
        .expect("get latch after resume")
        .value
        .expect("latch preserved");
    assert!(String::from_utf8_lossy(&latch.value).contains("\"crashes\":1"));
    let summary_after = cache
        .shell_summary(2, ReadClass::Required)
        .expect("summary after resume")
        .value;
    assert_eq!(summary_after, summary_before);
    assert!(cache.verify_consistency(2).expect("verify").is_empty());
}

#[test]
fn index_only_upsert_preserves_existing_payload_and_card_seq() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");
    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open");

    let mut baseline_card = sample_card(1, 42);
    baseline_card.card_seq = 77;
    baseline_card.payload = br#"{"id":"thr-000042","baseline":true}"#.to_vec();
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::UpsertShellCards {
                cards: vec![baseline_card.clone()],
            },
        )
        .expect("seed baseline");

    // Live UI index-only refresh omits payload & card_seq while updating title/status.
    let mut index_only = baseline_card.clone();
    index_only.title = "Live renamed thread".into();
    index_only.running = true;
    index_only.card_seq = 0;
    index_only.payload = Vec::new();
    cache
        .write(
            1,
            WriteClass::Optional,
            CacheWrite::UpsertShellCards {
                cards: vec![index_only.clone()],
            },
        )
        .expect("index-only refresh");

    let page = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                search_query: Some("renamed".into()),
                ..CardQueryFilter::default()
            },
            None,
            10,
        )
        .expect("query")
        .value;
    assert_eq!(page.cards.len(), 1);
    assert_eq!(page.cards[0].title, "Live renamed thread");
    assert!(page.cards[0].running);
    assert_eq!(page.cards[0].card_seq, 77);
    assert_eq!(
        page.cards[0].payload,
        br#"{"id":"thr-000042","baseline":true}"#
    );

    // Repeating the same index-only update must write 0 WAL bytes.
    let wal_before = wal_bytes(&db);
    cache
        .write(
            1,
            WriteClass::Optional,
            CacheWrite::UpsertShellCards {
                cards: vec![index_only],
            },
        )
        .expect("no-op index-only repeat");
    assert_eq!(wal_bytes(&db), wal_before);
}

#[test]
fn search_promotes_older_exact_title_match_ahead_of_hundreds_of_newer_substring_hits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");
    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open");

    let mut cards: Vec<ShellCardRecord> = Vec::with_capacity(81);
    let mut older_exact = sample_card(0, 0);
    older_exact.thread_id = "thr-exact-old".into();
    older_exact.title = "Deploy hotfix".into();
    older_exact.updated_at_ms = 1_600_000_000_000;
    older_exact.archived = false;
    cards.push(older_exact);

    for i in 1..=80usize {
        let mut newer = sample_card(0, i);
        newer.thread_id = format!("thr-sub-{i:03}");
        newer.title = format!("Deploy hotfix followup #{i}");
        newer.updated_at_ms = 1_700_000_000_000 + (i as i64) * 1_000;
        newer.archived = false;
        cards.push(newer);
    }

    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::UpsertShellCards { cards },
        )
        .expect("seed search cards");

    let filter = CardQueryFilter {
        archived: Some(false),
        search_query: Some("deploy hotfix".into()),
        ..CardQueryFilter::default()
    };
    let page1 = cache
        .query_cards(1, ReadClass::Required, &filter, None, 60)
        .expect("page1")
        .value;
    assert_eq!(page1.cards.len(), 60);
    assert!(page1.has_more);
    assert_eq!(page1.cards[0].thread_id, "thr-exact-old");

    let page2 = cache
        .query_cards(
            1,
            ReadClass::Required,
            &filter,
            page1.next_cursor.as_ref(),
            60,
        )
        .expect("page2")
        .value;
    assert_eq!(page2.cards.len(), 21);
    assert!(!page2.has_more);
    // Exact match promoted on page 1 must never duplicate on page 2.
    assert!(page2.cards.iter().all(|c| c.thread_id != "thr-exact-old"));

    // Limit = 1 must STILL promote the exact match first and resume seamlessly into substrings!
    let lim1_p1 = cache
        .query_cards(1, ReadClass::Required, &filter, None, 1)
        .expect("lim1 p1")
        .value;
    assert_eq!(lim1_p1.cards.len(), 1);
    assert_eq!(lim1_p1.cards[0].thread_id, "thr-exact-old");
    assert!(lim1_p1.has_more);
    let lim1_p2 = cache
        .query_cards(
            1,
            ReadClass::Required,
            &filter,
            lim1_p1.next_cursor.as_ref(),
            1,
        )
        .expect("lim1 p2")
        .value;
    assert_eq!(lim1_p2.cards.len(), 1);
    assert_eq!(lim1_p2.cards[0].thread_id, "thr-sub-080");
    assert!(lim1_p2.has_more);

    // 257-card query chunked as 256 + 1 must return 257 unique cards (0 duplicates, 0 dropped).
    let extra: Vec<ShellCardRecord> = (81..=256usize)
        .map(|i| {
            let mut c = sample_card(0, i);
            c.thread_id = format!("thr-sub-{i:03}");
            c.title = format!("Deploy hotfix followup #{i}");
            c.updated_at_ms = 1_700_000_000_000 + (i as i64) * 1_000;
            c.archived = false;
            c
        })
        .collect();
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::UpsertShellCards { cards: extra },
        )
        .expect("seed 257 total");
    let chunk1 = cache
        .query_cards(1, ReadClass::Required, &filter, None, 256)
        .expect("chunk1")
        .value;
    assert_eq!(chunk1.cards.len(), 256);
    assert_eq!(chunk1.cards[0].thread_id, "thr-exact-old");
    assert!(chunk1.has_more);
    let chunk2 = cache
        .query_cards(
            1,
            ReadClass::Required,
            &filter,
            chunk1.next_cursor.as_ref(),
            1,
        )
        .expect("chunk2")
        .value;
    assert_eq!(chunk2.cards.len(), 1);
    assert!(!chunk2.has_more);
    let mut ids: std::collections::HashSet<String> =
        chunk1.cards.iter().map(|c| c.thread_id.clone()).collect();
    ids.insert(chunk2.cards[0].thread_id.clone());
    assert_eq!(ids.len(), 257);
}

#[test]
fn cjk_two_char_queries_use_conditional_fts5_bigram_index_with_zero_ascii_overhead() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("shell_cjk.sqlite");
    let cache = ClientCache::open(&db_path, 1, CacheConfig::default()).expect("open");
    let mut ko_deploy = sample_card(0, 1);
    ko_deploy.thread_id = "thr-ko-deploy".into();
    ko_deploy.title = "긴급 배포 및 프리즈 점검".into();
    ko_deploy.archived = false;

    let mut ko_nfd_search = sample_card(0, 2);
    ko_nfd_search.thread_id = "thr-ko-nfd".into();
    ko_nfd_search.title = "검색 인덱스 튜닝".into();
    ko_nfd_search.archived = false;

    let mut ja_settings = sample_card(0, 3);
    ja_settings.thread_id = "thr-ja-settings".into();
    ja_settings.title = "環境設定とテスト確認".into();
    ja_settings.archived = false;

    let mut zh_search = sample_card(0, 4);
    zh_search.thread_id = "thr-zh-search".into();
    zh_search.title = "中文搜索性能优化".into();
    zh_search.archived = false;

    let mut en_only = sample_card(0, 5);
    en_only.thread_id = "thr-en-only".into();
    en_only.title = "Deploy Freeze Search Pipeline".into();
    en_only.archived = false;

    let mut mixed = sample_card(0, 6);
    mixed.thread_id = "thr-mixed".into();
    mixed.title = "urgent deploy 배포 checklist".into();
    mixed.archived = false;

    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::UpsertShellCards {
                cards: vec![
                    ko_deploy.clone(),
                    ko_nfd_search,
                    ja_settings,
                    zh_search,
                    en_only,
                    mixed,
                ],
            },
        )
        .expect("seed CJK + English cards");

    // 1. 2-char Korean/Japanese/Chinese queries must drive from the conditional FTS5 bigram index
    //    (NOT full-table SCAN c) and return exact matches, including NFD Hangul.
    for (query, expected) in [
        ("배포", vec!["thr-ko-deploy", "thr-mixed"]),
        ("검색", vec!["thr-ko-nfd"]),
        ("設定", vec!["thr-ja-settings"]),
        ("搜索", vec!["thr-zh-search"]),
    ] {
        let filter = CardQueryFilter {
            archived: Some(false),
            search_query: Some(query.into()),
            ..CardQueryFilter::default()
        };
        let plan = cache
            .explain_query_plan(1, ReadClass::Required, &filter, None, 20)
            .expect("explain")
            .value;
        let joined = plan.join(" | ");
        assert!(
            plan.iter()
                .any(|line| line.contains("shell_cards_cjk_bigram_fts VIRTUAL TABLE INDEX")),
            "2-char CJK query `{query}` must use shell_cards_cjk_bigram_fts: {joined}"
        );
        assert!(
            plan.iter()
                .any(|line| line.contains("SEARCH c USING INTEGER PRIMARY KEY")),
            "2-char CJK query `{query}` must lookup shell_cards by rowid: {joined}"
        );
        let page = cache
            .query_cards(1, ReadClass::Required, &filter, None, 20)
            .expect("query")
            .value;
        let mut got: Vec<&str> = page.cards.iter().map(|c| c.thread_id.as_str()).collect();
        got.sort_unstable();
        let mut want = expected;
        want.sort_unstable();
        assert_eq!(got, want, "2-char CJK query `{query}`");
    }

    // 2. 3-char CJK ("프리즈"), mixed English+CJK, and English queries work with zero regressions.
    for (query, expected) in [
        ("프리즈", vec!["thr-ko-deploy"]),
        ("urgent deploy 배포", vec!["thr-mixed"]),
        ("deploy", vec!["thr-en-only", "thr-mixed"]),
        ("Freeze", vec!["thr-en-only"]),
    ] {
        let filter = CardQueryFilter {
            archived: Some(false),
            search_query: Some(query.into()),
            ..CardQueryFilter::default()
        };
        let page = cache
            .query_cards(1, ReadClass::Required, &filter, None, 20)
            .expect("query")
            .value;
        let mut got: Vec<&str> = page.cards.iter().map(|c| c.thread_id.as_str()).collect();
        got.sort_unstable();
        let mut want = expected;
        want.sort_unstable();
        assert_eq!(got, want, "query `{query}`");
    }

    // 3. Conditional trigger invariant: English/ASCII rows keep cjk_bigrams NULL and pay ZERO
    //    rows in shell_cards_cjk_bigram_fts.
    let conn = rusqlite::Connection::open(&db_path).expect("inspect sqlite");
    let en_bigram: Option<String> = conn
        .query_row(
            "SELECT cjk_bigrams FROM shell_cards WHERE thread_id = 'thr-en-only'",
            [],
            |r| r.get(0),
        )
        .expect("cjk_bigrams column exists");
    assert!(
        en_bigram.is_none(),
        "English row must have NULL cjk_bigrams"
    );
    let bigram_rows: i64 = conn
        .query_row(
            "SELECT count(*) FROM shell_cards_cjk_bigram_fts_docsize",
            [],
            |r| r.get(0),
        )
        .expect("count bigram fts docs");
    assert_eq!(
        bigram_rows, 5,
        "only the 5 CJK-containing cards should occupy shell_cards_cjk_bigram_fts (0 for English)"
    );

    // 4. Updating a CJK card to pure English removes its bigram entry via conditional triggers.
    let mut updated = ko_deploy;
    updated.title = "English only after rename".into();
    updated.updated_at_ms += 10_000;
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::UpsertShellCards {
                cards: vec![updated],
            },
        )
        .expect("rename CJK -> English");
    let after_rename: i64 = conn
        .query_row(
            "SELECT count(*) FROM shell_cards_cjk_bigram_fts_docsize",
            [],
            |r| r.get(0),
        )
        .expect("count after rename");
    assert_eq!(after_rename, 4);
    let page = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                archived: Some(false),
                search_query: Some("배포".into()),
                ..CardQueryFilter::default()
            },
            None,
            20,
        )
        .expect("query after rename")
        .value;
    assert_eq!(
        page.cards
            .iter()
            .map(|c| c.thread_id.as_str())
            .collect::<Vec<_>>(),
        vec!["thr-mixed"]
    );
}

#[test]
fn schema_v2_migrates_to_v4_and_backfills_cjk_bigrams_leaving_ascii_null() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("legacy_v2.sqlite");
    {
        let conn = rusqlite::Connection::open(&db_path).expect("seed v2");
        conn.execute_batch(
            "CREATE TABLE scopes (
                scope TEXT PRIMARY KEY NOT NULL,
                baseline_seq INTEGER NOT NULL,
                baseline BLOB NOT NULL,
                cursor_seq INTEGER NOT NULL,
                generation INTEGER NOT NULL
            );
            CREATE TABLE deltas (
                scope TEXT NOT NULL,
                seq INTEGER NOT NULL,
                payload BLOB NOT NULL,
                generation INTEGER NOT NULL,
                PRIMARY KEY (scope, seq)
            ) WITHOUT ROWID;
            CREATE TABLE kv_entries (
                namespace TEXT NOT NULL,
                key TEXT NOT NULL,
                value_json TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1,
                updated_at_ms INTEGER NOT NULL,
                expires_at_ms INTEGER,
                PRIMARY KEY (namespace, key)
            ) WITHOUT ROWID;
            CREATE TABLE shell_cards (
                machine_id TEXT NOT NULL,
                thread_id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                parent_thread_id TEXT,
                title TEXT NOT NULL,
                title_folded TEXT NOT NULL,
                status TEXT NOT NULL,
                running INTEGER NOT NULL DEFAULT 0,
                needs_you INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0,
                updated_at_ms INTEGER NOT NULL,
                card_seq INTEGER NOT NULL DEFAULT 0,
                payload BLOB NOT NULL DEFAULT X'',
                generation INTEGER NOT NULL,
                UNIQUE (machine_id, thread_id)
            );
            CREATE TABLE shell_machine_counts (
                machine_id TEXT PRIMARY KEY NOT NULL,
                total_count INTEGER NOT NULL DEFAULT 0,
                archived_count INTEGER NOT NULL DEFAULT 0,
                running_count INTEGER NOT NULL DEFAULT 0,
                needs_you_count INTEGER NOT NULL DEFAULT 0,
                latest_updated_at_ms INTEGER NOT NULL DEFAULT 0
            ) WITHOUT ROWID;
            CREATE VIRTUAL TABLE shell_cards_fts USING fts5(
                title, content='shell_cards', content_rowid='rowid', tokenize='trigram remove_diacritics 1'
            );
            INSERT INTO shell_cards (machine_id, thread_id, project_id, title, title_folded, status, updated_at_ms, generation)
            VALUES
              ('m1', 't-cjk', 'p1', '배포 설정 확인', '배포 설정 확인', 'idle', 2000, 1),
              ('m1', 't-en', 'p1', 'English deploy note', 'english deploy note', 'idle', 1000, 1);
            INSERT INTO shell_machine_counts (machine_id, total_count, latest_updated_at_ms)
            VALUES ('m1', 2, 2000);
            PRAGMA user_version = 2;",
        )
        .expect("seed v2 schema");
    }

    let cache =
        ClientCache::open(&db_path, 1, CacheConfig::default()).expect("open migrates v2->v4");
    let page = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                archived: Some(false),
                search_query: Some("배포".into()),
                ..CardQueryFilter::default()
            },
            None,
            20,
        )
        .expect("query migrated CJK")
        .value;
    assert_eq!(
        page.cards
            .iter()
            .map(|c| c.thread_id.as_str())
            .collect::<Vec<_>>(),
        vec!["t-cjk"]
    );

    let conn = rusqlite::Connection::open(&db_path).expect("inspect migrated");
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("user_version");
    assert_eq!(version, 4);
    let en_bigrams: Option<String> = conn
        .query_row(
            "SELECT cjk_bigrams FROM shell_cards WHERE thread_id = 't-en'",
            [],
            |r| r.get(0),
        )
        .expect("read ascii row");
    assert!(en_bigrams.is_none());
    let fts_docs: i64 = conn
        .query_row(
            "SELECT count(*) FROM shell_cards_cjk_bigram_fts_docsize",
            [],
            |r| r.get(0),
        )
        .expect("count bigram fts docs");
    assert_eq!(fts_docs, 1);
}

#[test]
fn goat2goat_launcher_1000_children_and_500_roots_across_20_machines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("goat2goat.sqlite");
    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open");

    let launcher_key = "env-hub:thr-goat2goat".to_owned();
    let machines: Vec<String> = (0..20)
        .map(|i| {
            if i == 0 {
                "env-hub".to_owned()
            } else {
                format!("env-worker-{i:02}")
            }
        })
        .collect();

    let mut all_cards: Vec<ShellCardRecord> = Vec::with_capacity(1_501);

    // 1. Quiet launcher root card on `env-hub` (old timestamp so it won't appear on root page 1).
    let quiet_launcher_root = ShellCardRecord {
        machine_id: "env-hub".into(),
        thread_id: "thr-goat2goat".into(),
        project_id: "proj-orch".into(),
        parent_thread_id: None,
        title: "GOAT2GOAT fleet coordinator".into(),
        status: "idle".into(),
        running: false,
        needs_you: false,
        archived: false,
        updated_at_ms: 1_600_000_000_000,
        card_seq: 1,
        payload: br#"{"launcher":true}"#.to_vec(),
        launcher_key: None,
        is_root: true,
        priority_flags: 0,
    };
    all_cards.push(quiet_launcher_root.clone());

    // 2. 500 top-level root cards across all 20 machines covering every priority bit + idle roots.
    let mut expected_priority_roots: BTreeSet<(String, String)> = BTreeSet::new();
    let mut expected_machine_roots: BTreeMap<String, u64> = BTreeMap::new();
    let mut expected_project_roots: BTreeMap<(String, String), u64> = BTreeMap::new();
    *expected_machine_roots.entry("env-hub".into()).or_default() += 1;
    *expected_project_roots
        .entry(("env-hub".into(), "proj-orch".into()))
        .or_default() += 1;

    for i in 0..500usize {
        let machine_id = machines[i % 20].clone();
        let project_id = format!("proj-{:02}", i % 5);
        let thread_id = format!("thr-root-{i:04}");
        let (running, needs_you, priority_flags) = match i % 10 {
            0 => (false, true, PRIORITY_FLAG_NEEDS_YOU),
            1 => (true, false, PRIORITY_FLAG_RUNNING),
            2 => (false, false, PRIORITY_FLAG_UNREAD),
            3 => (false, false, PRIORITY_FLAG_PINNED),
            4 => (false, false, PRIORITY_FLAG_ACTIVE_OVERRIDE),
            5 => (false, false, PRIORITY_FLAG_PROVIDER_WAIT),
            6 => (false, false, PRIORITY_FLAG_WOKE),
            // Needs-you via boolean only (priority_flags = 0) still rescues via effective_priority_flags.
            7 if i < 100 => (false, true, 0),
            // Remote-delegated bit alone is NOT in PRIORITY_RESCUE_MASK (0x7F).
            8 => (false, false, PRIORITY_FLAG_REMOTE_DELEGATED),
            _ => (false, false, 0),
        };
        let eff = effective_priority_flags(priority_flags, needs_you, running);
        if (eff & 0x7F) != 0 {
            expected_priority_roots.insert((machine_id.clone(), thread_id.clone()));
        }
        *expected_machine_roots
            .entry(machine_id.clone())
            .or_default() += 1;
        *expected_project_roots
            .entry((machine_id.clone(), project_id.clone()))
            .or_default() += 1;
        all_cards.push(ShellCardRecord {
            machine_id,
            thread_id,
            project_id,
            parent_thread_id: None,
            title: format!("Root task #{i}"),
            status: if running {
                "running".into()
            } else if needs_you {
                "waiting".into()
            } else {
                "idle".into()
            },
            running,
            needs_you,
            archived: false,
            updated_at_ms: 1_700_000_000_000 + (i as i64) * 1_000,
            card_seq: (i as u64) + 10,
            payload: Vec::new(),
            launcher_key: None,
            is_root: true,
            priority_flags,
        });
    }

    // 3. 1,000 folded children of `GOAT2GOAT` spread across local (`env-hub`) + 4 remote machines
    //    (`env-worker-01..=04`), with NEWER timestamps than all roots so broken non-root queries
    //    would drown out the entire root feed!
    let mut expected_launcher_running = 0u64;
    let mut expected_launcher_needs_you = 0u64;
    let mut expected_launcher_unread = 0u64;
    let mut expected_launcher_lift_running = 0u64;
    let mut expected_launcher_latest = i64::MIN;
    let mut worker1_children = 0u64;
    let mut worker1_running = 0u64;
    let mut worker1_needs_you = 0u64;
    let mut worker1_unread = 0u64;
    let mut worker1_lift_running = 0u64;

    for i in 0..1_000usize {
        let machine_idx = i % 5; // 0 = env-hub (local), 1..=4 = env-worker-01..=04 (remote)
        let machine_id = machines[machine_idx].clone();
        let is_remote = machine_idx != 0;
        let remote_bit = if is_remote {
            PRIORITY_FLAG_REMOTE_DELEGATED
        } else {
            0
        };
        let (running, needs_you, base_flags) = match i % 8 {
            0 => (false, true, PRIORITY_FLAG_NEEDS_YOU),
            1 => (true, false, PRIORITY_FLAG_RUNNING),
            2 => (false, false, PRIORITY_FLAG_PROVIDER_WAIT),
            3 => (false, false, PRIORITY_FLAG_UNREAD),
            4 => (false, false, PRIORITY_FLAG_WOKE),
            // Dual-state (needs_you && running) must count in needs_you ONLY (exclusive of running/lift_running).
            5 => (true, true, PRIORITY_FLAG_NEEDS_YOU | PRIORITY_FLAG_RUNNING),
            _ => (false, false, 0),
        };
        let priority_flags = base_flags | remote_bit;
        let eff = effective_priority_flags(priority_flags, needs_you, running);
        let is_ny = (eff & PRIORITY_FLAG_NEEDS_YOU) != 0;
        let is_run = !is_ny && (eff & (PRIORITY_FLAG_RUNNING | PRIORITY_FLAG_PROVIDER_WAIT)) != 0;
        let is_unr = (eff & (PRIORITY_FLAG_UNREAD | PRIORITY_FLAG_WOKE)) != 0 && !is_remote;
        let is_lift = is_run && !is_remote;
        if is_run {
            expected_launcher_running += 1;
        }
        if is_ny {
            expected_launcher_needs_you += 1;
        }
        if is_unr {
            expected_launcher_unread += 1;
        }
        if is_lift {
            expected_launcher_lift_running += 1;
        }
        if machine_idx == 1 {
            worker1_children += 1;
            if is_run {
                worker1_running += 1;
            }
            if is_ny {
                worker1_needs_you += 1;
            }
            if is_unr {
                worker1_unread += 1;
            }
            if is_lift {
                worker1_lift_running += 1;
            }
        }
        let ts = 1_800_000_000_000 + (i as i64) * 1_000;
        expected_launcher_latest = expected_launcher_latest.max(ts);
        all_cards.push(ShellCardRecord {
            machine_id,
            thread_id: format!("thr-child-{i:04}"),
            project_id: "proj-orch".into(),
            parent_thread_id: if !is_remote {
                Some("thr-goat2goat".into())
            } else {
                None
            },
            title: format!("GOAT2GOAT child #{i}"),
            status: if running {
                "running".into()
            } else if needs_you {
                "waiting".into()
            } else {
                "completed".into()
            },
            running,
            needs_you,
            archived: false,
            updated_at_ms: ts,
            card_seq: (i as u64) + 1_000,
            payload: Vec::new(),
            launcher_key: Some(launcher_key.clone()),
            is_root: false,
            priority_flags,
        });
    }

    for chunk in all_cards.chunks(500) {
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::UpsertShellCards {
                    cards: chunk.to_vec(),
                },
            )
            .expect("seed chunk");
    }
    assert!(cache.verify_consistency(1).expect("verify").is_empty());

    // Unchanged upsert must write 0 WAL frames.
    let wal_before = wal_bytes(&db);
    cache
        .write(
            1,
            WriteClass::Optional,
            CacheWrite::UpsertShellCards {
                cards: all_cards[..300].to_vec(),
            },
        )
        .expect("unchanged upsert");
    assert_eq!(
        wal_bytes(&db),
        wal_before,
        "unchanged v4 upsert must write 0 WAL bytes"
    );

    // A. `root_only: Some(true), limit: 60` returns 60 top-level roots, ZERO folded children!
    let root_page1 = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                archived: Some(false),
                root_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
            60,
        )
        .expect("root page 1")
        .value;
    assert_eq!(root_page1.cards.len(), 60);
    assert!(root_page1.has_more);
    assert!(
        root_page1
            .cards
            .iter()
            .all(|c| c.is_root && c.launcher_key.is_none()),
        "root_only page must contain zero folded children"
    );
    assert_eq!(
        root_page1.next_cursor.as_ref().and_then(|c| c.sort_rank),
        None,
        "non-launcher cursor must omit sort_rank"
    );

    // B. `root_only: Some(true), priority_only: Some(true)` returns EVERY priority root (0 omissions, 0 children).
    let mut got_priority_roots: BTreeSet<(String, String)> = BTreeSet::new();
    let mut cur: Option<CardQueryCursor> = None;
    loop {
        let page = cache
            .query_cards(
                1,
                ReadClass::Required,
                &CardQueryFilter {
                    archived: Some(false),
                    root_only: Some(true),
                    priority_only: Some(true),
                    ..CardQueryFilter::default()
                },
                cur.as_ref(),
                50,
            )
            .expect("priority roots page")
            .value;
        for c in &page.cards {
            assert!(c.is_root && c.launcher_key.is_none());
            assert!(got_priority_roots.insert((c.machine_id.clone(), c.thread_id.clone())));
        }
        cur = page.next_cursor;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(got_priority_roots, expected_priority_roots);

    // C. `shell_summary()` returns exact total_roots, per-machine root_cards, per-project root_cards,
    //    and GOAT2GOAT launcher counts.
    let summary = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary")
        .value;
    assert_eq!(summary.total_cards, 1_501);
    assert_eq!(summary.total_roots, 501);
    assert_eq!(summary.machines.len(), 20);
    for m in &summary.machines {
        assert_eq!(
            m.root_cards, expected_machine_roots[&m.machine_id],
            "machine root_cards mismatch for {}",
            m.machine_id
        );
    }
    let summary_projects: BTreeMap<(String, String), u64> = summary
        .projects
        .iter()
        .map(|p| ((p.machine_id.clone(), p.project_id.clone()), p.root_cards))
        .collect();
    assert_eq!(summary_projects, expected_project_roots);
    assert_eq!(summary.launchers.len(), 1);
    let goat_launcher = &summary.launchers[0];
    assert_eq!(goat_launcher.launcher_key, launcher_key);
    assert_eq!(goat_launcher.total_cards, 1_000);
    assert_eq!(goat_launcher.running_cards, expected_launcher_running);
    assert_eq!(goat_launcher.needs_you_cards, expected_launcher_needs_you);
    assert_eq!(goat_launcher.unread_cards, expected_launcher_unread);
    assert_eq!(
        goat_launcher.lift_running_cards,
        expected_launcher_lift_running
    );
    assert_eq!(goat_launcher.latest_updated_at_ms, expected_launcher_latest);

    // D. Page all 1,000 launcher children 25 at a time with active-first order (0 dups, 0 misses).
    let mut paged_children: Vec<ShellCardRecord> = Vec::with_capacity(1_000);
    let mut child_cursor: Option<CardQueryCursor> = None;
    let mut child_pages = 0usize;
    loop {
        let page = cache
            .query_cards(
                1,
                ReadClass::Required,
                &CardQueryFilter {
                    archived: Some(false),
                    launcher_key: Some(launcher_key.clone()),
                    ..CardQueryFilter::default()
                },
                child_cursor.as_ref(),
                25,
            )
            .expect("launcher child page")
            .value;
        assert!(page.cards.len() <= 25);
        child_pages += 1;
        if page.has_more {
            let next = page.next_cursor.as_ref().expect("next cursor");
            assert!(
                next.sort_rank.is_some(),
                "launcher cursor must include sort_rank"
            );
        } else {
            assert!(page.next_cursor.is_none());
        }
        paged_children.extend(page.cards);
        child_cursor = page.next_cursor;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(child_pages, 40);
    assert_eq!(paged_children.len(), 1_000);
    let unique_children: BTreeSet<(String, String)> = paged_children
        .iter()
        .map(|c| (c.machine_id.clone(), c.thread_id.clone()))
        .collect();
    assert_eq!(unique_children.len(), 1_000);
    for pair in paged_children.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        let rank_a = card_child_sort_rank(effective_priority_flags(
            a.priority_flags,
            a.needs_you,
            a.running,
        ));
        let rank_b = card_child_sort_rank(effective_priority_flags(
            b.priority_flags,
            b.needs_you,
            b.running,
        ));
        assert!(
            (
                rank_a,
                std::cmp::Reverse(a.updated_at_ms),
                &a.thread_id,
                &a.machine_id
            ) < (
                rank_b,
                std::cmp::Reverse(b.updated_at_ms),
                &b.thread_id,
                &b.machine_id
            ),
            "launcher children must be strictly ordered by active-first rank then recency"
        );
    }

    // E. `get_shell_cards` fetches quiet launcher root + dedups + skips missing keys.
    let fetched = cache
        .get_shell_cards(
            1,
            ReadClass::Required,
            &[
                ShellCardKey {
                    machine_id: "env-hub".into(),
                    thread_id: "thr-goat2goat".into(),
                },
                ShellCardKey {
                    machine_id: "env-hub".into(),
                    thread_id: "thr-does-not-exist".into(),
                },
                ShellCardKey {
                    machine_id: "env-hub".into(),
                    thread_id: "thr-goat2goat".into(),
                },
            ],
        )
        .expect("get_shell_cards")
        .value;
    assert_eq!(fetched, vec![quiet_launcher_root]);

    // F. `EXPLAIN QUERY PLAN` for ALL 9 new query shapes (including launcher_key with cursor = None & Some)
    //    must use `SEARCH ... USING INDEX` and ZERO `SCAN shell_cards`!
    let launcher_cursor = CardQueryCursor {
        updated_at_ms: 1_800_000_500_000,
        thread_id: "thr-child-0500".into(),
        machine_id: "env-hub".into(),
        sort_rank: Some(1),
    };
    let plan_shapes: [(&str, CardQueryFilter, Option<&CardQueryCursor>); 10] = [
        (
            "root_order",
            CardQueryFilter {
                archived: Some(false),
                root_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
        ),
        (
            "machine_root_order",
            CardQueryFilter {
                machine_id: Some("env-hub".into()),
                archived: Some(false),
                root_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
        ),
        (
            "machine_project_root_order",
            CardQueryFilter {
                machine_id: Some("env-hub".into()),
                project_id: Some("proj-00".into()),
                archived: Some(false),
                root_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
        ),
        (
            "project_root_order",
            CardQueryFilter {
                project_id: Some("proj-00".into()),
                archived: Some(false),
                root_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
        ),
        (
            "root_priority",
            CardQueryFilter {
                archived: Some(false),
                root_only: Some(true),
                priority_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
        ),
        (
            "machine_root_priority",
            CardQueryFilter {
                machine_id: Some("env-hub".into()),
                archived: Some(false),
                root_only: Some(true),
                priority_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
        ),
        (
            "priority",
            CardQueryFilter {
                archived: Some(false),
                priority_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
        ),
        (
            "machine_priority",
            CardQueryFilter {
                machine_id: Some("env-hub".into()),
                archived: Some(false),
                priority_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
        ),
        (
            "launcher_children (cursor=None)",
            CardQueryFilter {
                archived: Some(false),
                launcher_key: Some(launcher_key.clone()),
                ..CardQueryFilter::default()
            },
            None,
        ),
        (
            "launcher_children (cursor=Some)",
            CardQueryFilter {
                archived: Some(false),
                launcher_key: Some(launcher_key.clone()),
                ..CardQueryFilter::default()
            },
            Some(&launcher_cursor),
        ),
    ];
    for (label, filter, cursor) in &plan_shapes {
        let plan = cache
            .explain_query_plan(1, ReadClass::Required, filter, *cursor, 60)
            .expect("explain")
            .value;
        let joined = plan.join(" | ");
        assert!(
            plan.iter()
                .any(|line| line.contains("SEARCH c USING INDEX")),
            "{label} must use SEARCH ... USING INDEX: {joined}"
        );
        assert!(
            !plan.iter().any(|line| {
                (line.starts_with("SCAN c") || line.starts_with("SCAN shell_cards"))
                    && !line.contains("USING INDEX")
            }),
            "{label} fell back to full-table SCAN: {joined}"
        );
    }

    // G. Cross-machine `clear_shell_machine` on `env-worker-01` (which hosts 200 folded children
    //    belonging to `env-hub:thr-goat2goat`!) keeps all 3 count tables 100% consistent.
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::ClearShellMachine {
                machine_id: "env-worker-01".into(),
            },
        )
        .expect("clear worker 1");
    assert!(
        cache
            .verify_consistency(1)
            .expect("verify after clear")
            .is_empty()
    );
    let after_clear = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary after clear")
        .value;
    assert_eq!(after_clear.machines.len(), 19);
    assert!(
        after_clear
            .projects
            .iter()
            .all(|p| p.machine_id != "env-worker-01")
    );
    assert_eq!(after_clear.launchers.len(), 1);
    let after_launcher = &after_clear.launchers[0];
    assert_eq!(after_launcher.total_cards, 1_000 - worker1_children);
    assert_eq!(
        after_launcher.running_cards,
        expected_launcher_running - worker1_running
    );
    assert_eq!(
        after_launcher.needs_you_cards,
        expected_launcher_needs_you - worker1_needs_you
    );
    assert_eq!(
        after_launcher.unread_cards,
        expected_launcher_unread - worker1_unread
    );
    assert_eq!(
        after_launcher.lift_running_cards,
        expected_launcher_lift_running - worker1_lift_running
    );
}

#[test]
fn schema_v2_migrates_cleanly_to_v4_with_backfilled_counts_and_indexes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("v2-migrate.sqlite");

    // Seed a genuine v2 SQLite database (pre-v3/v4 schema with active, archived, running, needs_you cards).
    {
        let conn = rusqlite::Connection::open(&db).expect("open v2");
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE scopes (
                 scope TEXT PRIMARY KEY NOT NULL,
                 baseline_seq INTEGER NOT NULL,
                 baseline BLOB NOT NULL,
                 cursor_seq INTEGER NOT NULL,
                 generation INTEGER NOT NULL
             );
             CREATE TABLE deltas (
                 scope TEXT NOT NULL,
                 seq INTEGER NOT NULL,
                 payload BLOB NOT NULL,
                 generation INTEGER NOT NULL,
                 PRIMARY KEY (scope, seq)
             ) WITHOUT ROWID;
             CREATE TABLE kv_entries (
                 key TEXT PRIMARY KEY NOT NULL,
                 value BLOB NOT NULL,
                 version INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 expires_at_ms INTEGER
             ) WITHOUT ROWID;
             CREATE TABLE shell_cards (
                 machine_id TEXT NOT NULL,
                 thread_id TEXT NOT NULL,
                 project_id TEXT NOT NULL,
                 parent_thread_id TEXT,
                 title TEXT NOT NULL,
                 title_folded TEXT NOT NULL,
                 status TEXT NOT NULL,
                 running INTEGER NOT NULL DEFAULT 0,
                 needs_you INTEGER NOT NULL DEFAULT 0,
                 archived INTEGER NOT NULL DEFAULT 0,
                 updated_at_ms INTEGER NOT NULL,
                 card_seq INTEGER NOT NULL DEFAULT 0,
                 payload BLOB NOT NULL DEFAULT X'',
                 generation INTEGER NOT NULL,
                 UNIQUE (machine_id, thread_id)
             );
             CREATE VIRTUAL TABLE shell_cards_fts USING fts5(
                 title,
                 content='shell_cards',
                 content_rowid='rowid',
                 tokenize='trigram remove_diacritics 1'
             );
             CREATE TRIGGER shell_cards_fts_ai AFTER INSERT ON shell_cards BEGIN
                 INSERT INTO shell_cards_fts(rowid, title) VALUES (new.rowid, new.title);
             END;
             CREATE TRIGGER shell_cards_fts_ad AFTER DELETE ON shell_cards BEGIN
                 INSERT INTO shell_cards_fts(shell_cards_fts, rowid, title) VALUES ('delete', old.rowid, old.title);
             END;
             CREATE TRIGGER shell_cards_fts_au AFTER UPDATE OF title ON shell_cards
             WHEN old.title IS NOT new.title BEGIN
                 INSERT INTO shell_cards_fts(shell_cards_fts, rowid, title) VALUES ('delete', old.rowid, old.title);
                 INSERT INTO shell_cards_fts(rowid, title) VALUES (new.rowid, new.title);
             END;
             CREATE TABLE shell_machine_counts (
                 machine_id TEXT PRIMARY KEY NOT NULL,
                 total_count INTEGER NOT NULL DEFAULT 0,
                 archived_count INTEGER NOT NULL DEFAULT 0,
                 running_count INTEGER NOT NULL DEFAULT 0,
                 needs_you_count INTEGER NOT NULL DEFAULT 0,
                 latest_updated_at_ms INTEGER NOT NULL DEFAULT 0
             ) WITHOUT ROWID;

             INSERT INTO shell_cards
                 (machine_id, thread_id, project_id, parent_thread_id, title, title_folded, status, running, needs_you, archived, updated_at_ms, card_seq, payload, generation)
             VALUES
                 ('m1', 't-ny', 'p1', NULL, 'Needs attention', 'needs attention', 'waiting', 0, 1, 0, 1000, 1, X'', 1),
                 ('m1', 't-run', 'p1', NULL, 'Running build', 'running build', 'running', 1, 0, 0, 2000, 2, X'', 1),
                 ('m1', 't-idle', 'p2', NULL, 'Idle thread', 'idle thread', 'idle', 0, 0, 0, 3000, 3, X'', 1),
                 ('m1', 't-arch', 'p2', NULL, 'Archived thread', 'archived thread', 'idle', 0, 1, 1, 4000, 4, X'', 1),
                 ('m2', 't-arch-only', 'p9', NULL, 'Archived only', 'archived only', 'idle', 0, 0, 1, 5000, 5, X'', 1);

             INSERT INTO shell_machine_counts
                 (machine_id, total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms)
             VALUES
                 ('m1', 3, 1, 1, 1, 4000),
                 ('m2', 0, 1, 0, 0, 5000);

             PRAGMA user_version = 2;",
        )
        .expect("seed v2");
    }

    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open & migrate v2->v4");
    assert!(
        cache
            .verify_consistency(1)
            .expect("verify migrated")
            .is_empty()
    );

    let summary = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary")
        .value;
    assert_eq!(summary.total_cards, 3);
    assert_eq!(summary.archived_cards, 2);
    assert_eq!(summary.total_roots, 3);
    assert_eq!(summary.machines.len(), 2);
    assert_eq!(summary.machines[0].machine_id, "m1");
    assert_eq!(summary.machines[0].root_cards, 3);
    assert_eq!(summary.machines[1].machine_id, "m2");
    assert_eq!(summary.machines[1].root_cards, 0);
    assert!(summary.launchers.is_empty());
    assert_eq!(summary.projects.len(), 2);
    assert_eq!(summary.projects[0].project_id, "p1");
    assert_eq!(summary.projects[0].root_cards, 2);
    assert_eq!(summary.projects[1].project_id, "p2");
    assert_eq!(summary.projects[1].root_cards, 1);

    // Priority backfill works immediately with indexed query plan.
    let priority = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                archived: Some(false),
                root_only: Some(true),
                priority_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
            10,
        )
        .expect("priority query")
        .value;
    let ids: Vec<&str> = priority
        .cards
        .iter()
        .map(|c| c.thread_id.as_str())
        .collect();
    assert_eq!(ids, vec!["t-run", "t-ny"]);

    let plan = cache
        .explain_query_plan(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                archived: Some(false),
                root_only: Some(true),
                priority_only: Some(true),
                ..CardQueryFilter::default()
            },
            None,
            10,
        )
        .expect("explain migrated")
        .value;
    assert!(
        plan.iter().any(|l| l.contains("SEARCH c USING INDEX")),
        "migrated db must use new v4 partial index: {plan:?}"
    );
}

#[test]
fn schema_v3_cjk_migrates_cleanly_to_v4_preserving_bigrams_and_backfilling_counts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("v3-cjk-migrate.sqlite");

    // Seed a genuine #6893 v3 database (with cjk_bigrams + bigram FTS5, without v4 root/launcher columns).
    {
        let conn = rusqlite::Connection::open(&db).expect("open v3");
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE scopes (
                 scope TEXT PRIMARY KEY NOT NULL,
                 baseline_seq INTEGER NOT NULL,
                 baseline BLOB NOT NULL,
                 cursor_seq INTEGER NOT NULL,
                 generation INTEGER NOT NULL
             );
             CREATE TABLE deltas (
                 scope TEXT NOT NULL,
                 seq INTEGER NOT NULL,
                 payload BLOB NOT NULL,
                 generation INTEGER NOT NULL,
                 PRIMARY KEY (scope, seq)
             ) WITHOUT ROWID;
             CREATE TABLE kv_entries (
                 key TEXT PRIMARY KEY NOT NULL,
                 value BLOB NOT NULL,
                 version INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 expires_at_ms INTEGER
             ) WITHOUT ROWID;
             CREATE TABLE shell_cards (
                 machine_id TEXT NOT NULL,
                 thread_id TEXT NOT NULL,
                 project_id TEXT NOT NULL,
                 parent_thread_id TEXT,
                 title TEXT NOT NULL,
                 title_folded TEXT NOT NULL,
                 cjk_bigrams TEXT,
                 status TEXT NOT NULL,
                 running INTEGER NOT NULL DEFAULT 0,
                 needs_you INTEGER NOT NULL DEFAULT 0,
                 archived INTEGER NOT NULL DEFAULT 0,
                 updated_at_ms INTEGER NOT NULL,
                 card_seq INTEGER NOT NULL DEFAULT 0,
                 payload BLOB NOT NULL DEFAULT X'',
                 generation INTEGER NOT NULL,
                 UNIQUE (machine_id, thread_id)
             );
             CREATE VIRTUAL TABLE shell_cards_fts USING fts5(
                 title, content='shell_cards', content_rowid='rowid', tokenize='trigram remove_diacritics 1'
             );
             CREATE VIRTUAL TABLE shell_cards_cjk_bigram_fts USING fts5(
                 cjk_bigrams, content='shell_cards', content_rowid='rowid', tokenize='unicode61'
             );
             CREATE TRIGGER shell_cards_cjk_bigram_ai AFTER INSERT ON shell_cards
             WHEN new.cjk_bigrams IS NOT NULL BEGIN
                 INSERT INTO shell_cards_cjk_bigram_fts(rowid, cjk_bigrams)
                 VALUES (new.rowid, new.cjk_bigrams);
             END;
             CREATE TABLE shell_machine_counts (
                 machine_id TEXT PRIMARY KEY NOT NULL,
                 total_count INTEGER NOT NULL DEFAULT 0,
                 archived_count INTEGER NOT NULL DEFAULT 0,
                 running_count INTEGER NOT NULL DEFAULT 0,
                 needs_you_count INTEGER NOT NULL DEFAULT 0,
                 latest_updated_at_ms INTEGER NOT NULL DEFAULT 0
             ) WITHOUT ROWID;

             INSERT INTO shell_cards
                 (machine_id, thread_id, project_id, title, title_folded, cjk_bigrams, status, running, needs_you, archived, updated_at_ms, generation)
             VALUES
                 ('m1', 't-cjk-run', 'p1', '배포 작업', '배포 작업', 'b00bc3000d3ec b00c79100c5c5', 'running', 1, 0, 0, 2000, 1),
                 ('m1', 't-en-idle', 'p2', 'English idle', 'english idle', NULL, 'idle', 0, 0, 0, 1000, 1);

             INSERT INTO shell_machine_counts
                 (machine_id, total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms)
             VALUES
                 ('m1', 2, 0, 1, 0, 2000);

             PRAGMA user_version = 3;",
        )
        .expect("seed v3");
    }

    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open & migrate v3->v4");
    assert!(cache.verify_consistency(1).expect("verify").is_empty());

    // 2-char CJK search still hits bigram index after v3->v4 upgrade.
    let cjk = cache
        .query_cards(
            1,
            ReadClass::Required,
            &CardQueryFilter {
                archived: Some(false),
                root_only: Some(true),
                search_query: Some("배포".into()),
                ..CardQueryFilter::default()
            },
            None,
            10,
        )
        .expect("query CJK after v3->v4")
        .value;
    assert_eq!(
        cjk.cards
            .iter()
            .map(|c| c.thread_id.as_str())
            .collect::<Vec<_>>(),
        vec!["t-cjk-run"]
    );

    // Root + priority backfill also succeeded.
    let summary = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary")
        .value;
    assert_eq!(summary.total_roots, 2);
    assert_eq!(summary.machines[0].root_cards, 2);
    assert_eq!(summary.projects.len(), 2);

    let conn = rusqlite::Connection::open(&db).expect("inspect v4");
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("user_version");
    assert_eq!(version, 4);
}
