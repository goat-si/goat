//! Replays the two zones of the skill menus and the recent picks (`tests/fixtures/skill-ranking.json`).
//! `SkillRankingVectorTests.swift` and `SkillRankingVectorTest.kt` replay the same file, against the library or against
//! the stand-in of a build without it.

use goat2_client_core::composer_subagent::{
    MentionPrefixKind, MentionUsage, SkillRankContext, SkillRankInput, parse_mention_query,
    rank_recent_mentions, rank_skill_menu, record_mention_pick,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn read<T: DeserializeOwned>(input: &Value, key: &str) -> T {
    serde_json::from_value(input[key].clone()).unwrap_or_else(|error| panic!("{key}: {error}"))
}

/// A row as `<id> <badge or source> +<count>`, under its zone.
fn menu(input: &Value) -> Value {
    let skills: Vec<SkillRankInput> = read(input, "skills");
    let context: SkillRankContext = read(input, "context");
    let mut zones = json!({ "available": [], "other": [] });
    for row in rank_skill_menu(text(input, "query"), &skills, &context) {
        let row = serde_json::to_value(row).expect("row");
        let badge = row["badge"]
            .as_str()
            .or(row["source"].as_str())
            .unwrap_or_default();
        let line = format!(
            "{} {} {badge} +{}",
            row["index"],
            row["id"].as_str().unwrap_or_default(),
            row["alsoInCount"]
        );
        zones[text(&row, "zone")]
            .as_array_mut()
            .expect("zone")
            .push(json!(line));
    }
    zones
}

fn recents(input: &Value) -> Value {
    let usage: Vec<MentionUsage> = read(input, "usage");
    json!(rank_recent_mentions(&usage, read(input, "nowMs")))
}

fn picks(input: &Value) -> Value {
    let usage: Vec<MentionUsage> = read(input, "usage");
    json!(record_mention_pick(
        &usage,
        text(input, "id"),
        read(input, "nowMs")
    ))
}

#[test]
fn the_skill_menus_have_one_order() {
    golden::replay(
        include_str!("fixtures/skill-ranking.json"),
        &[("menus", menu), ("recents", recents), ("picks", picks)],
    );
}

#[test]
fn a_long_list_keeps_fifty_rows_per_zone() {
    let skills: Vec<SkillRankInput> = (0..180)
        .map(|at| SkillRankInput {
            name: format!("s{at:03}"),
            source: Some(if at < 90 { "codex" } else { "claude" }.to_owned()),
            ..SkillRankInput::default()
        })
        .collect();
    let context = SkillRankContext {
        provider_driver: Some("codex".to_owned()),
        ..SkillRankContext::default()
    };
    let rows = rank_skill_menu("", &skills, &context);
    assert_eq!(rows.len(), 100);
    assert_eq!((rows[49].index, rows[50].index), (49, 90));
    assert_eq!(rank_skill_menu("s179", &skills, &context)[0].index, 179);
}

#[test]
fn many_picks_stay_bounded() {
    let mut usage = Vec::new();
    for at in 0..500 {
        usage = record_mention_pick(&usage, &format!("skill:{at}"), at);
    }
    for at in 0..40 {
        usage = record_mention_pick(&usage, "bot:goat", 1_000 + at);
    }
    assert_eq!(usage.len(), 400);
    assert_eq!(usage[0].id, "skill:101");
    let last = usage.last().expect("the last pick");
    assert_eq!(
        (last.id.as_str(), last.picked_at_ms.len()),
        ("bot:goat", 24)
    );
}

#[test]
fn bot_is_a_mention_category() {
    for (raw, query) in [("bot:goat", "goat"), ("Bots: goat", "goat"), ("bot:", "")] {
        let parsed = parse_mention_query(raw);
        assert_eq!(
            (parsed.prefix, parsed.query.as_str()),
            (Some(MentionPrefixKind::Bot), query)
        );
    }
}
