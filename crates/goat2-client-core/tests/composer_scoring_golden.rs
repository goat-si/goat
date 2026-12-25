//! Replays the search scores of the composer menus (`tests/fixtures/composer-scoring.json`). `ComposerScoringVectorTests.swift` and
//! `ComposerScoringVectorsTest.kt` replay the same file, against the library or against the stand-in of a build without it.

use goat2_client_core::composer_subagent::{WeightedSearchField, score_composer_fields};
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn score(input: &Value) -> Value {
    let aliases: Vec<String> =
        serde_json::from_value(input["aliases"].clone()).expect("aliases");
    let secondary: Vec<WeightedSearchField> =
        serde_json::from_value(input["secondary"].clone()).expect("secondary");
    let score = score_composer_fields(
        text(input, "query"),
        text(input, "primary"),
        &aliases,
        &secondary,
    );
    // Six digits, as the fixture has them: the sums differ in the last bit between languages.
    json!(score.map(|value| (value * 1e6).round() / 1e6))
}

#[test]
fn rust_scores_composer_rows_as_the_apps_did() {
    golden::replay(
        include_str!("fixtures/composer-scoring.json"),
        &[("scores", score)],
    );
}
