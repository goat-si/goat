//! Isolated builtin vs user/workspace skill pool budgets and compact first-turn skill index
//! (PRD Part 2-03 §1.2).

use std::path::Path;

use goat2_contracts::{GlobalSkillEntry, SkillSource};

use super::prompt_paths::compress_path_with_home;

/// Independent character budget for the built-in platform skill pool in the first-turn index.
pub const BUILTIN_SKILL_INDEX_BUDGET_CHARS: usize = 20_000;
/// Independent character budget for the user/workspace custom skill pool in the first-turn index.
pub const CUSTOM_SKILL_INDEX_BUDGET_CHARS: usize = 20_000;
/// Independent UTF-16 budget ceiling for built-in skills on a turn (preserving >= 28,000 for custom).
pub const BUILTIN_SKILL_TURN_BUDGET_CHARS: usize = 20_000;
/// Maximum built-in skill slots per turn (reserving >= 5 of 8 slots for custom skills).
pub const MAX_BUILTIN_SKILLS_PER_TURN: usize = 3;
/// Maximum characters for a single-line trigger summary in the first-turn skill index.
pub const FIRST_TURN_TRIGGER_MAX_CHARS: usize = 120;

/// Options controlling [`format_first_turn_skill_index_with_budgets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillIndexBudgets {
    pub builtin_max_chars: usize,
    pub custom_max_chars: usize,
    pub trigger_max_chars: usize,
}

impl Default for SkillIndexBudgets {
    fn default() -> Self {
        Self {
            builtin_max_chars: BUILTIN_SKILL_INDEX_BUDGET_CHARS,
            custom_max_chars: CUSTOM_SKILL_INDEX_BUDGET_CHARS,
            trigger_max_chars: FIRST_TURN_TRIGGER_MAX_CHARS,
        }
    }
}

/// Rendered first-turn skill index with per-pool accounting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstTurnSkillIndex {
    pub rendered: String,
    pub builtin_included: usize,
    pub builtin_omitted: usize,
    pub builtin_chars: usize,
    pub custom_included: usize,
    pub custom_omitted: usize,
    pub custom_chars: usize,
}

/// Extracts a compact 1-line trigger from a skill description, discarding subsequent paragraphs
/// and truncating cleanly at `max_chars` Unicode scalar values so long descriptions stay deferred
/// until activation.
fn compact_one_line_trigger(description: Option<&str>, max_chars: usize) -> Option<String> {
    let raw = description?.trim();
    if raw.is_empty() || max_chars == 0 {
        return None;
    }
    let first_line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let collapsed = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let count = collapsed.chars().count();
    if count <= max_chars {
        return Some(collapsed);
    }
    if max_chars <= 1 {
        return Some(collapsed.chars().take(max_chars).collect());
    }
    let truncated: String = collapsed.chars().take(max_chars - 1).collect();
    Some(format!("{}…", truncated.trim_end()))
}

fn format_index_line(
    entry: &GlobalSkillEntry,
    home_dir: Option<&Path>,
    trigger_max_chars: usize,
) -> String {
    let name = entry.slug.as_deref().unwrap_or(entry.name.as_str());
    let path = compress_path_with_home(&entry.path, home_dir);
    match compact_one_line_trigger(entry.description.as_deref(), trigger_max_chars) {
        Some(trigger) => format!("- {name} ({path}) — {trigger}"),
        None => format!("- {name} ({path})"),
    }
}

fn pack_pool(
    entries: &[&GlobalSkillEntry],
    home_dir: Option<&Path>,
    max_chars: usize,
    trigger_max_chars: usize,
) -> (Vec<String>, usize, usize, usize) {
    let mut lines = Vec::new();
    let mut used_chars = 0usize;
    let mut omitted = 0usize;

    for entry in entries {
        let line = format_index_line(entry, home_dir, trigger_max_chars);
        let line_chars = line.chars().count();
        let sep = usize::from(!lines.is_empty());
        if used_chars.saturating_add(sep).saturating_add(line_chars) <= max_chars {
            used_chars = used_chars.saturating_add(sep).saturating_add(line_chars);
            lines.push(line);
        } else {
            omitted = omitted.saturating_add(1);
        }
    }

    let included = lines.len();
    (lines, included, omitted, used_chars)
}

/// Renders a compact first-turn skill index with strictly isolated built-in (`20,000`-char)
/// and user/workspace custom (`20,000`-char) budgets, omitting full descriptions/bodies until
/// activation. Disabled skills and `disable-model-invocation` (`user_invocation_only == Some(true)`)
/// entries are excluded.
pub fn format_first_turn_skill_index(
    entries: &[GlobalSkillEntry],
    home_dir: Option<&Path>,
) -> FirstTurnSkillIndex {
    format_first_turn_skill_index_with_budgets(entries, home_dir, SkillIndexBudgets::default())
}

/// Renders a compact first-turn skill index with explicit per-pool budgets.
pub fn format_first_turn_skill_index_with_budgets(
    entries: &[GlobalSkillEntry],
    home_dir: Option<&Path>,
    budgets: SkillIndexBudgets,
) -> FirstTurnSkillIndex {
    let mut builtin_entries: Vec<&GlobalSkillEntry> = Vec::new();
    let mut custom_entries: Vec<&GlobalSkillEntry> = Vec::new();

    for entry in entries {
        if !entry.enabled || entry.user_invocation_only == Some(true) {
            continue;
        }
        if entry.source == Some(SkillSource::Builtin) {
            builtin_entries.push(entry);
        } else {
            custom_entries.push(entry);
        }
    }

    let (custom_lines, custom_included, custom_omitted, custom_chars) = pack_pool(
        &custom_entries,
        home_dir,
        budgets.custom_max_chars,
        budgets.trigger_max_chars,
    );
    let (builtin_lines, builtin_included, builtin_omitted, builtin_chars) = pack_pool(
        &builtin_entries,
        home_dir,
        budgets.builtin_max_chars,
        budgets.trigger_max_chars,
    );

    let mut sections = Vec::new();
    if !custom_lines.is_empty() {
        let mut block = String::from("## Workspace & User Skills\n");
        block.push_str(&custom_lines.join("\n"));
        if custom_omitted > 0 {
            block.push_str(&format!(
                "\n({custom_omitted} additional custom skills omitted due to pool budget)"
            ));
        }
        sections.push(block);
    }
    if !builtin_lines.is_empty() {
        let mut block = String::from("## Built-in Skills\n");
        block.push_str(&builtin_lines.join("\n"));
        if builtin_omitted > 0 {
            block.push_str(&format!(
                "\n({builtin_omitted} additional built-in skills omitted due to pool budget)"
            ));
        }
        sections.push(block);
    }

    FirstTurnSkillIndex {
        rendered: sections.join("\n\n"),
        builtin_included,
        builtin_omitted,
        builtin_chars,
        custom_included,
        custom_omitted,
        custom_chars,
    }
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
