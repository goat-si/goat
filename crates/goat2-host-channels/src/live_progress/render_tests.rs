use super::*;

#[test]
fn step_text_is_one_short_redacted_line_without_mentions_or_links() {
    let token = format!("ghp_{}", "a1B2".repeat(9));
    let raw = format!("Ask @jun about\nhttps://example.com with {token}");
    let text = step_text(&raw);
    assert!(!text.contains(&token), "{text}");
    assert!(!text.contains('\n'), "{text}");
    assert!(!text.contains("@jun") && !text.contains("://"), "{text}");
    let long = step_text(&"가".repeat(500));
    assert!(long.chars().count() <= MAX_STEP_CHARS + 1, "{long}");
}
