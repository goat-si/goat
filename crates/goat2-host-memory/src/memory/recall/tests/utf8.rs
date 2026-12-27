//! Dates read from recalled text with Korean, CJK or emoji across byte 10.

use super::render::extract_attr;
use super::*;

#[test]
fn a_date_attribute_that_is_not_ascii_is_no_date() {
    for value in ["게임엔진", "Thread::게임", "2026-12-2🚀", "全体会議"] {
        assert!(value.len() > 10 && !value.is_char_boundary(10), "{value}");
        for key in ["observed:", "superseded:"] {
            assert_eq!(extract_attr(&format!("<!-- {key}{value} -->"), key), None);
        }
    }
    for lead in 0..=11 {
        for wide in ["é", "스", "🚀"] {
            let text = format!("observed:{}{}", "1".repeat(lead), wide.repeat(4));
            assert_eq!(extract_attr(&text, "observed:"), None, "{text}");
        }
    }
    assert_eq!(
        extract_attr("<!-- observed:2026-12-26 -->", "observed:").as_deref(),
        Some("2026-12-26")
    );
    assert_eq!(
        extract_attr("[observed:2026-12-26게임]", "observed:").as_deref(),
        Some("2026-12-26")
    );
}

#[tokio::test]
async fn recall_reads_a_page_whose_observed_value_is_korean() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false).unwrap();
    fs::create_dir_all(svc.memory_root().join("concepts")).unwrap();
    fs::write(
        svc.memory_root().join("concepts/telemetry.md"),
        "---\nid: 01JE9NOMTIME00000000000001\nkind: concept\n---\n\n## Current\n\
         <!-- fact:telemetry observed:게임엔진 src:user -->\n\
         - Telemetry collector exports OpenTelemetry traces over OTLP gRPC.\n",
    )
    .unwrap();
    svc.rebuild_index().await.unwrap();

    let out = recall_for_turn_with_backend(
        svc.as_ref(),
        &base_request("How does the telemetry collector export OpenTelemetry traces?"),
        &mut HashSet::new(),
        DateTime::parse_from_rfc3339("2026-12-26T09:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
        NON_DEADLINE_TEST_BUDGET,
    )
    .await
    .expect("the page is recalled");
    assert!(
        out.rendered_block
            .contains("- [Shared] concepts/telemetry.md#L"),
        "a value that is not a date shows no date: {}",
        out.rendered_block
    );
}

#[test]
fn episodic_entries_with_a_wide_observed_value_are_recalled_without_a_panic() {
    use goat2_contracts::{MemoryFileKind, MemoryMatchKind, MemorySearchHit};
    let dir = tempfile::tempdir().unwrap();
    let shard = dir.path().join("episodic/2026-12-26/home.md");
    fs::create_dir_all(shard.parent().unwrap()).unwrap();
    let terms = ["canary_gate_v9".to_owned()];
    let recalled_date = |path: &str, observed: &str, match_kind| {
        fs::write(
            &shard,
            format!(
                "## 09:30 UTC · thread:one\n\
                 <!-- e:one src:user observed:{observed} scope:shared -->\n\
                 - Rollout waits for canary_gate_v9.\n"
            ),
        )
        .unwrap();
        let semantic = match_kind == MemoryMatchKind::Semantic;
        let hit = RecallSearchHit {
            hit: MemorySearchHit {
                external_source: None,
                path: path.into(),
                kind: MemoryFileKind::Episodic,
                line: 3,
                end_line: 3,
                excerpt: "- [2026-12-26T09:30:00Z] (home) <!-- mem:one --> Rollout waits".into(),
                match_kind,
                score: 10_000,
                revision: "v1".into(),
                updated_at: "2026-12-26T09:30:00Z".into(),
            },
            semantic_cosine_bps: semantic.then_some(8_000),
        };
        let terms = if semantic { &[][..] } else { &terms[..] };
        let chunks = enrich_shared_hit(Some(dir.path()), &hit, terms, false, None, Some("two"));
        assert_eq!(chunks.len(), 1, "{path} observed:{observed}");
        chunks[0].observed_date.clone()
    };
    for path in ["episodic/2026-12-26.md", "episodic/2026-12-26/home.md"] {
        for kind in [MemoryMatchKind::Exact, MemoryMatchKind::Semantic] {
            for observed in ["게임엔진", "2026-12-2🚀", "全体会議"] {
                assert_eq!(
                    recalled_date(path, observed, kind).as_deref(),
                    Some("2026-12-26"),
                    "a value that is no date falls back to the shard date"
                );
            }
            assert_eq!(
                recalled_date(path, "2026-12-24게임", kind).as_deref(),
                Some("2026-12-24")
            );
        }
    }
}
