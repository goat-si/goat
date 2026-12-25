//! Seeded libraries, the reference order the pages are checked against, and the benchmark over
//! 100,000 artifacts (run with `--ignored`).

use goat2_contracts::{ArtifactSearchIn, ArtifactSort, ArtifactView};

use super::tests::open;
use super::*;

/// How rows spread over projects and threads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mix {
    Even,
    /// 90% of the rows are in one project and one thread.
    Skewed,
}

#[derive(Clone)]
pub(super) struct Row {
    pub id: String,
    pub title: String,
    pub kind: &'static str,
    pub purpose: &'static str,
    pub project: Option<String>,
    pub thread: String,
    pub source: &'static str,
    pub starred: bool,
    pub archived: Option<u64>,
    pub opened: Option<u64>,
    pub created: u64,
    pub updated: u64,
}

const KINDS: [&str; 8] = [
    "html",
    "markdown",
    "html",
    "code",
    "markdown",
    "chart_json",
    "html",
    "mermaid",
];
const PURPOSES: [&str; 5] = ["report", "plan", "guide", "app", "other"];
const WORDS: [&str; 7] = [
    "Release",
    "배포",
    "보고서",
    "Dashboard",
    "audit",
    "설계",
    "Notes",
];

/// `count` artifacts with one version each. Times repeat, so pages also cut between equal ones.
pub(super) fn seed(store: &ArtifactStore, count: usize, mix: Mix) -> Vec<Row> {
    let start = 1_765_000_000_000_u64;
    let rows: Vec<Row> = (0..count)
        .map(|i| {
            // A fixed scramble, so no column follows another one.
            let r = (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 20;
            let pick = |shift: u64, n: usize| (r >> shift) as usize % n;
            let big = mix == Mix::Skewed && !i.is_multiple_of(10);
            let created = start + (i as u64 / 2) * 1_000;
            Row {
                id: format!("art_{:032x}", u128::from(r) << 64 | i as u128),
                title: format!("{} {} {}", WORDS[pick(3, 7)], WORDS[pick(7, 7)], i % 1_000),
                kind: KINDS[pick(1, 8)],
                purpose: PURPOSES[pick(5, 5)],
                project: match (big, pick(9, 25)) {
                    (true, _) => Some("proj_1".into()),
                    (false, 0) => None,
                    (false, n) => Some(format!("proj_{n}")),
                },
                thread: if big {
                    "thr_1".into()
                } else {
                    format!("thr_{}", pick(11, 100))
                },
                source: ["thread", "thread", "bot"][pick(13, 3)],
                starred: pick(15, 10) == 0,
                archived: (pick(17, 8) == 0).then_some(created + 7_000),
                opened: (pick(19, 4) == 0).then_some(created + (r % 50) * 1_000),
                created,
                updated: created + (r % 90) * 1_000,
            }
        })
        .collect();
    let mut conn = store.writer();
    let tx = conn.transaction().unwrap();
    tx.execute(
        "INSERT INTO blobs (blob_sha256, stored_bytes, raw_bytes, ref_count, created_at_ms) VALUES (?1, 10, 10, ?2, 1)",
        params!["0".repeat(64), count as i64],
    )
    .unwrap();
    let caps = serde_json::to_string(&ArtifactCapabilities::default()).unwrap();
    {
        let mut artifact = tx.prepare("INSERT INTO artifacts (artifact_id, title, kind, status, project_id, thread_id, latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms, starred, title_key, purpose, source_kind, archived_at_ms, last_opened_at_ms) VALUES (?1, ?2, ?3, 'active', ?4, ?5, 1, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)").unwrap();
        let mut version = tx.prepare("INSERT INTO artifact_versions (artifact_id, version, version_id, blob_sha256, raw_bytes, stored_bytes, change, created_at_ms) VALUES (?1, 1, ?2, ?3, 10, 10, 'create', 1)").unwrap();
        for (n, row) in rows.iter().enumerate() {
            let version_id = format!("artv_{n:032x}");
            artifact
                .execute(params![
                    row.id,
                    row.title,
                    row.kind,
                    row.project,
                    row.thread,
                    version_id,
                    caps,
                    row.created as i64,
                    row.updated as i64,
                    row.starred,
                    schema_v5::title_key(&row.title),
                    row.purpose,
                    row.source,
                    row.archived.map(|v| v as i64),
                    row.opened.map(|v| v as i64),
                ])
                .unwrap();
            version
                .execute(params![row.id, version_id, "0".repeat(64)])
                .unwrap();
        }
    }
    tx.commit().unwrap();
    rows
}

pub(super) fn matches(row: &Row, f: &LibraryFilter) -> bool {
    let in_view = match f.view {
        ArtifactView::Archived => row.archived.is_some(),
        ArtifactView::Starred => row.starred && row.archived.is_none(),
        ArtifactView::Opened => row.opened.is_some() && row.archived.is_none(),
        _ => row.archived.is_none(),
    };
    let title = row.title.to_lowercase();
    in_view
        && f.kind.as_ref().is_none_or(|k| k.as_str() == row.kind)
        && f.purpose.as_ref().is_none_or(|p| p.as_str() == row.purpose)
        && (f.project_id.is_none() || f.project_id == row.project)
        && f.thread_id
            .as_ref()
            .is_none_or(|t| t.as_str() == row.thread)
        && f.source_kind
            .as_ref()
            .is_none_or(|s| s.as_str() == row.source)
        && f.query.as_ref().is_none_or(|q| {
            q.to_lowercase()
                .split_whitespace()
                .all(|word| title.contains(word))
        })
}

/// The ids of the matching rows in the order a page must give them.
pub(super) fn reference(rows: &[Row], f: &LibraryFilter, sort: &ArtifactSort) -> Vec<String> {
    let mut found: Vec<&Row> = rows.iter().filter(|r| matches(r, f)).collect();
    if *sort == ArtifactSort::Title {
        found.sort_by_key(|r| (r.title.to_lowercase(), r.id.clone()));
    } else {
        found.sort_by_key(|r| {
            let time = match (sort, &f.view) {
                (ArtifactSort::Created, _) => r.created,
                (_, ArtifactView::Opened) => r.opened.unwrap(),
                (_, ArtifactView::Archived) => r.archived.unwrap(),
                _ => r.updated,
            };
            std::cmp::Reverse((time, r.id.clone()))
        });
    }
    found.into_iter().map(|r| r.id.clone()).collect()
}

/// Every subset of the six filters in one view, each with values that match rows or none.
pub(super) fn filters(view: &ArtifactView, hits: bool) -> Vec<LibraryFilter> {
    let value = |text: &str| serde_json::Value::String(text.into());
    (0..64_u32)
        .map(|set| {
            let on = |bit: u32| set & (1 << bit) != 0;
            let text = |bit: u32, hit: &str, miss: &str| {
                on(bit).then(|| if hits { hit } else { miss }.to_owned())
            };
            LibraryFilter {
                view: view.clone(),
                search_in: ArtifactSearchIn::Title,
                query: text(0, "배포", "no such title"),
                kind: text(1, "html", "svg").and_then(|v| serde_json::from_value(value(&v)).ok()),
                purpose: text(2, "report", "visual")
                    .and_then(|v| serde_json::from_value(value(&v)).ok()),
                project_id: text(3, "proj_1", "proj_1"),
                thread_id: text(4, "thr_1", "thr_1").map(ThreadId::new),
                source_kind: text(5, "bot", "person")
                    .and_then(|v| serde_json::from_value(value(&v)).ok()),
            }
        })
        .collect()
}

#[test]
#[ignore = "benchmark: cargo test --release -p goat2-host-store --lib library_bench -- --ignored --nocapture"]
fn library_bench() {
    const ROWS: usize = 100_000;
    let ms = |start: std::time::Instant| start.elapsed().as_nanos() as f64 / 1e6;
    let mut everything = Vec::new();
    for mix in [Mix::Even, Mix::Skewed] {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        seed(&store, ROWS, mix);
        let mut times: Vec<(f64, String)> = Vec::new();
        for view in ["all", "opened", "starred", "archived"] {
            let view: ArtifactView =
                serde_json::from_value(serde_json::Value::String(view.into())).unwrap();
            for hits in [true, false] {
                for filter in filters(&view, hits) {
                    for sort in [
                        ArtifactSort::Updated,
                        ArtifactSort::Created,
                        ArtifactSort::Title,
                    ] {
                        let query = LibraryQuery {
                            filter: filter.clone(),
                            sort,
                            limit: None,
                            cursor: None,
                        };
                        for _ in 0..5 {
                            let start = std::time::Instant::now();
                            store.query(&query).unwrap();
                            times.push((ms(start), format!("{query:?}")));
                        }
                    }
                }
            }
        }
        let mut facets: Vec<f64> = (0..21)
            .map(|_| {
                let start = std::time::Instant::now();
                store.facets(&LibraryFilter::default()).unwrap();
                ms(start)
            })
            .collect();
        facets.sort_by(f64::total_cmp);
        {
            // 60 words from 400 per artifact, one of them in nearly every text.
            let mut conn = store.writer();
            let tx = conn.transaction().unwrap();
            let ids: Vec<(String, String)> = tx
                .prepare("SELECT artifact_id, latest_version_id FROM artifacts")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            for (n, (id, version)) in ids.iter().enumerate() {
                let mut text = format!("배포했습니다 only{n} ");
                for w in 0..60 {
                    text.push_str(&format!("word{} ", (n * 31 + w * 17) % 400));
                }
                let digest = search::Digest::new(&ArtifactKind::Markdown, &text);
                search::store_digest(&tx, id, version, &digest).unwrap();
            }
            tx.commit().unwrap();
        }
        for (name, text) in [
            ("in every text", "배포"),
            ("in 1 of 7", "word7"),
            ("in one", "only777"),
            ("in none", "zzz"),
        ] {
            let filter = LibraryFilter {
                query: Some(text.into()),
                search_in: ArtifactSearchIn::Content,
                ..Default::default()
            };
            let query = LibraryQuery {
                filter: filter.clone(),
                sort: ArtifactSort::Updated,
                limit: None,
                cursor: None,
            };
            let time = |f: &dyn Fn()| {
                let mut all: Vec<f64> = (0..21)
                    .map(|_| {
                        let start = std::time::Instant::now();
                        f();
                        ms(start)
                    })
                    .collect();
                all.sort_by(f64::total_cmp);
                (all[10], all[19])
            };
            let page = time(&|| {
                store.query(&query).unwrap();
            });
            let counts = time(&|| {
                store.facets(&filter).unwrap();
            });
            println!(
                "  content, word {name}: page p50 {:.1} p95 {:.1} ms; facets p50 {:.1} p95 {:.1} ms",
                page.0, page.1, counts.0, counts.1
            );
        }
        times.sort_by(|a, b| a.0.total_cmp(&b.0));
        let at = |p: usize| times[(times.len() - 1) * p / 100].0;
        println!(
            "{mix:?}: {} first pages over {ROWS}: p50 {:.2} p95 {:.2} p99 {:.2} max {:.2} ms; facets p50 {:.1} p95 {:.1} ms; db {} MB",
            times.len(),
            at(50),
            at(95),
            at(99),
            times.last().unwrap().0,
            facets[10],
            facets[19],
            std::fs::metadata(&store.inner.db_path).unwrap().len() / 1_000_000,
        );
        for (time, query) in times.iter().rev().step_by(5).take(4) {
            println!("  slow {time:.1} {query}");
        }
        everything.push((at(95), times.last().unwrap().0));
    }
    for (p95, max) in everything {
        assert!(p95 <= 10.0, "first page p95 {p95:.2} ms");
        assert!(max <= 50.0, "slowest first page {max:.2} ms");
    }
}
