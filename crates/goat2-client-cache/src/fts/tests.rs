use rusqlite::Connection;

use crate::fts::{self, FtsSearchQuery, build_safe_fts_query, fts_schema_sql};
use crate::shell_cards::{self, ShellCardUpsert, shell_cards_schema_sql};

fn mem_fts_conn() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory sqlite");
    conn.execute_batch(shell_cards_schema_sql())
        .expect("shell_cards schema");
    conn.execute_batch(fts_schema_sql()).expect("fts schema");
    conn
}

#[allow(
    clippy::too_many_arguments,
    reason = "concise positional fixture builder for FTS5 card tests"
)]
fn card(
    env: &str,
    id: &str,
    kind: &str,
    title: &str,
    subtitle: &str,
    project: &str,
    owned: bool,
    ts: i64,
) -> ShellCardUpsert {
    ShellCardUpsert {
        environment_id: env.into(),
        thread_id: id.into(),
        kind: kind.into(),
        title: title.into(),
        subtitle: subtitle.into(),
        project_id: project.into(),
        status: "active".into(),
        owned,
        unread_count: 0,
        sort_ts_ms: ts,
        json_blob: "{}".into(),
    }
}

#[test]
fn fts5_triggers_sync_insert_update_delete_and_pass_integrity_check() {
    let conn = mem_fts_conn();
    shell_cards::upsert_cards(
        &conn,
        &[
            card(
                "env-1",
                "t1",
                "thread",
                "Deploy Kubernetes cluster",
                "Staging rollout checklist",
                "infra-prod",
                true,
                100,
            ),
            card(
                "env-1",
                "t2",
                "thread",
                "Fix SQLite WAL checkpoint",
                "Mentions Kubernetes sidecar in subtitle",
                "mobile-native",
                true,
                200,
            ),
            card(
                "env-2",
                "b1",
                "bot",
                "한글 프로젝트 배포 봇",
                "Café résumé review",
                "goat-native",
                false,
                300,
            ),
        ],
    )
    .expect("seed");

    // Weighted BM25 ranks title match (t1) above subtitle-only match (t2).
    let hits = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "kuber".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("search");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].thread_id, "t1");
    assert_eq!(hits[1].thread_id, "t2");

    // Diacritic folding and Unicode/Korean search work cleanly.
    let cafe = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "cafe resume".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("diacritics");
    assert_eq!(cafe.len(), 1);
    assert_eq!(cafe[0].thread_id, "b1");

    let ko = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "한글 배포".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("korean");
    assert_eq!(ko.len(), 1);
    assert_eq!(ko[0].thread_id, "b1");

    // Owned-only filter excludes unowned b1.
    let owned_ko = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "한글".into(),
            owned_only: true,
            ..FtsSearchQuery::default()
        },
    )
    .expect("owned filter");
    assert!(owned_ko.is_empty());

    // Update t1 title: old term disappears, new term matches, no duplicates.
    shell_cards::upsert_cards(
        &conn,
        &[card(
            "env-1",
            "t1",
            "thread",
            "Migrate Nomad cluster",
            "Staging rollout checklist",
            "infra-prod",
            true,
            400,
        )],
    )
    .expect("update t1");
    let after_update = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "kubernetes".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("search after update");
    assert_eq!(after_update.len(), 1);
    assert_eq!(after_update[0].thread_id, "t2");

    let nomad = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "nomad".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("search nomad");
    assert_eq!(nomad.len(), 1);
    assert_eq!(nomad[0].thread_id, "t1");

    // Delete t2 and verify FTS integrity passes.
    assert!(shell_cards::delete_card(&conn, "env-1", "t2").expect("delete"));
    let gone = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "kubernetes".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("search after delete");
    assert!(gone.is_empty());
    fts::verify_fts_integrity(&conn).expect("fts integrity check");
    fts::rebuild_fts_index(&conn).expect("fts rebuild");
    fts::verify_fts_integrity(&conn).expect("fts integrity after rebuild");
}

#[test]
fn fts5_escaping_never_panics_or_errors_on_adversarial_inputs() {
    let conn = mem_fts_conn();
    shell_cards::upsert_cards(
        &conn,
        &[card(
            "env-1",
            "t1",
            "thread",
            "feat/native-m1-c OR NOT NEAR",
            "quoted \"hello\" : ^ * ()",
            "proj:1",
            true,
            100,
        )],
    )
    .expect("seed");

    let adversarial = [
        "",
        "   \t\n  ",
        "\"\"\"\"\"",
        "***:::^^^---+++((()))",
        "OR",
        "AND NOT NEAR/0 ()",
        "title:foo^2 -bar +baz*",
        "'; DROP TABLE shell_cards; --",
        "hello\0world\x07\x1b[31m",
        "feat/native-m1-c",
        &"token ".repeat(100),
        &"🔥".repeat(600),
    ];

    for raw in adversarial {
        let res = fts::search_shell_cards(
            &conn,
            &FtsSearchQuery {
                query: raw.to_owned(),
                limit: Some(10),
                ..FtsSearchQuery::default()
            },
        );
        assert!(res.is_ok(), "FTS query failed for input {raw:?}: {res:?}");
    }

    // Verify slash-delimited branch name actually matches the seeded card.
    let branch_hits = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "feat/native-m1-c".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("branch search");
    assert_eq!(branch_hits.len(), 1);
    assert_eq!(branch_hits[0].thread_id, "t1");

    // Punctuation-only produces None so SQLite MATCH is never invoked.
    assert!(build_safe_fts_query("\"\"\"***:::").is_none());
}

#[test]
fn fts5_integrity_check_detects_external_content_divergence_and_decomposed_unicode_matches() {
    let conn = mem_fts_conn();
    shell_cards::upsert_cards(
        &conn,
        &[card(
            "env-1",
            "t1",
            "thread",
            "caféine synthesis",
            "composed diacritic title",
            "proj-u",
            true,
            100,
        )],
    )
    .expect("seed");

    // Decomposed Unicode query ("cafe\u{0301}ine") must match composed "caféine".
    let decomposed_hits = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "cafe\u{0301}ine".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("decomposed search");
    assert_eq!(decomposed_hits.len(), 1);
    assert_eq!(decomposed_hits[0].thread_id, "t1");

    // Deliberately bypass the update trigger to induce external-content divergence.
    conn.execute_batch("DROP TRIGGER shell_cards_au;")
        .expect("drop au trigger");
    conn.execute(
        "UPDATE shell_cards SET title = 'diverged title' WHERE thread_id = 't1'",
        [],
    )
    .expect("bypass update");

    // rank = 1 integrity-check MUST detect the mismatch against backing shell_cards!
    assert!(
        fts::verify_fts_integrity(&conn).is_err(),
        "expected external-content integrity check to catch divergence"
    );

    // Rebuild restores full consistency and passes integrity check.
    fts::rebuild_fts_index(&conn).expect("rebuild");
    fts::verify_fts_integrity(&conn).expect("integrity passes after rebuild");
}
