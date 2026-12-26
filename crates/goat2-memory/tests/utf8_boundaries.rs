//! Korean, CJK and emoji text around fixed byte offsets must never panic a memory worker: one
//! panicking line in one file fails every `memory.search` on that host.

use goat2_contracts::MemoryFileKind;
use goat2_memory::chunker::chunk_markdown_doc;
use goat2_memory::episodic::{EpisodicRecord, format_markdown_entry, merge_shard_lines};
use goat2_memory::search::HybridSearchV2Request;
use goat2_memory::{EditRequest, MemoryStore, SearchRequest};

/// The two lines behind the production panics of 2026-12-26 (`start byte index 10 is not a char
/// boundary`): the text after `[` has a Hangul syllable across bytes 8..11.
const PRODUCTION_LINES: [&str; 2] = [
    "- [ ] **데스크톱 메모리 검색 점검**",
    "- [Thread: 게임엔진 누락 여부 점검](thread:thr_a30a419545d642d28ec2c5dd57c29a2f)에도 비슷한 의견을 전파해야 함",
];

fn write(store: &mut MemoryStore, path: &str, content: String) {
    store
        .write_file(EditRequest {
            path: path.to_owned(),
            content,
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "test".to_owned(),
            source: None,
        })
        .expect("write memory file");
}

fn search_paths(store: &mut MemoryStore, query: &str) -> [Vec<String>; 2] {
    let v1 = store
        .search(SearchRequest {
            query: query.to_owned(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(10),
            time_budget_ms: None,
            byte_budget: None,
        })
        .expect("search");
    let v2 = store
        .search_v2(
            HybridSearchV2Request {
                query: query.to_owned(),
                limit: Some(10),
                ..Default::default()
            },
            None,
        )
        .expect("search_v2");
    [
        v1.hits.into_iter().map(|h| h.path).collect(),
        v2.hits.into_iter().map(|h| h.path).collect(),
    ]
}

fn assert_line_is_searchable_beside_other_files(line: &str, query: &str) {
    assert!(
        !line["- [".len()..].is_char_boundary(10),
        "`{line}` must keep a character across byte 10"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = MemoryStore::open(dir.path(), "test-device").expect("open store");
    write(
        &mut store,
        "concepts/deploy.md",
        "# Deploy\n- nightly deploy runs at 3am\n".to_owned(),
    );
    write(
        &mut store,
        "concepts/notes.md",
        format!("# Notes\n{line}\n"),
    );
    for paths in search_paths(&mut store, query) {
        assert_eq!(paths, ["concepts/notes.md"], "query `{query}`");
    }
    for paths in search_paths(&mut store, "nightly deploy") {
        assert_eq!(paths, ["concepts/deploy.md"], "beside `{line}`");
    }
}

#[test]
fn the_production_checkbox_line_is_searchable() {
    assert_line_is_searchable_beside_other_files(PRODUCTION_LINES[0], "데스크톱");
}

#[test]
fn the_production_thread_link_line_is_searchable() {
    assert_line_is_searchable_beside_other_files(PRODUCTION_LINES[1], "게임엔진");
}

#[test]
fn characters_of_every_width_across_the_date_prefix_never_panic() {
    // 1 to 4 byte characters, a joined emoji and a decomposed syllable.
    let wide = ["a", "é", "스", "全", "🚀", "👨‍👩‍👧", "\u{1112}\u{1161}\u{11ab}"];
    for lead in 0..=12 {
        for text in wide {
            for tail in ["", "]", "] 끝"] {
                let line = format!("- [{}{text}{tail}", "x".repeat(lead));
                let comment = format!("<!-- observed:{}{text} -->\n{line}", "1".repeat(lead));
                for body in [line, comment] {
                    let chunks =
                        chunk_markdown_doc("concepts/notes.md", MemoryFileKind::Concept, &body);
                    assert_eq!(chunks.len(), 1, "{body}");
                    assert_eq!(chunks[0].body, body);
                    assert_eq!(chunks[0].observed_at, None, "{body}");
                }
            }
        }
    }
    let dated = "- [2026-12-26] 게임엔진 🚀";
    let chunks = chunk_markdown_doc("concepts/notes.md", MemoryFileKind::Concept, dated);
    assert_eq!(chunks[0].observed_at.as_deref(), Some("2026-12-26"));
}

fn record(id: &str, at: &str) -> EpisodicRecord {
    EpisodicRecord {
        id: id.to_owned(),
        at: at.to_owned(),
        device_id: "dev".to_owned(),
        actor: "user".to_owned(),
        scope: "shared".to_owned(),
        path: None,
        source_id: None,
        text: "게임엔진 점검".to_owned(),
    }
}

#[test]
fn an_episodic_time_that_is_not_ascii_falls_back_to_the_shard_date() {
    for at in [
        "Thread: 게임엔진",
        "게임엔진점검",
        "2026-12-2🚀",
        "全体会議の記録",
    ] {
        assert!(at.len() > 10 && !at.is_char_boundary(10), "{at}");
        let entry = format_markdown_entry(&record("e1", at), "2026-12-26");
        assert!(entry.contains(" observed:2026-12-26 "), "{entry}");
    }
    let entry = format_markdown_entry(&record("e1", "2026-12-25T09:30:00Z"), "2026-12-26");
    assert!(entry.contains(" observed:2026-12-25 "), "{entry}");
}

#[test]
fn merging_a_peer_shard_with_a_time_that_is_not_ascii_keeps_every_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let shard = "episodic/2026-12-26/dev.md";
    let incoming = "<!-- e:e1 at:게임엔진점검 device:dev actor:user scope:shared -->\n- 첫 기록\n\n\
                    <!-- e:e2 at:2026-12-26T09:30:00Z device:dev actor:user scope:shared -->\n- 둘째 기록\n";
    assert!(merge_shard_lines(dir.path(), shard, incoming, 64 * 1024).expect("merge"));
    let merged = std::fs::read_to_string(dir.path().join(shard)).expect("read shard");
    assert!(
        merged.contains("첫 기록") && merged.contains("둘째 기록"),
        "{merged}"
    );
}
