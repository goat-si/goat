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
