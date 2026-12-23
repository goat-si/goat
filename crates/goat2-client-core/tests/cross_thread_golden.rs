//! Replays the vectors of messages between threads (tests/fixtures/cross-thread.json) through the Rust client core. The
//! same file runs in packages/goat2-client/runtime/crossThreadGolden.test.ts.

use goat2_client_core::composer_subagent::{
    CrossThreadFeedEntry, FeedThreadTitleIndex, bot_mention_aliases, collect_cross_thread_targets,
    korean_address,
};
use goat2_client_core::diagnostics::redact_text;
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

/// The vectors hold a call's input and output as JSON. The core takes them as text, as the apps have them.
fn feed(input: &Value) -> Vec<CrossThreadFeedEntry> {
    let entries = input["entries"].as_array().expect("entries");
    entries
        .iter()
        .map(|entry| {
            let mut entry = entry.clone();
            if entry["type"] == "item" {
                let item = entry["value"].as_object_mut().expect("item");
                for (key, json_key) in [("input", "inputJson"), ("output", "outputJson")] {
                    if let Some(value) = item.remove(key) {
                        item.insert(json_key.to_owned(), json!(value.to_string()));
                    }
                }
                item.entry("outputOmitted").or_insert(json!(false));
            }
            serde_json::from_value(entry).expect("feed entry")
        })
        .collect()
}

fn feed_thread_titles(input: &Value) -> Value {
    let index = FeedThreadTitleIndex::build(&feed(input));
    let asks = input["asks"].as_array().expect("asks");
    asks.iter()
        .map(|ask| {
            json!(index.title_of(
                text(ask, "threadId"),
                ask["host"].as_str(),
                ask["nodeId"].as_str()
            ))
        })
        .collect()
}

#[test]
fn rust_gives_the_shared_answers_for_messages_between_threads() {
    golden::replay(
        include_str!("fixtures/cross-thread.json"),
        &[
            ("botMentionAliases", |input| {
                json!(bot_mention_aliases(
                    text(input, "query"),
                    text(input, "name"),
                    text(input, "botId")
                ))
            }),
            ("feedThreadTitles", feed_thread_titles),
            ("koreanAddress", |input| {
                json!(korean_address(text(input, "text")))
            }),
            ("redactedText", |input| {
                json!(redact_text(text(input, "text")))
            }),
            ("turnThreadTargets", |input| {
                let mut cards = json!(collect_cross_thread_targets(&feed(input)));
                // Only the native apps show these (turn_thread_cards in src/composer_subagent/gap_tests.rs).
                for card in cards.as_array_mut().expect("cards") {
                    let card = card.as_object_mut().expect("card");
                    for key in ["callKind", "isSubagent", "modelLabel", "providerLabel"] {
                        card.remove(key).expect("a native field");
                    }
                }
                cards
            }),
        ],
    );
}
