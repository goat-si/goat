//! `codex://threads/<uuid>` links. Swift (`CodexThreadLinkTests`) and Kotlin (`CodexThreadLinkTest`) read the same vectors.

use goat2_client_markdown::{LinkTarget, NodeKind, classify_link, parse};
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!("fixtures/codex-thread-links.json")).expect("vectors")
}

#[test]
fn only_a_link_to_a_session_names_a_thread() {
    for case in vectors()["hrefs"].as_array().expect("hrefs") {
        let href = case["href"].as_str().expect("href");
        let thread = match classify_link(href) {
            LinkTarget::Thread { thread_id } => Some(thread_id),
            _ => None,
        };
        assert_eq!(thread.as_deref(), case["thread"].as_str(), "{href}");
    }
}

#[test]
fn a_bare_link_is_found_in_text() {
    for case in vectors()["bare"].as_array().expect("bare") {
        let text = case["text"].as_str().expect("text");
        let blocks = parse(text);
        let NodeKind::Paragraph { text: rich } = &blocks[0].nodes[0].kind else {
            panic!("{text}");
        };
        let link = rich.links.first().map(|link| link.href.as_str());
        assert_eq!(link, case["link"].as_str(), "{text}");
    }
}
