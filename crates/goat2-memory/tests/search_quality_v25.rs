//! MEM-V25-P1 search quality: per-file diversity, boilerplate heading noise cut, and
//! consolidated knowledge outranking the raw episodic log.

use goat2_memory::episodic::EpisodicRecord;
use goat2_memory::search::{
    HybridSearchV2Request, MAX_HITS_PER_FILE_FIRST_PASS, is_boilerplate_heading,
};
use goat2_memory::{EditRequest, MemoryStore};
use tempfile::TempDir;

fn edit(path: &str, content: &str) -> EditRequest {
    EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "tester".to_owned(),
        source: None,
    }
}

fn episode(store: &mut MemoryStore, date: &str, idx: usize, text: String) {
    store
        .append_episodic_record(
            date,
            EpisodicRecord {
                id: format!("ep-{date}-{idx:03}"),
                at: format!("{date}T09:{:02}:{:02}Z", idx / 60, idx % 60),
                device_id: "dev-a".to_owned(),
                actor: "user".to_owned(),
                scope: "shared".to_owned(),
                path: None,
                source_id: None,
                text,
            },
        )
        .unwrap();
}

fn request(query: &str, limit: usize) -> HybridSearchV2Request {
    HybridSearchV2Request {
        query: query.to_owned(),
        include_bots: true,
        include_history: true,
        limit: Some(limit),
        ..HybridSearchV2Request::default()
    }
}

#[test]
fn one_episodic_day_no_longer_monopolizes_the_top_results() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    // One busy day: 80 entries whose lines each hold every query word, split into many chunks,
    // so the raw log wins the lexical lanes on its own.
    for i in 0..80 {
        episode(
            &mut store,
            "2026-12-06",
            i,
            format!(
                "Run {i}: deploy pipeline staging rebuilt the bundle again and posted a long status note about cache warmup."
            ),
        );
    }
    store
        .write_file(edit(
            "projects/goat2.md",
            "## Current\n- The deploy pipeline ships through the lidge runner.\n- Staging is refreshed after the merge gate.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "concepts/release.md",
            "## Current\n- Release builds reuse the deploy pipeline with a signed bundle step.\n- Staging promotes to production after QA.\n",
        ))
        .unwrap();
    store.rebuild_index().unwrap();

    let res = store
        .search_v2(request("deploy pipeline staging", 8), None)
        .unwrap();
    let paths: Vec<&str> = res.hits.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(paths.len(), 8, "{paths:?}");
    assert!(
        paths[..5]
            .iter()
            .filter(|p| p.starts_with("episodic/"))
            .count()
            <= MAX_HITS_PER_FILE_FIRST_PASS,
        "episodic file monopolizes the head: {paths:?}"
    );
    assert!(paths[..5].contains(&"projects/goat2.md"), "{paths:?}");
    assert!(paths[..5].contains(&"concepts/release.md"), "{paths:?}");
    // Soft cap: the episodic overflow still fills the remaining slots (recall kept), after
    // every other file.
    let episodic_in_top = paths.iter().filter(|p| p.starts_with("episodic/")).count();
    assert_eq!(episodic_in_top, 6, "{paths:?}");
    assert!(
        paths[5..].iter().all(|p| p.starts_with("episodic/")),
        "{paths:?}"
    );
    assert!(
        res.incomplete,
        "overflow beyond the limit is reported as ResultCap"
    );
}

#[test]
fn a_query_that_matches_one_file_keeps_all_its_hits() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    for i in 0..40 {
        episode(
            &mut store,
            "2026-12-06",
            i,
            format!(
                "Run {i}: the zanzibar mirror rebuilt the staging bundle and posted a long status note about warmup."
            ),
        );
    }
    store.rebuild_index().unwrap();
    let res = store
        .search_v2(request("zanzibar mirror", 8), None)
        .unwrap();
    assert!(
        res.hits.len() > MAX_HITS_PER_FILE_FIRST_PASS,
        "soft cap keeps recall when only one file matches: {:?}",
        res.hits
    );
    assert!(res.hits.iter().all(|h| h.path == "episodic/2026-12-06.md"));
}

#[test]
fn episodic_title_heading_alone_is_not_a_top_hit() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    // The merged view starts with `# Episodic Memory (2026-12-06)`; no entry mentions the words.
    for i in 0..3 {
        episode(
            &mut store,
            "2026-12-06",
            i,
            format!("Run {i}: rotated the staging certificates."),
        );
    }
    store
        .write_file(edit(
            "concepts/memory-design.md",
            "## Current\n- Episodic memory shards merge per device into one dated view.\n",
        ))
        .unwrap();
    store.rebuild_index().unwrap();

    let res = store
        .search_v2(request("episodic memory", 8), None)
        .unwrap();
    assert_eq!(
        res.hits[0].path, "concepts/memory-design.md",
        "{:?}",
        res.hits
    );
    let fact_score = res.hits[0].rrf_score;
    for hit in res.hits.iter().filter(|h| h.path.starts_with("episodic/")) {
        assert!(
            hit.rrf_score <= fact_score * 0.3,
            "heading-only match must be cut well below the real fact: {hit:?}"
        );
    }
}

#[test]
fn informative_headings_still_match_at_full_weight() {
    assert!(is_boilerplate_heading("# Episodic Memory (2026-12-06)"));
    assert!(is_boilerplate_heading("## 2026-12-06"));
    assert!(is_boilerplate_heading("# Bot Memory"));
    assert!(!is_boilerplate_heading("# GOAT deploy runbook"));
    assert!(!is_boilerplate_heading("#memory-tag inline"));
    assert!(!is_boilerplate_heading(
        "- Episodic memory is merged nightly"
    ));

    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    store
        .write_file(edit(
            "concepts/runbook.md",
            "# Zanzibar deploy runbook\n\n- Step one: drain the queue.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "concepts/other.md",
            "## Current\n- The zanzibar mirror lives on lidge.\n",
        ))
        .unwrap();
    store.rebuild_index().unwrap();
    let res = store.search_v2(request("zanzibar", 8), None).unwrap();
    let runbook = res
        .hits
        .iter()
        .find(|h| h.path == "concepts/runbook.md")
        .expect("heading hit");
    let other = res
        .hits
        .iter()
        .find(|h| h.path == "concepts/other.md")
        .unwrap();
    assert!(runbook.rrf_score >= other.rrf_score * 0.9, "{:?}", res.hits);
}
