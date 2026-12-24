//! The library: Schema 5 migration, pages, cursors, facets, its own changes and summaries.

use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{
    ArtifactFacetCount, ArtifactPurpose, ArtifactPurposeSource, ArtifactSearchIn, ArtifactSort,
    ArtifactSourceKind, ArtifactView,
};

use super::library_bench_tests::{Mix, Row, matches, reference, seed};
use super::tests::{config, create_req, open, replace};
use super::*;

const VIEWS: [ArtifactView; 4] = [
    ArtifactView::All,
    ArtifactView::Opened,
    ArtifactView::Starred,
    ArtifactView::Archived,
];
const SORTS: [ArtifactSort; 3] = [
    ArtifactSort::Updated,
    ArtifactSort::Created,
    ArtifactSort::Title,
];

fn page(filter: LibraryFilter, sort: ArtifactSort) -> LibraryQuery {
    LibraryQuery {
        filter,
        sort,
        limit: Some(60),
        cursor: None,
    }
}

fn all_ids(store: &ArtifactStore, mut query: LibraryQuery) -> Vec<String> {
    let mut ids = Vec::new();
    loop {
        let page = store.query(&query).unwrap();
        ids.extend(page.items.iter().map(|a| a.artifact_id.as_str().to_owned()));
        match page.next_cursor {
            Some(cursor) => query.cursor = Some(cursor),
            None => return ids,
        }
    }
}

#[test]
fn every_view_sort_and_filter_pages_exactly_like_a_sorted_list() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let rows = seed(&store, 1_500, Mix::Even);
    for view in VIEWS {
        for filter in super::library_bench_tests::filters(&view, true) {
            for sort in SORTS {
                let expected = reference(&rows, &filter, &sort);
                let ids = all_ids(&store, page(filter.clone(), sort.clone()));
                assert_eq!(ids, expected, "{filter:?} {sort:?}");
            }
        }
    }
}

#[test]
fn no_page_needs_a_sort_step() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let conn = store.reader().unwrap();
    for view in VIEWS {
        for mut filter in super::library_bench_tests::filters(&view, true) {
            for content in [false, true] {
                if content {
                    filter.search_in = ArtifactSearchIn::Content;
                }
                for sort in SORTS {
                    let query = page(filter.clone(), sort);
                    let (sql, args, _) = library::page_sql(&query, 40).unwrap();
                    let plan: Vec<String> = conn
                        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                        .unwrap()
                        .query_map(rusqlite::params_from_iter(args), |r| r.get(3))
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap();
                    assert!(plan[0].contains("INDEX lib_"), "{query:?}: {plan:?}");
                    assert!(
                        !plan.iter().any(|p| p.contains("TEMP B-TREE")),
                        "{query:?}: {plan:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_cursor_works_only_with_its_own_filter_and_sort() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    seed(&store, 300, Mix::Even);
    let first = page(LibraryFilter::default(), ArtifactSort::Title);
    let cursor = store.query(&first).unwrap().next_cursor.unwrap();
    let with = |cursor: String, sort: ArtifactSort, view: ArtifactView| {
        let mut query = page(
            LibraryFilter {
                view,
                ..Default::default()
            },
            sort,
        );
        query.cursor = Some(cursor);
        store.query(&query)
    };
    assert!(with(cursor.clone(), ArtifactSort::Title, ArtifactView::All).is_ok());
    let hash_and_id = cursor.rsplit_once('.').unwrap().0;
    for (bad, sort, view) in [
        (cursor.clone(), ArtifactSort::Created, ArtifactView::All),
        (cursor.clone(), ArtifactSort::Title, ArtifactView::Starred),
        (
            format!("{hash_and_id}.0"),
            ArtifactSort::Title,
            ArtifactView::All,
        ),
        (
            format!("{hash_and_id}.zz"),
            ArtifactSort::Title,
            ArtifactView::All,
        ),
        (
            format!("{hash_and_id}.ff"),
            ArtifactSort::Title,
            ArtifactView::All,
        ),
        ("q1.".into(), ArtifactSort::Title, ArtifactView::All),
        ("c1.5.art_x".into(), ArtifactSort::Title, ArtifactView::All),
        ("q".repeat(40_000), ArtifactSort::Title, ArtifactView::All),
    ] {
        let refused = with(bad, sort, view).unwrap_err();
        assert_eq!(refused.code, ArtifactErrorCode::InvalidRequest);
    }
    for limit in [0, 61] {
        let mut query = page(LibraryFilter::default(), ArtifactSort::Updated);
        query.limit = Some(limit);
        assert_eq!(
            store.query(&query).unwrap_err().code,
            ArtifactErrorCode::InvalidRequest
        );
    }
}

#[test]
fn facets_count_what_each_other_value_would_show() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let rows = seed(&store, 1_500, Mix::Even);
    let total = |filter: &LibraryFilter| rows.iter().filter(|r| matches(r, filter)).count() as u64;
    let brute = |values: Vec<String>, set: &dyn Fn(&str) -> LibraryFilter| {
        let mut out: Vec<ArtifactFacetCount> = values
            .into_iter()
            .map(|value| ArtifactFacetCount {
                count: total(&set(&value)),
                value,
            })
            .filter(|c| c.count > 0)
            .collect();
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
        out
    };
    let values = |get: &dyn Fn(&Row) -> Option<String>| {
        let mut all: Vec<String> = rows.iter().filter_map(get).collect();
        all.sort();
        all.dedup();
        all
    };
    let enumerated = |v: &str| serde_json::Value::String(v.to_owned());
    for view in VIEWS {
        for filter in super::library_bench_tests::filters(&view, true) {
            let got = store.facets(&filter).unwrap();
            assert_eq!(got.total, total(&filter), "{filter:?}");
            for (n, view) in VIEWS.iter().enumerate() {
                let other = LibraryFilter {
                    view: view.clone(),
                    ..filter.clone()
                };
                assert_eq!(got.by_view[n].value, view.as_str());
                assert_eq!(got.by_view[n].count, total(&other), "{filter:?} {view:?}");
            }
            let kinds = brute(values(&|r| Some(r.kind.into())), &|v| LibraryFilter {
                kind: serde_json::from_value(enumerated(v)).ok(),
                ..filter.clone()
            });
            assert_eq!(got.by_kind, kinds, "{filter:?}");
            let purposes = brute(values(&|r| Some(r.purpose.into())), &|v| LibraryFilter {
                purpose: serde_json::from_value(enumerated(v)).ok(),
                ..filter.clone()
            });
            assert_eq!(got.by_purpose, purposes, "{filter:?}");
            let mut projects = brute(values(&|r| r.project.clone()), &|v| LibraryFilter {
                project_id: Some(v.to_owned()),
                ..filter.clone()
            });
            projects.truncate(50);
            assert_eq!(got.by_project, projects, "{filter:?}");
        }
    }
}

#[test]
fn library_changes_keep_versions_bytes_and_the_updated_time() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(1_000));
    let clock = now.clone();
    let mut config = config(dir.path());
    config.clock = Arc::new(move || clock.load(Ordering::SeqCst));
    let store = ArtifactStore::open(config).unwrap().0;
    let made = store.create(create_req("Plan", "text")).unwrap().artifact;
    let id = made.artifact_id.clone();
    let usage = store.usage().unwrap();
    let ids = |view: ArtifactView| {
        all_ids(
            &store,
            page(
                LibraryFilter {
                    view,
                    ..Default::default()
                },
                ArtifactSort::Updated,
            ),
        )
        .len()
    };

    now.store(2_000, Ordering::SeqCst);
    let archived = store.set_archived(&id, true).unwrap();
    assert_eq!(archived.artifact.archived_at_ms, Some(2_000));
    now.store(3_000, Ordering::SeqCst);
    let again = store.set_archived(&id, true).unwrap();
    assert_eq!(
        again.artifact.archived_at_ms,
        Some(2_000),
        "the first time stays"
    );
    assert_eq!(
        (ids(ArtifactView::All), ids(ArtifactView::Archived)),
        (0, 1)
    );
    let opened = store.mark_opened(&id).unwrap();
    assert_eq!(opened.artifact.last_opened_at_ms, Some(3_000));
    assert_eq!(
        ids(ArtifactView::Opened),
        0,
        "an archived artifact shows only as archived"
    );
    let back = store.set_archived(&id, false).unwrap();
    assert_eq!(back.artifact.archived_at_ms, None);
    assert_eq!(
        (ids(ArtifactView::Opened), ids(ArtifactView::Archived)),
        (1, 0)
    );

    let person = store
        .set_purpose(&id, Some(&ArtifactPurpose::Guide))
        .unwrap();
    assert_eq!(person.artifact.purpose, Some(ArtifactPurpose::Guide));
    assert_eq!(
        person.artifact.purpose_source,
        Some(ArtifactPurposeSource::Person)
    );
    let rule = store.set_purpose(&id, None).unwrap();
    assert_eq!(
        rule.artifact.purpose_source,
        Some(ArtifactPurposeSource::Rule)
    );

    assert_eq!(rule.artifact.updated_at_ms, made.updated_at_ms);
    assert_eq!(rule.versions.len(), 1);
    assert_eq!(store.usage().unwrap(), usage);
    assert_eq!(store.read(&id, None).unwrap().text, "text");
    let missing = ArtifactId::new(format!("art_{}", "0".repeat(32)));
    for refused in [
        store.set_archived(&missing, true),
        store.mark_opened(&missing),
        store.set_purpose(&missing, None),
    ] {
        assert_eq!(refused.unwrap_err().code, ArtifactErrorCode::NotFound);
    }
    assert_eq!(
        store
            .set_purpose(&id, Some(&ArtifactPurpose::Unknown("x".into())))
            .unwrap_err()
            .code,
        ArtifactErrorCode::InvalidRequest
    );
}

#[test]
fn the_revision_moves_with_every_change_and_never_with_a_read() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let query = page(LibraryFilter::default(), ArtifactSort::Updated);
    let revision = || store.query(&query).unwrap().revision;
    let id = store
        .create(create_req("a", "1"))
        .unwrap()
        .artifact
        .artifact_id;
    let mut last = revision();
    assert_eq!(last, revision());
    assert_eq!(last, store.facets(&query.filter).unwrap().revision);
    let mut moved = |what: &str| {
        let next = revision();
        assert_ne!(next, last, "{what}");
        last = next;
    };
    store.update(replace(&id, 1, "2")).unwrap();
    moved("update");
    store.rename(&id, "b").unwrap();
    moved("rename");
    store.set_starred(&id, true).unwrap();
    moved("star");
    store.pin_version(&id, 1).unwrap();
    moved("pin");
    store.set_archived(&id, true).unwrap();
    moved("archive");
    store.mark_opened(&id).unwrap();
    moved("open");
    store
        .delete(&DeleteArtifact {
            request: None,
            artifact_id: id,
            expected_version: None,
        })
        .unwrap();
    moved("delete");
}

#[test]
fn titles_are_found_in_any_width_case_and_composition() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let id = store
        .create(create_req(
            "Ｒelease \u{1107}\u{1162}\u{1111}\u{1169} 보고서",
            "x",
        ))
        .unwrap()
        .artifact
        .artifact_id;
    let hits = |text: &str| {
        let filter = LibraryFilter {
            query: Some(text.into()),
            ..Default::default()
        };
        all_ids(&store, page(filter, ArtifactSort::Updated)).len()
    };
    for found in [
        "release",
        "RELEASE",
        "배포",
        "보고 rel",
        "  ",
        "\u{1107}\u{1162}\u{1111}\u{1169}",
    ] {
        assert_eq!(hits(found), 1, "{found}");
    }
    assert_eq!(hits("release plan"), 0);
    assert_eq!(hits("%"), 0, "no pattern characters");
    store.rename(&id, "Other").unwrap();
    assert_eq!((hits("release"), hits("other")), (0, 1));
}

#[test]
fn a_deleted_thread_leaves_no_source_id_behind() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let mut req = create_req("a", "x");
    req.thread_id = Some(ThreadId::new("thr_1"));
    let made = store.create(req).unwrap().artifact;
    assert_eq!(made.source_kind, Some(ArtifactSourceKind::Thread));
    assert_eq!(made.source_id.as_deref(), Some("thr_1"));
    store.detach_thread(&ThreadId::new("thr_1")).unwrap();
    let left = store.get(&made.artifact_id).unwrap();
    assert_eq!(left.source_kind, Some(ArtifactSourceKind::Thread));
    assert_eq!((left.source_id, left.thread_id), (None, None));
}

#[test]
fn previews_answer_readable_text_and_leave_unknown_versions_out() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let page = "<style>p{color:red}</style><h1>배포 &amp; plan</h1><script>secret()</script><p>a<b>b</b></p>";
    let a = store.create(create_req("a", page)).unwrap().artifact;
    let mut long = create_req("b", &"가나다 😀 ".repeat(1_000));
    long.kind = ArtifactKind::Markdown;
    let b = store.create(long).unwrap().artifact;
    let gone = ArtifactVersionId::new(format!("artv_{}", "0".repeat(32)));
    let ids = [b.latest_version_id, gone, a.latest_version_id];
    let got = store.previews(&ids).unwrap().previews;
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].artifact_id, b.artifact_id);
    assert!(got[0].truncated && got[0].text.len() <= 2_048 && got[0].text.len() > 2_030);
    assert_eq!(got[1].text, "배포 & plan a b");
    assert!(!got[1].truncated);
    for bad in [
        vec![],
        vec![ids[0].clone(); 41],
        vec![ArtifactVersionId::new("x")],
    ] {
        assert_eq!(
            store.previews(&bad).unwrap_err().code,
            ArtifactErrorCode::InvalidRequest
        );
    }
}

/// A schema 4 store with two artifacts, and its database path.
fn schema_4(dir: &Path) -> (Vec<ArtifactRecord>, PathBuf) {
    let store = open(dir);
    let mut req = create_req("ＡBC 계획", "one");
    req.thread_id = Some(ThreadId::new("thr_1"));
    let rows = vec![
        store.create(req).unwrap().artifact,
        store.create(create_req("b", "two")).unwrap().artifact,
    ];
    schema_v5::undo(&store.writer());
    (rows, store.inner.db_path.clone())
}

fn copy_of(db: &Path) -> PathBuf {
    db.with_file_name("artifacts.sqlite.pre-v5.bak")
}

#[test]
fn schema_4_moves_to_5_and_leaves_a_schema_4_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (rows, db) = schema_4(dir.path());
    let store = open(dir.path());
    assert_eq!(sqlite::user_version(&store.writer()).unwrap(), 5);
    let first = store.get(&rows[0].artifact_id).unwrap();
    assert_eq!(first.title, rows[0].title);
    assert_eq!(first.source_kind, Some(ArtifactSourceKind::Thread));
    assert_eq!(store.get(&rows[1].artifact_id).unwrap().source_kind, None);
    let filter = LibraryFilter {
        query: Some("abc 계획".into()),
        ..Default::default()
    };
    assert_eq!(
        all_ids(&store, page(filter, ArtifactSort::Updated)).len(),
        1
    );
    let copy = rusqlite::Connection::open(copy_of(&db)).unwrap();
    assert_eq!(sqlite::user_version(&copy).unwrap(), 4);
    let count: i64 = copy
        .query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2);
}

#[test]
fn a_migration_without_its_copy_does_not_run() {
    let dir = tempfile::tempdir().unwrap();
    let (_, db) = schema_4(dir.path());
    std::fs::create_dir(copy_of(&db)).unwrap();
    let refused = ArtifactStore::open(config(dir.path())).unwrap_err();
    assert_eq!(refused.code, ArtifactErrorCode::IoError);
    let conn = rusqlite::Connection::open(&db).unwrap();
    assert_eq!(sqlite::user_version(&conn).unwrap(), 4);
}

#[test]
fn a_migration_stopped_anywhere_finishes_at_the_next_open() {
    for point in [
        FailPoint::AfterMigrationBackup,
        FailPoint::DuringMigration,
        FailPoint::BeforeMigrationCommit,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (rows, db) = schema_4(dir.path());
        let mut stopped = config(dir.path());
        stopped.fail = Some(Arc::new(move |at| {
            if at == point {
                FailAction::Crash
            } else {
                FailAction::Continue
            }
        }));
        assert!(ArtifactStore::open(stopped).is_err(), "{point:?}");
        let copy = std::fs::read(copy_of(&db)).unwrap();
        {
            let conn = rusqlite::Connection::open(&db).unwrap();
            assert_eq!(sqlite::user_version(&conn).unwrap(), 4, "{point:?}");
        }
        let store = open(dir.path());
        assert_eq!(sqlite::user_version(&store.writer()).unwrap(), 5);
        for row in &rows {
            assert_eq!(store.get(&row.artifact_id).unwrap().title, row.title);
        }
        assert_eq!(std::fs::read(copy_of(&db)).unwrap(), copy, "{point:?}");
    }
}

fn purpose_of(store: &ArtifactStore, id: &ArtifactId) -> (ArtifactPurpose, ArtifactPurposeSource) {
    let artifact = store.get(id).unwrap();
    (artifact.purpose.unwrap(), artifact.purpose_source.unwrap())
}

const APP: &str = "<script>go()</script><button>Go</button>";

#[test]
fn a_person_wins_over_an_agent_and_an_agent_over_the_rules() {
    use ArtifactPurpose as P;
    use ArtifactPurposeSource as S;
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let ruled = store
        .create(create_req("Timer", "text"))
        .unwrap()
        .artifact
        .artifact_id;
    assert_eq!(purpose_of(&store, &ruled), (P::Other, S::Rule));
    store.update(replace(&ruled, 1, APP)).unwrap();
    assert_eq!(purpose_of(&store, &ruled), (P::App, S::Rule));
    store.rename(&ruled, "Timer 가이드").unwrap();
    assert_eq!(purpose_of(&store, &ruled), (P::Guide, S::Rule));
    store.rename(&ruled, "Timer").unwrap();
    assert_eq!(purpose_of(&store, &ruled), (P::App, S::Rule));

    let mut req = create_req("Weekly report", "x");
    req.labels.purpose = Some(P::Design);
    let agent = store.create(req.clone()).unwrap().artifact.artifact_id;
    store.update(replace(&agent, 1, "y")).unwrap();
    store.rename(&agent, "Weekly plan").unwrap();
    assert_eq!(purpose_of(&store, &agent), (P::Design, S::Agent));

    store.set_purpose(&agent, Some(&P::Visual)).unwrap();
    store.update(replace(&agent, 2, APP)).unwrap();
    store.rename(&agent, "Weekly report").unwrap();
    super::sweep_tests::finish(&store, RecoveryReport::default());
    assert_eq!(purpose_of(&store, &agent), (P::Visual, S::Person));
    let back = store.set_purpose(&agent, None).unwrap().artifact;
    assert_eq!(
        (back.purpose, back.purpose_source),
        (Some(P::Report), Some(S::Rule))
    );

    req.labels.purpose = Some(P::Unknown("x".into()));
    assert_eq!(
        store.create(req).unwrap_err().code,
        ArtifactErrorCode::InvalidRequest
    );
}

#[test]
fn the_sweep_files_older_artifacts_and_never_over_a_change_made_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let ids: Vec<ArtifactId> = {
        let store = open(dir.path());
        let ids = ["Old app", "Chosen", "Edited"]
            .map(|title| {
                store
                    .create(create_req(title, APP))
                    .unwrap()
                    .artifact
                    .artifact_id
            })
            .to_vec();
        schema_v5::undo(&store.writer());
        ids
    };
    let slot: Arc<Mutex<Option<ArtifactStore>>> = Arc::default();
    let (inner, chosen, edited) = (slot.clone(), ids[1].clone(), ids[2].clone());
    let mut cfg = config(dir.path());
    cfg.fail = Some(Arc::new(move |at| {
        if at == FailPoint::SweepBeforeFiling
            && let Some(store) = inner.lock().unwrap().take()
        {
            store
                .set_purpose(&chosen, Some(&ArtifactPurpose::Plan))
                .unwrap();
            store.update(replace(&edited, 1, "plain now")).unwrap();
        }
        FailAction::Continue
    }));
    let store = ArtifactStore::open(cfg).unwrap().0;
    assert_eq!(purpose_of(&store, &ids[0]).0, ArtifactPurpose::Other);
    *slot.lock().unwrap() = Some(store.clone());
    super::sweep_tests::finish(&store, RecoveryReport::default());
    assert!(
        slot.lock().unwrap().is_none(),
        "the changes ran inside the sweep"
    );
    assert_eq!(purpose_of(&store, &ids[0]).0, ArtifactPurpose::App);
    let person = (ArtifactPurpose::Plan, ArtifactPurposeSource::Person);
    assert_eq!(purpose_of(&store, &ids[1]), person);
    assert_eq!(purpose_of(&store, &ids[2]).0, ArtifactPurpose::Other);
}

#[test]
fn a_damaged_text_still_renames_and_a_bot_is_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let mut req = create_req("Timer", APP);
    req.thread_id = Some(ThreadId::new("thr_bot"));
    req.labels.bot_id = Some("bot_1".into());
    let made = store.create(req).unwrap().artifact;
    assert_eq!(made.source_kind, Some(ArtifactSourceKind::Bot));
    assert_eq!(made.source_id.as_deref(), Some("bot_1"));
    store.detach_thread(&ThreadId::new("thr_bot")).unwrap();
    assert_eq!(
        store.get(&made.artifact_id).unwrap().source_id.as_deref(),
        Some("bot_1")
    );
    let blob = blobs::final_path(store.root(), &sha256_hex(APP.as_bytes()));
    std::fs::write(blob, b"broken").unwrap();
    let renamed = store.rename(&made.artifact_id, "Clock").unwrap().artifact;
    assert_eq!(renamed.title, "Clock");
    assert_eq!(renamed.purpose, Some(ArtifactPurpose::Other));
}

#[test]
fn a_purpose_joins_the_request_only_when_it_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let mut req = create_req("a", "x");
    let plain = helpers::create_payload(&req, "a");
    let before = helpers::payload_hash(&serde_json::json!([
        "create",
        "a",
        "html",
        null,
        null,
        sha256_hex(b"x")
    ]));
    assert_eq!(
        plain, before,
        "keys recorded before this field still replay"
    );
    req.request = super::tests::key("k");
    req.labels.purpose = Some(ArtifactPurpose::Plan);
    store.create(req.clone()).unwrap();
    assert!(store.create(req.clone()).unwrap().replayed);
    req.labels.purpose = None;
    assert_eq!(
        store.create(req).unwrap_err().code,
        ArtifactErrorCode::IdempotencyConflict
    );
}
