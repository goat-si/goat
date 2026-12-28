//! Isolated builtin vs user/workspace skill pool budgets and compact first-turn skill index
//! (PRD Part 2-03 §1.2).

use std::path::Path;

use goat2_contracts::{GlobalSkillEntry, SkillSource};

use super::prompt_paths::compress_path_with_home;

// Budgets here are UTF-16 code units (a JavaScript string's `length`), the unit every skill
// prompt budget in this crate uses.

/// Independent budget for the built-in platform skill pool in the first-turn index, counting its
/// section header and omission line.
pub const BUILTIN_SKILL_INDEX_BUDGET_CHARS: usize = 20_000;
/// Independent budget for the user/workspace custom skill pool in the first-turn index, counting
/// its section header and omission line.
pub const CUSTOM_SKILL_INDEX_BUDGET_CHARS: usize = 20_000;
/// Built-in skill budget on a turn while custom skills need the room: custom skills always keep
/// `MAX_TOTAL - BUILTIN_SKILL_TURN_BUDGET_CHARS` (28,000), and built-ins may use whatever the
/// custom skills mentioned in that turn leave free.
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

/// Rendered first-turn skill index with per-pool accounting (`*_chars` are UTF-16 code units of
/// each rendered section, header and omission line included).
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

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn omission_line(omitted: usize, label: &str) -> String {
    format!("\n({omitted} additional {label} skills omitted due to pool budget)")
}

/// Reorder only custom candidates for admission. Built-ins retain their
/// original slots and their own budget. Render survivors in input order.
/// MCP definitions are served separately and never charged to a skill pool.
pub(super) fn select_skills<T>(
    items: &[T],
    scope: impl Fn(&T) -> SkillSource + Copy,
    mut admit: impl FnMut(&T) -> bool,
) -> Vec<bool> {
    let custom = |workspace: bool| {
        items.iter().enumerate().filter_map(move |(index, item)| {
            let source = scope(item);
            (source != SkillSource::Builtin && (source == SkillSource::Workspace) == workspace)
                .then_some(index)
        })
    };
    let mut order = custom(true).chain(custom(false));
    let mut selected = vec![false; items.len()];
    for (index, item) in items.iter().enumerate() {
        let slot = if scope(item) == SkillSource::Builtin {
            index
        } else {
            order.next().expect("one position per custom skill")
        };
        selected[slot] = admit(&items[slot]);
    }
    selected
}

/// One rendered index section: `header`, as many entry lines as fit, and an omission line when
/// some do not. The whole section, header and omission line included, stays within `max_units`.
struct PackedSection {
    rendered: String,
    included: usize,
    omitted: usize,
    units: usize,
}

fn pack_section(
    header: &str,
    label: &str,
    entries: &[&GlobalSkillEntry],
    home_dir: Option<&Path>,
    max_units: usize,
    trigger_max_chars: usize,
) -> PackedSection {
    let all_lines: Vec<_> = entries
        .iter()
        .map(|entry| {
            (
                entry.source.unwrap_or(SkillSource::Goat),
                format_index_line(entry, home_dir, trigger_max_chars),
            )
        })
        .collect();
    // Each line costs its own length plus the newline before it.
    let full_units = utf16_len(header)
        + all_lines
            .iter()
            .map(|(_, line)| 1 + utf16_len(line))
            .sum::<usize>();
    // When something must be left out, room for the longest omission line is kept back first.
    let reserve = if full_units <= max_units {
        0
    } else {
        utf16_len(&omission_line(entries.len(), label))
    };

    let mut remaining = max_units.saturating_sub(utf16_len(header) + reserve);
    let selected = select_skills(
        &all_lines,
        |(source, _)| *source,
        |(_, line)| {
            let cost = 1 + utf16_len(line);
            if cost > remaining {
                return false;
            }
            remaining -= cost;
            true
        },
    );
    let lines: Vec<_> = all_lines
        .into_iter()
        .zip(selected)
        .filter_map(|((_, line), keep)| keep.then_some(line))
        .collect();
    let omitted = entries.len() - lines.len();
    let mut rendered = if lines.is_empty() {
        header.to_owned()
    } else {
        format!("{header}\n{}", lines.join("\n"))
    };
    if omitted > 0 {
        rendered.push_str(&omission_line(omitted, label));
    }
    // Nothing fit and not even the header with its omission line does: leave the section out.
    if lines.is_empty() && (omitted == 0 || utf16_len(&rendered) > max_units) {
        return PackedSection {
            rendered: String::new(),
            included: 0,
            omitted,
            units: 0,
        };
    }
    let units = utf16_len(&rendered);
    PackedSection {
        rendered,
        included: lines.len(),
        omitted,
        units,
    }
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

    let custom = pack_section(
        "## Workspace & User Skills",
        "custom",
        &custom_entries,
        home_dir,
        budgets.custom_max_chars,
        budgets.trigger_max_chars,
    );
    let builtin = pack_section(
        "## Built-in Skills",
        "built-in",
        &builtin_entries,
        home_dir,
        budgets.builtin_max_chars,
        budgets.trigger_max_chars,
    );

    let rendered = [custom.rendered.as_str(), builtin.rendered.as_str()]
        .into_iter()
        .filter(|section| !section.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");

    FirstTurnSkillIndex {
        rendered,
        builtin_included: builtin.included,
        builtin_omitted: builtin.omitted,
        builtin_chars: builtin.units,
        custom_included: custom.included,
        custom_omitted: custom.omitted,
        custom_chars: custom.units,
    }
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
