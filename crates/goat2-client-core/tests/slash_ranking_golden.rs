//! Replays the order of the `/` menu (`tests/fixtures/slash-ranking.json`). `SlashRankingVectorTests.swift` and
//! `SlashRankingVectorsTest.kt` replay the same file, against the library or against the stand-in of a build without it.

use goat2_client_core::composer_subagent::{
    ProviderSlashCommandInput, SlashSkillInput, rank_slash_menu,
};
use serde_json::Value;

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn menu(input: &Value) -> Value {
    let commands: Vec<ProviderSlashCommandInput> =
        serde_json::from_value(input["commands"].clone()).expect("commands");
    let skills: Vec<SlashSkillInput> =
        serde_json::from_value(input["skills"].clone()).expect("skills");
    serde_json::to_value(rank_slash_menu(text(input, "query"), &commands, &skills)).expect("json")
}

#[test]
fn the_slash_menu_has_one_order() {
    golden::replay(
        include_str!("fixtures/slash-ranking.json"),
        &[("menus", menu)],
    );
}
