//! Perf-R8: `list` over 10,000 artifacts. Every filter combination pages through exactly the
//! artifacts a reference sort gives, its SQL uses an index with no sort step, and the benchmark
//! (run with `--ignored`) times the pages.

use super::tests::open;
use super::*;
use goat2_contracts::ThreadId;

const ROWS: usize = 10_000;
const THREADS: usize = 50;
const PROJECTS: usize = 10;

/// What one seeded artifact is listed by.
#[derive(Clone)]
struct Seeded {
    id: String,
    thread: String,
    project: String,
    kind: &'static str,
    created: u64,
}

/// `ROWS` artifacts with one version each, in one transaction (as many as a long-lived host
/// keeps); every other pair shares a `created_at_ms`, so pages also cut between equal times.
fn seed(store: &ArtifactStore) -> Vec<Seeded> {
    let caps = serde_json::to_string(&ArtifactCapabilities::default()).unwrap();
    let rows: Vec<Seeded> = (0..ROWS)
        .map(|i| Seeded {
            id: format!(
                "art_{:032x}",
                (i as u128).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ),
            thread: format!("thr_{}", i % THREADS),
            project: format!("proj_{}", i % PROJECTS),
            kind: if i % 3 == 0 { "markdown" } else { "html" },
            created: 1_765_000_000_000 + (i as u64 / 2) * 1_000,
        })
        .collect();
    let mut conn = store.writer();
    let tx = conn.transaction().unwrap();
    tx.execute(
        "INSERT INTO blobs (blob_sha256, stored_bytes, raw_bytes, ref_count, created_at_ms) VALUES (?1, 10, 10, ?2, 1)",
        params!["0".repeat(64), ROWS as i64],
    )
    .unwrap();
    for (n, row) in rows.iter().enumerate() {
        tx.execute(
            "INSERT INTO artifacts (artifact_id, title, kind, status, project_id, thread_id, latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, 'active', ?4, ?5, 1, ?6, ?7, ?8, ?8)",
            params![row.id, format!("Report {n}"), row.kind, row.project, row.thread, format!("artv_{n:032x}"), caps, row.created as i64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO artifact_versions (artifact_id, version, version_id, blob_sha256, raw_bytes, stored_bytes, change, created_at_ms) VALUES (?1, 1, ?2, ?3, 10, 10, 'create', ?4)",
            params![row.id, format!("artv_{n:032x}"), "0".repeat(64), row.created as i64],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    rows
}

fn query(thread: Option<&str>, project: Option<&str>, kind: Option<&str>) -> ListArtifacts {
    ListArtifacts {
        thread_id: thread.map(ThreadId::from),
        project_id: project.map(str::to_owned),
        kind: kind.map(|k| serde_json::from_value(serde_json::Value::String(k.into())).unwrap()),
        limit: Some(LIST_MAX_LIMIT),
        cursor: None,
    }
}

/// Every page of `query`: the ids in order and the number of pages.
fn page_all(store: &ArtifactStore, mut query: ListArtifacts) -> (Vec<String>, usize) {
    let (mut ids, mut pages) = (Vec::new(), 0);
    loop {
        let page = store.list(&query).unwrap();
        pages += 1;
        ids.extend(
            page.artifacts
                .iter()
                .map(|a| a.artifact_id.as_str().to_owned()),
        );
        match page.next_cursor {
            Some(cursor) => query.cursor = Some(cursor),
            None => return (ids, pages),
        }
    }
}

/// The filter combinations the list serves (each field set or not).
fn combinations() -> Vec<(
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
)> {
    let mut all = Vec::new();
    for thread in [None, Some("thr_7")] {
        for project in [None, Some("proj_7"), Some("proj_3")] {
            for kind in [None, Some("markdown"), Some("svg")] {
                all.push((thread, project, kind));
            }
        }
    }
    all
}

#[test]
fn every_filter_pages_through_exactly_the_sorted_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let rows = seed(&store);
    for (thread, project, kind) in combinations() {
        let mut expected: Vec<&Seeded> = rows
            .iter()
            .filter(|r| thread.is_none_or(|t| r.thread == t))
            .filter(|r| project.is_none_or(|p| r.project == p))
            .filter(|r| kind.is_none_or(|k| r.kind == k))
            .collect();
        expected.sort_by(|a, b| (b.created, &b.id).cmp(&(a.created, &a.id)));
        let expected: Vec<String> = expected.into_iter().map(|r| r.id.clone()).collect();
        let (ids, _) = page_all(&store, query(thread, project, kind));
        assert_eq!(
            ids, expected,
            "thread {thread:?} project {project:?} kind {kind:?}"
        );
    }
}

#[test]
fn every_list_query_reads_an_index_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let conn = store.reader().unwrap();
    for (thread, project, kind) in combinations() {
        for cursor in [false, true] {
            let mut q = query(thread, project, kind);
            q.cursor = cursor.then(|| format!("{CURSOR_PREFIX}5.art_{}", "a".repeat(32)));
            let (sql, args) = list_sql(&q, LIST_MAX_LIMIT).unwrap();
            let plan: Vec<String> = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                    r.get::<_, String>(3)
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let main = &plan[0];
            assert!(
                main.contains("USING") && main.contains("INDEX idx_artifacts_"),
                "{q:?}: {plan:?}"
            );
            assert!(
                !plan.iter().any(|p| p.contains("TEMP B-TREE")),
                "{q:?}: {plan:?}"
            );
        }
    }
}

/// Median of `runs` timings of `f`, in microseconds.
fn median_us(runs: usize, mut f: impl FnMut()) -> f64 {
    let mut times: Vec<u128> = (0..runs)
        .map(|_| {
            let start = std::time::Instant::now();
            f();
            start.elapsed().as_nanos()
        })
        .collect();
    times.sort_unstable();
    times[runs / 2] as f64 / 1e3
}

#[test]
#[ignore = "benchmark: cargo test --release -p goat2-host-store --lib list_bench -- --ignored --nocapture"]
fn list_bench() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    seed(&store);
    let first = |q: ListArtifacts| {
        let store = &store;
        move || {
            store.list(&q).unwrap();
        }
    };
    println!(
        "list over {ROWS} artifacts ({THREADS} threads, {PROJECTS} projects), {LIST_MAX_LIMIT} per page, median us:"
    );
    for (name, q) in [
        ("first page, no filter", query(None, None, None)),
        ("first page, thread", query(Some("thr_7"), None, None)),
        ("first page, project", query(None, Some("proj_3"), None)),
        ("first page, kind", query(None, None, Some("markdown"))),
        (
            "first page, project + kind",
            query(None, Some("proj_3"), Some("markdown")),
        ),
    ] {
        println!("  {name:32} {:10.1}", median_us(101, first(q)));
    }
    let mut pages = 0;
    let all = median_us(11, || pages = page_all(&store, query(None, None, None)).1);
    println!(
        "  {:32} {:10.1} ({pages} pages, {:.1} per page)",
        "every page, no filter",
        all,
        all / pages as f64
    );
    let thread = median_us(11, || {
        pages = page_all(&store, query(Some("thr_7"), None, None)).1
    });
    println!(
        "  {:32} {:10.1} ({pages} pages)",
        "every page, thread", thread
    );
}
