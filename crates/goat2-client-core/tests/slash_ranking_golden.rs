//! Replays the order of the `/` menu (`tests/fixtures/slash-ranking.json`). `SlashRankingVectorTests.swift` and
//! `SlashRankingVectorsTest.kt` replay the same file, against the library or against the stand-in of a build without it.

use goat2_client_core::composer_subagent::{
    ProviderSlashCommandInput, SkillRankContext, SkillRankInput, rank_slash_menu,
};
use serde_json::Value;

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn menu(input: &Value) -> Value {
    let commands: Vec<ProviderSlashCommandInput> =
        serde_json::from_value(input["commands"].clone()).expect("commands");
    let skills: Vec<SkillRankInput> =
        serde_json::from_value(input["skills"].clone()).expect("skills");
    let context: SkillRankContext = input
        .get("context")
        .map(|value| serde_json::from_value(value.clone()).expect("context"))
        .unwrap_or_default();
    let menu = rank_slash_menu(text(input, "query"), &commands, &skills, &context);
    let skills: Vec<u32> = menu.skills.iter().map(|row| row.index).collect();
    serde_json::json!({ "commands": menu.commands, "skills": skills })
}

#[test]
fn the_slash_menu_has_one_order() {
    golden::replay(
        include_str!("fixtures/slash-ranking.json"),
        &[("menus", menu)],
    );
}
