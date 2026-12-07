use std::fs;

use goat2_contracts::{MemoryIncompleteReason, MemoryIndexState, MemoryMatchKind, MemoryScope};
use goat2_memory::search::HybridSearchV2Request;
use goat2_memory::search::strip_hangul_suffix;
use goat2_memory::{EditRequest, MemoryStore, SearchRequest};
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

#[test]
fn hangul_particle_stripping_rules() {
    assert_eq!(strip_hangul_suffix("프로젝트에서"), "프로젝트");
    assert_eq!(strip_hangul_suffix("준님께서"), "준님");
    assert_eq!(strip_hangul_suffix("김준님께서"), "김준");
    assert_eq!(strip_hangul_suffix("서버로"), "서버");
    assert_eq!(strip_hangul_suffix("파일을"), "파일");
    // ㄹ batchim takes 로 (not 으로)
    assert_eq!(strip_hangul_suffix("레일로"), "레일");
    assert_eq!(strip_hangul_suffix("파일으로"), "파일으로");
    // non-ㄹ batchim takes 으로
    assert_eq!(strip_hangul_suffix("검색으로"), "검색");
    // no batchim rejects 으로
    assert_eq!(strip_hangul_suffix("문서으로"), "문서으로");
    // 1-syllable stem must NOT be stripped
    assert_eq!(strip_hangul_suffix("강을"), "강을");
}

#[test]
fn latin_and_digit_words_shed_a_trailing_korean_particle() {
    assert_eq!(strip_hangul_suffix("api를"), "api");
    assert_eq!(strip_hangul_suffix("goat2에서"), "goat2");
    assert_eq!(strip_hangul_suffix("macmini에서는"), "macmini");
    assert_eq!(strip_hangul_suffix("rust로"), "rust");
    // The word must stay a searchable 3+ character term.
    assert_eq!(strip_hangul_suffix("pr이"), "pr이");
    // A Hangul tail that is not a particle is part of the word.
    assert_eq!(strip_hangul_suffix("goat2앱"), "goat2앱");
    assert_eq!(strip_hangul_suffix("v2버전"), "v2버전");
    // Only a whole particle is stripped, never part of a longer Hangul run.
    assert_eq!(strip_hangul_suffix("api문서를"), "api문서를");
}

#[test]
fn v2_exact_lane_matches_latin_words_written_with_korean_particles() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    store
        .write_file(edit(
            "projects/deploy.md",
            "# Deploy\n- 야간 배포는 macmini에서 실행한다\n- goat2 배포 순서는 빌드 다음 업로드\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "concepts/usage.md",
            "# Usage\n- 사용량 API 응답은 1분 동안 캐시된다\n",
        ))
        .unwrap();
    store.rebuild_index().unwrap();

    for (query, expected_path) in [
        // Query side: the particle hides the word from both the exact and the trigram lane.
        ("API를", "concepts/usage.md"),
        ("goat2에서는", "projects/deploy.md"),
        // Document side: `macmini에서` is one token, so the whole-token lane missed `macmini`.
        ("macmini", "projects/deploy.md"),
    ] {
        let res = store
            .search_v2(
                HybridSearchV2Request {
                    query: query.to_owned(),
                    ..HybridSearchV2Request::default()
                },
                None,
            )
            .unwrap();
        assert!(
            res.hits
                .iter()
                .any(|h| h.path == expected_path && h.exact_hit),
            "query `{query}` should be an exact hit in `{expected_path}`, got {:?}",
            res.hits
        );
    }
}

#[test]
fn hybrid_search_korean_particles_and_fts_trigram() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    store
        .write_file(edit(
            "MEMORY.md",
            "# Notes\n- 준님 선호: 빠른 빌드\n- 레일 위를 달리는 기차\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "projects/goat2.md",
            "# GOAT2\n- 프로젝트 구조는 마크다운 우선 저장소\n- 서버 배포는 macmini에서 실행\n- 파일을 원자적으로 저장한다\n",
        ))
        .unwrap();

    for (query, expected_path) in [
        ("프로젝트에서", "projects/goat2.md"),
        ("준님께서", "MEMORY.md"),
        ("서버로", "projects/goat2.md"),
        ("파일을", "projects/goat2.md"),
        ("레일로", "MEMORY.md"),
    ] {
        let res = store
            .search(SearchRequest {
                query: query.to_owned(),
                scope: None,
                project_key: None,
                thread_id: None,
                limit: None,
                time_budget_ms: None,
                byte_budget: None,
            })
            .unwrap();
        assert!(
            res.hits.iter().any(|h| h.path == expected_path),
            "query `{query}` should hit `{expected_path}`, got {:?}",
            res.hits
        );
        assert!(!res.incomplete);
    }

    // FTS5 trigram substring match (even when query is a partial English substring across terms)
    store
        .write_file(edit(
            "concepts/replication.md",
            "# Sync\nHybridLogicalClock handles multi-device convergence.\n",
        ))
        .unwrap();
    let res = store
        .search(SearchRequest {
            query: "LogicalClock".to_owned(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: None,
            time_budget_ms: None,
            byte_budget: None,
        })
        .unwrap();
    assert_eq!(res.hits.len(), 1);
    assert_eq!(res.hits[0].path, "concepts/replication.md");
    assert_eq!(res.hits[0].match_kind, MemoryMatchKind::Exact);
}

#[test]
fn scope_filtering_and_boost_ranking() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    store
        .write_file(edit("concepts/cache.md", "kache disk budget rule\n"))
        .unwrap();
    store
        .write_file(edit("projects/goat2.md", "kache disk budget rule\n"))
        .unwrap();
    store
        .write_file(edit("threads/t-42.md", "kache disk budget rule\n"))
        .unwrap();

    // Thread boost puts matching thread first when thread_id is given
    let res = store
        .search(SearchRequest {
            query: "kache disk budget".to_owned(),
            scope: None,
            project_key: None,
            thread_id: Some("t-42".to_owned()),
            limit: None,
            time_budget_ms: None,
            byte_budget: None,
        })
        .unwrap();
    assert_eq!(res.hits[0].path, "threads/t-42.md");

    // Project scope filter returns only the requested project file
    let proj_only = store
        .search(SearchRequest {
            query: "kache disk budget".to_owned(),
            scope: Some(MemoryScope::Project),
            project_key: Some("goat2".to_owned()),
            thread_id: None,
            limit: None,
            time_budget_ms: None,
            byte_budget: None,
        })
        .unwrap();
    assert_eq!(proj_only.hits.len(), 1);
    assert_eq!(proj_only.hits[0].path, "projects/goat2.md");
}

#[test]
fn incomplete_reasons_and_delete_safe_index_rebuild() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    for i in 0..5 {
        store
            .write_file(edit(
                &format!("concepts/doc-{i}.md"),
                &format!("shared keyword alpha in doc {i}\n"),
            ))
            .unwrap();
    }

    // 1. ResultCap sets incomplete = true
    let capped = store
        .search(SearchRequest {
            query: "shared keyword alpha".to_owned(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(2),
            time_budget_ms: None,
            byte_budget: None,
        })
        .unwrap();
    assert_eq!(capped.hits.len(), 2);
    assert!(capped.incomplete);
    assert!(
        capped
            .incomplete_reasons
            .contains(&MemoryIncompleteReason::ResultCap)
    );

    // 2. ByteBudget sets incomplete = true
    let byte_capped = store
        .search(SearchRequest {
            query: "shared keyword alpha".to_owned(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(20),
            time_budget_ms: None,
            byte_budget: Some(10),
        })
        .unwrap();
    assert!(byte_capped.incomplete);
    assert!(
        byte_capped
            .incomplete_reasons
            .contains(&MemoryIncompleteReason::ByteBudget)
    );

    // 3. IndexBuilding sets incomplete = true while exact scan STILL returns results
    store.set_index_state(MemoryIndexState::Building, None);
    let building = store
        .search(SearchRequest {
            query: "shared keyword alpha".to_owned(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(20),
            time_budget_ms: None,
            byte_budget: None,
        })
        .unwrap();
    assert!(building.incomplete);
    assert!(
        building
            .incomplete_reasons
            .contains(&MemoryIncompleteReason::IndexBuilding)
    );
    assert_eq!(building.hits.len(), 5);

    // 4. Delete `.index/fts.sqlite` on disk: search STILL works via exact scan with IndexUnavailable,
    //    then `rebuild_index()` recovers cleanly!
    store.set_index_state(MemoryIndexState::Ready, None);
    fs::remove_file(dir.path().join(".index/fts.sqlite")).unwrap();
    let after_delete = store
        .search(SearchRequest {
            query: "shared keyword alpha".to_owned(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(20),
            time_budget_ms: None,
            byte_budget: None,
        })
        .unwrap();
    assert!(after_delete.incomplete);
    assert!(
        after_delete
            .incomplete_reasons
            .contains(&MemoryIncompleteReason::IndexUnavailable)
    );
    assert_eq!(after_delete.hits.len(), 5);

    let rebuilt = store.rebuild_index().unwrap();
    assert_eq!(rebuilt.index_state, MemoryIndexState::Ready);
    assert_eq!(rebuilt.indexed_files, 5);

    let recovered = store
        .search(SearchRequest {
            query: "shared keyword alpha".to_owned(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(20),
            time_budget_ms: None,
            byte_budget: None,
        })
        .unwrap();
    assert!(!recovered.incomplete);
    assert_eq!(recovered.hits.len(), 5);
}
