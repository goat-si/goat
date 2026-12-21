use std::collections::HashSet;

use rusqlite::Connection;

use crate::error::CacheError;
use crate::shell_cards::{
    self, ShellCardCountFilter, ShellCardDelta, ShellCardKey, ShellCardPageQuery, ShellCardQuery,
    ShellCardUpsert, shell_cards_schema_sql,
};

fn mem_cards_conn() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory sqlite");
    conn.execute_batch(shell_cards_schema_sql())
        .expect("shell_cards schema");
    conn
}

fn make_card(
    env: &str,
    thread: &str,
    kind: &str,
    status: &str,
    owned: bool,
    unread: u32,
    ts: i64,
) -> ShellCardUpsert {
    ShellCardUpsert {
        environment_id: env.into(),
        thread_id: thread.into(),
        kind: kind.into(),
        title: format!("Title {env}/{thread}"),
        subtitle: format!("Sub {status}"),
        project_id: format!("proj-{env}"),
        status: status.into(),
        owned,
        unread_count: unread,
        sort_ts_ms: ts,
        json_blob: format!("{{\"env\":\"{env}\",\"thread\":\"{thread}\"}}"),
    }
}

#[test]
fn keyset_pagination_walks_all_rows_with_tie_breakers_without_duplicates_or_gaps() {
    let conn = mem_cards_conn();
    let mut cards = Vec::new();
    // Create 25 cards with deliberate timestamp ties and cross-env thread_id ties.
    for i in 0..25 {
        let ts = 1_000 + (i / 5) * 100; // 5 cards per timestamp bucket
        let env = if i % 2 == 0 { "env-a" } else { "env-b" };
        let thread = format!("thr-{:02}", i % 10); // deliberate thread_id overlap across envs
        cards.push(make_card(env, &thread, "thread", "active", true, 1, ts));
    }
    // Deduplicate expected keys since (env, thread) is unique.
    let expected_keys: HashSet<(String, String)> = cards
        .iter()
        .map(|c| (c.environment_id.clone(), c.thread_id.clone()))
        .collect();
    shell_cards::upsert_cards(&conn, &cards).expect("upsert");

    let mut seen: Vec<(i64, String, String)> = Vec::new();
    let mut cursor = None;
    let mut pages = 0u32;
    loop {
        let page = shell_cards::query_page_keyset(
            &conn,
            &ShellCardPageQuery {
                limit: Some(4),
                cursor: cursor.clone(),
                ..ShellCardPageQuery::default()
            },
        )
        .expect("query page");
        pages += 1;
        for item in &page.items {
            seen.push((
                item.sort_ts_ms,
                item.thread_id.clone(),
                item.environment_id.clone(),
            ));
        }
        if !page.has_more {
            assert!(page.next_cursor.is_none());
            break;
        }
        assert!(page.next_cursor.is_some());
        cursor = page.next_cursor;
        assert!(pages <= 20, "pagination loop did not terminate");
    }

    assert_eq!(seen.len(), expected_keys.len());
    // Strictly descending by (sort_ts_ms, thread_id, environment_id).
    for pair in seen.windows(2) {
        assert!(
            pair[0] > pair[1],
            "out of keyset order: {:?} vs {:?}",
            pair[0],
            pair[1]
        );
    }
    let visited_keys: HashSet<(String, String)> =
        seen.into_iter().map(|(_, t, e)| (e, t)).collect();
    assert_eq!(visited_keys, expected_keys);
}

#[test]
fn shell_card_counts_break_down_by_machine_status_kind_and_owned_only() {
    let conn = mem_cards_conn();
    let cards = vec![
        make_card("env-1", "t1", "thread", "waiting", true, 3, 500),
        make_card("env-1", "t2", "thread", "active", false, 1, 400),
        make_card("env-1", "b1", "bot", "pinned", true, 2, 600),
        make_card("env-2", "t3", "thread", "waiting", true, 4, 700),
        make_card("env-2", "i1", "inbox", "idle", false, 0, 300),
    ];
    shell_cards::upsert_cards(&conn, &cards).expect("upsert");

    let all = shell_cards::counts(&conn, &ShellCardCountFilter::default()).expect("all counts");
    assert_eq!(all.total, 5);
    assert_eq!(all.owned_total, 3);
    assert_eq!(all.unread_total, 10);
    assert_eq!(all.by_environment.len(), 2);
    assert_eq!(all.by_environment[0].key, "env-1");
    assert_eq!(all.by_environment[0].count, 3);
    assert_eq!(all.by_environment[0].unread_total, 6);

    let owned = shell_cards::counts(
        &conn,
        &ShellCardCountFilter {
            owned_only: true,
            ..ShellCardCountFilter::default()
        },
    )
    .expect("owned counts");
    assert_eq!(owned.total, 3);
    assert_eq!(owned.owned_total, 3);
    assert_eq!(owned.unread_total, 9);

    let env1_threads = shell_cards::counts(
        &conn,
        &ShellCardCountFilter {
            environment_id: Some("env-1".into()),
            kind: Some("thread".into()),
            owned_only: false,
        },
    )
    .expect("env1 thread counts");
    assert_eq!(env1_threads.total, 2);
    assert_eq!(env1_threads.owned_total, 1);
    assert_eq!(env1_threads.unread_total, 4);
}

#[test]
fn delta_upsert_prune_and_atomic_environment_sync_preserve_other_scopes() {
    let conn = mem_cards_conn();
    shell_cards::upsert_cards(
        &conn,
        &[
            make_card("env-1", "t1", "thread", "active", true, 0, 100),
            make_card("env-1", "t2", "thread", "idle", true, 0, 200),
            make_card("env-1", "b1", "bot", "pinned", true, 1, 300),
            make_card("env-2", "t9", "thread", "waiting", true, 2, 150),
        ],
    )
    .expect("seed");

    // Delta: upsert t3, delete t2, prune env-1 cards older than 150 (removes t1).
    let delta_report = shell_cards::apply_delta(
        &conn,
        &ShellCardDelta {
            upserts: vec![make_card("env-1", "t3", "thread", "waiting", true, 5, 400)],
            deletes: vec![ShellCardKey {
                environment_id: "env-1".into(),
                thread_id: "t2".into(),
            }],
            prune_environment_id: Some("env-1".into()),
            prune_before_ts_ms: Some(150),
        },
    )
    .expect("apply_delta");
    assert_eq!(delta_report.upserted, 1);
    assert_eq!(delta_report.deleted, 1);
    assert_eq!(delta_report.pruned, 1);
    assert!(
        shell_cards::get_card(&conn, "env-1", "t1")
            .expect("g")
            .is_none()
    );
    assert!(
        shell_cards::get_card(&conn, "env-1", "t2")
            .expect("g")
            .is_none()
    );
    assert!(
        shell_cards::get_card(&conn, "env-1", "t3")
            .expect("g")
            .is_some()
    );
    assert!(
        shell_cards::get_card(&conn, "env-1", "b1")
            .expect("g")
            .is_some()
    );
    assert!(
        shell_cards::get_card(&conn, "env-2", "t9")
            .expect("g")
            .is_some()
    );

    // Atomic sync scoped to env-1 + kind="thread" replaces t3 with t4 without touching env-1/b1 or env-2/t9.
    let sync = shell_cards::sync_environment_atomic(
        &conn,
        "env-1",
        Some("thread"),
        &[make_card("env-1", "t4", "thread", "active", true, 0, 500)],
    )
    .expect("sync");
    assert_eq!(sync.upserted, 1);
    assert_eq!(sync.pruned, 1);
    assert!(
        shell_cards::get_card(&conn, "env-1", "t3")
            .expect("g")
            .is_none()
    );
    assert!(
        shell_cards::get_card(&conn, "env-1", "t4")
            .expect("g")
            .is_some()
    );
    assert!(
        shell_cards::get_card(&conn, "env-1", "b1")
            .expect("g")
            .is_some()
    );
    assert!(
        shell_cards::get_card(&conn, "env-2", "t9")
            .expect("g")
            .is_some()
    );

    // Rejects mismatched environment_id inside sync_environment_atomic.
    assert!(matches!(
        shell_cards::sync_environment_atomic(
            &conn,
            "env-1",
            None,
            &[make_card("env-2", "bad", "thread", "idle", true, 0, 1)]
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // Legacy M1-0 ShellCardQuery works seamlessly.
    let records = shell_cards::query_cards(
        &conn,
        &ShellCardQuery {
            environment_id: Some("env-1".into()),
            kind: None,
            limit: Some(10),
        },
    )
    .expect("query_cards");
    assert_eq!(records.len(), 2);
}

#[test]
fn keyset_tuple_pagination_uses_composite_index_seek_without_table_scan() {
    let conn = mem_cards_conn();
    let mut batch = Vec::with_capacity(200);
    for i in 0..200 {
        batch.push(make_card(
            if i % 2 == 0 { "env-a" } else { "env-b" },
            &format!("thr-{i:04}"),
            "thread",
            "active",
            true,
            0,
            10_000 - i,
        ));
    }
    shell_cards::upsert_cards(&conn, &batch).expect("seed 200");

    let global_plan: String = conn
        .query_row(
            "EXPLAIN QUERY PLAN
             SELECT environment_id, thread_id, kind, title, subtitle, project_id, status, owned,
                    unread_count, sort_ts_ms, json_blob
             FROM shell_cards
             WHERE (sort_ts_ms, thread_id, environment_id) < (?1, ?2, ?3)
             ORDER BY sort_ts_ms DESC, thread_id DESC, environment_id DESC
             LIMIT 11",
            rusqlite::params![9_900_i64, "thr-0100", "env-a"],
            |r| r.get(3),
        )
        .expect("explain global");
    assert!(
        global_plan.contains("SEARCH shell_cards USING")
            && global_plan.contains("INDEX shell_cards_keyset_all"),
        "expected composite index seek on shell_cards_keyset_all, got: {global_plan}"
    );
    assert!(
        !global_plan.contains("USE TEMP B-TREE"),
        "unexpected temp B-tree in keyset plan: {global_plan}"
    );

    let env_plan: String = conn
        .query_row(
            "EXPLAIN QUERY PLAN
             SELECT environment_id, thread_id, kind, title, subtitle, project_id, status, owned,
                    unread_count, sort_ts_ms, json_blob
             FROM shell_cards
             WHERE environment_id = ?1 AND (sort_ts_ms, thread_id) < (?2, ?3)
             ORDER BY sort_ts_ms DESC, thread_id DESC, environment_id DESC
             LIMIT 11",
            rusqlite::params!["env-a", 9_900_i64, "thr-0100"],
            |r| r.get(3),
        )
        .expect("explain env");
    assert!(
        env_plan.contains("SEARCH shell_cards USING")
            && env_plan.contains("INDEX shell_cards_keyset_env"),
        "expected composite index seek on shell_cards_keyset_env, got: {env_plan}"
    );
}

#[test]
fn upsert_cards_skips_identical_rows_without_sqlite_writes_or_update_triggers() {
    let conn = mem_cards_conn();
    conn.execute_batch(
        "CREATE TABLE audit_updates (n INTEGER NOT NULL);
         CREATE TRIGGER audit_shell_cards_au AFTER UPDATE ON shell_cards BEGIN
             INSERT INTO audit_updates (n) VALUES (1);
         END;",
    )
    .expect("install audit trigger");

    let initial = vec![
        make_card("env-1", "t1", "thread", "active", true, 1, 1_000),
        make_card("env-1", "t2", "thread", "idle", false, 0, 2_000),
        make_card("env-2", "b1", "bot", "pinned", true, 3, 3_000),
    ];
    assert_eq!(shell_cards::upsert_cards(&conn, &initial).expect("seed"), 3);

    let total_before = conn.total_changes();
    let reupsert_count = shell_cards::upsert_cards(&conn, &initial).expect("re-upsert unchanged");
    let total_after = conn.total_changes();
    let trigger_fires: i64 = conn
        .query_row("SELECT COUNT(*) FROM audit_updates", [], |r| r.get(0))
        .expect("count audit");

    assert_eq!(
        reupsert_count, 0,
        "identical re-upsert must report 0 modified rows"
    );
    assert_eq!(
        total_after - total_before,
        0,
        "identical re-upsert must perform 0 SQLite row writes"
    );
    assert_eq!(
        trigger_fires, 0,
        "identical re-upsert must fire 0 AFTER UPDATE triggers"
    );

    // Changing a single field on one card updates ONLY that card.
    let mut mixed = initial.clone();
    mixed[1].unread_count = 7;
    let mixed_count = shell_cards::upsert_cards(&conn, &mixed).expect("mixed upsert");
    let trigger_fires_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM audit_updates", [], |r| r.get(0))
        .expect("count audit after");
    assert_eq!(mixed_count, 1);
    assert_eq!(trigger_fires_after, 1);
    assert_eq!(
        shell_cards::get_card(&conn, "env-1", "t2")
            .expect("get t2")
            .expect("t2 exists")
            .unread_count,
        7
    );
}
