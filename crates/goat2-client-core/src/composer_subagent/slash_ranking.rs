//! The order of the `/` menu of a thread. `slash_router` uses it for its own menu, and the phone apps for the commands
//! they offer. `tests/fixtures/slash-ranking.json` holds Rust, Swift and Kotlin to the same answers.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::composer_scoring::{normalize_query, score_composer_text};
use super::composer_triggers::{ProviderSlashCommandInput, SlashSkillInput};

const DESCRIPTION_WEIGHT: f64 = 0.45;

/// The rows to show, as places in the input. Skills come after the commands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashMenuRanking {
    pub commands: Vec<u32>,
    pub skills: Vec<u32>,
}

/// Orders the commands and skills that match what was typed after `/`. An empty query keeps everything as it came.
pub fn rank_slash_menu(
    query: &str,
    commands: &[ProviderSlashCommandInput],
    skills: &[SlashSkillInput],
) -> SlashMenuRanking {
    let query = normalize_query(query, true);
    let rows = commands
        .iter()
        .map(|c| (c.name.as_str(), c.description.as_str()));
    SlashMenuRanking {
        commands: rank_commands(&query, rows, true),
        skills: rank_skills(&query, skills),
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

/// Skills by every name they have and by description. Equal scores go by name. Of two skills with one name the first counts.
fn rank_skills(query: &str, skills: &[SlashSkillInput]) -> Vec<u32> {
    let mut seen = HashSet::new();
    let named: Vec<(u32, &SlashSkillInput)> = (0u32..)
        .zip(skills)
        .filter(|(_, skill)| {
            let key = skill.name.trim().to_ascii_lowercase();
            !key.is_empty() && seen.insert(key)
        })
        .collect();
    let skill_query = if query == "skill" {
        ""
    } else {
        query.strip_prefix("skill:").map_or(query, str::trim)
    };
    if skill_query.is_empty() {
        return named.into_iter().map(|(at, _)| at).collect();
    }

    let mut scored: Vec<(f64, &str, u32)> = named
        .iter()
        .filter_map(|(at, skill)| Some((score_skill(skill_query, skill)?, skill.name.trim(), *at)))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    let mut order: Vec<u32> = scored.into_iter().map(|(_, _, at)| at).collect();

    // The start of the word "skill" also lists the skills that do not match (RN `use-composer-command-menu.ts:729-737`).
    if "skill".starts_with(query) {
        let matched: HashSet<u32> = order.iter().copied().collect();
        order.extend(
            named
                .iter()
                .map(|(at, _)| *at)
                .filter(|at| !matched.contains(at)),
        );
    }
    order
}

fn score_skill(query: &str, skill: &SlashSkillInput) -> Option<f64> {
    let primary = skill
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(skill.name.as_str());
    let mut aliases = skill.aliases.clone();
    if primary != skill.name {
        aliases.push(skill.name.clone());
    }
    if let Some(short) = skill.name.strip_prefix("goat:") {
        aliases.push(short.to_owned());
    }
    let description = Some(skill.description.as_str());
    score_composer_text(query, primary, &aliases, description, DESCRIPTION_WEIGHT)
}
