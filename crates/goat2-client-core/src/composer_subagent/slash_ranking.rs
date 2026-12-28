//! The order of the `/` menu of a thread. `slash_router` uses it for its own menu, and the phone apps for the commands
//! they offer. `tests/fixtures/slash-ranking.json` holds Rust, Swift and Kotlin to the same answers.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::composer_scoring::{normalize_query, score_composer_text};
use super::composer_triggers::ProviderSlashCommandInput;
use super::skill_ranking::{
    RankedSkill, SkillRankContext, SkillRankInput, SkillZone, rank_skill_menu,
};

const DESCRIPTION_WEIGHT: f64 = 0.45;

/// The rows to show. Commands are places in the input. Skills come after them, zone by zone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashMenuRanking {
    pub commands: Vec<u32>,
    pub skills: Vec<RankedSkill>,
}

/// Orders the commands and skills that match what was typed after `/`. An empty query keeps every command as it came
/// and lists the skills of this thread only.
pub fn rank_slash_menu(
    query: &str,
    commands: &[ProviderSlashCommandInput],
    skills: &[SkillRankInput],
    context: &SkillRankContext,
) -> SlashMenuRanking {
    let query = normalize_query(query, true);
    let rows = commands
        .iter()
        .map(|c| (c.name.as_str(), c.description.as_str()));
    SlashMenuRanking {
        commands: rank_commands(&query, rows, true),
        skills: rank_skills(&query, skills, context),
    }
}

/// Commands by name, and from two characters on by description. Equal scores keep the order they came in.
pub(super) fn rank_commands<'a>(
    query: &str,
    commands: impl Iterator<Item = (&'a str, &'a str)>,
    searches_descriptions: bool,
) -> Vec<u32> {
    let weight = if searches_descriptions && query.chars().count() >= 2 {
        DESCRIPTION_WEIGHT
    } else {
        0.0
    };
    let mut scored: Vec<(f64, u32)> = (0u32..)
        .zip(commands)
        .filter_map(|(at, (name, description))| {
            if query.is_empty() {
                return Some((0.0, at));
            }
            let score = score_composer_text(query, name, &[], Some(description), weight)?;
            Some((score, at))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, at)| at).collect()
}

fn rank_skills(
    query: &str,
    skills: &[SkillRankInput],
    context: &SkillRankContext,
) -> Vec<RankedSkill> {
    let wanted = if query == "skill" {
        ""
    } else {
        query.strip_prefix("skill:").map_or(query, str::trim)
    };
    let mut rows = rank_skill_menu(wanted, skills, context);
    if query.is_empty() {
        rows.retain(|row| row.zone == SkillZone::Available);
    } else if !wanted.is_empty() && "skill".starts_with(query) {
        // The start of the word "skill" also lists the skills of this thread that do not match.
        let matched: HashSet<u32> = rows.iter().map(|row| row.index).collect();
        let others = rank_skill_menu("", skills, context)
            .into_iter()
            .filter(|row| row.zone == SkillZone::Available && !matched.contains(&row.index));
        let at = rows.partition_point(|row| row.zone == SkillZone::Available);
        rows.splice(at..at, others);
    }
    rows
}
