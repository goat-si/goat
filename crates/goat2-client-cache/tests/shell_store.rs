//! Unified Rust shell store (`kv_entries` + indexed `shell_cards` + `shell_machine_counts` + FTS5):
//! v1->v2 migration, atomic delta upserts with zero-WAL no-ops, 10,000-card indexed paging & search across
//! 100 machines, O(1) `shell_summary`, and `trim_memory` preservation.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_client_cache::{
    CacheConfig, CacheWrite, CardQueryCursor, CardQueryFilter, ClientCache, QuiesceOutcome,
    ReadClass, ShellCardKey, ShellCardRecord, WriteClass,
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
fn schema_v2_migrates_to_v3_and_backfills_cjk_bigrams_leaving_ascii_null() {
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
        ClientCache::open(&db_path, 1, CacheConfig::default()).expect("open migrates v2->v3");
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
    assert_eq!(version, 3);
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
