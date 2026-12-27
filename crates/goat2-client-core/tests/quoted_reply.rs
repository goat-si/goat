//! The golden vectors shared with packages/goat2-client/src/quotedReply.test.ts.

use goat2_client_core::quoted_reply::{fallback_text, quote_excerpt, split_legacy_quote};
use goat2_contracts::QUOTE_EXCERPT_MAX_CHARS;
use serde_json::{Value, json};

fn cases(section: &str) -> Vec<Value> {
    let vectors: Value =
        serde_json::from_str(include_str!("fixtures/quoted-reply.json")).expect("vectors");
    vectors[section].as_array().expect("section").clone()
}

#[test]
fn excerpts_match_the_vectors() {
    for case in cases("excerpt") {
        let excerpt = quote_excerpt(case["markdown"].as_str().expect("markdown"));
        assert_eq!(json!(excerpt), case["expect"], "{}", case["name"]);
        assert!(excerpt.chars().count() <= QUOTE_EXCERPT_MAX_CHARS);
    }
}

#[test]
fn legacy_messages_match_the_vectors() {
    for case in cases("legacy") {
        let files = case["attachments"].as_bool().unwrap_or(false);
        let split = split_legacy_quote(case["text"].as_str().expect("text"), files)
            .map(|s| json!({ "quoted": s.quoted, "excerpt": s.excerpt, "body": s.body }));
        assert_eq!(
            split.unwrap_or(Value::Null),
            case["expect"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn the_fallback_matches_the_vectors_and_splits_back() {
    for case in cases("fallback") {
        let quote = serde_json::from_value(case["quote"].clone()).expect("quote");
        let text = case["text"].as_str().expect("text");
        let sent = fallback_text(&quote, text);
        assert_eq!(json!(sent), case["expect"], "{}", case["name"]);
        if sent != text {
            let split = split_legacy_quote(&sent, true).expect("the fallback splits");
            assert_eq!(
                (split.quoted.as_str(), split.body.as_str()),
                (quote.stored_text(), text)
            );
        }
    }
}

#[test]
fn hostile_lines_stay_fast() {
    for unit in [
        "*", "**a ", "[", "![", "<a", "`", "~~a ", "> ", "|", "\\", "_a ",
    ] {
        let started = std::time::Instant::now();
        quote_excerpt(&unit.repeat(200_000));
        assert!(started.elapsed().as_secs() < 5, "{unit}");
    }
}
