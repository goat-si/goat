//! Demoting L1 bullets into a page a Windows editor saved with CRLF line ends.

use super::*;

#[test]
fn demoted_bullets_go_to_the_end_of_history_in_a_korean_crlf_page() {
    let bullet = build_parsed_bullet(None, vec!["- 게임엔진 누락 여부 점검".to_owned()]);
    // Each CRLF line above the insertion point moved a line-counted offset one byte back.
    for lines in 0..=12 {
        let head = format!(
            "# 주제\r\n\r\n## Current\r\n- 현재\r\n\r\n## History\r\n{}\r\n",
            "- 이전 기록 🚀\r\n".repeat(lines)
        );
        let next = "## 다음\r\n- 끝\r\n";
        let (updated, changed) = append_demoted_bullets_to_l2_content(
            &format!("{head}{next}"),
            std::slice::from_ref(&bullet),
        );
        assert!(changed);
        let inserted = updated
            .strip_prefix(&head)
            .and_then(|rest| rest.strip_suffix(next))
            .unwrap_or_else(|| panic!("{lines} lines: the page text moved: {updated:?}"));
        assert!(inserted.starts_with("\n<!-- demoted:"), "{inserted:?}");
        assert!(
            inserted.contains("- 게임엔진 누락 여부 점검\n"),
            "{inserted:?}"
        );
    }
}

#[test]
fn demoted_bullets_follow_a_history_heading_without_a_line_end() {
    let bullet = build_parsed_bullet(None, vec!["- 점검".to_owned()]);
    let page = "# 주제\r\n\r\n## History";
    let (updated, changed) = append_demoted_bullets_to_l2_content(page, &[bullet]);
    assert!(changed);
    assert!(
        updated.starts_with(&format!("{page}\n<!-- demoted:")),
        "{updated:?}"
    );
}
