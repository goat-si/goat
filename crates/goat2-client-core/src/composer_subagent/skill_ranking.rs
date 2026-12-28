//! Which skills the `$`, `/` and `@skill:` menus show, in which of two zones and in what order: the skills this thread's agent can
//! use, then those of other harnesses. The rules are those of `skillRanking.ts` on the web, with any harness id in place of its
//! three. `tests/fixtures/skill-ranking.json` holds Rust, Swift and Kotlin to the same answers.

use std::cmp::Ordering;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::composer_scoring::{normalize_query, score_composer_text};
use super::composer_triggers::SlashSkillInput;
use super::mention_usage::{MentionUsage, mention_frecency};

const DESCRIPTION_WEIGHT: f64 = 0.45;
/// Whole words, starts, word starts, initials and choseong reach this, also as an alias. Letters inside a word do not.
const CLEAN_MATCH: f64 = 0.69;
const MAX_HARNESS_ID_CHARS: usize = 64;
const MAX_ZONE_ROWS: usize = 50;

/// One skill as a host or a provider lists it. Skills of the host's own inventory come before those of providers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SkillRankInput {
    pub name: String,
    pub display_name: Option<String>,
    pub description: String,
    pub aliases: Vec<String>,
    pub path: String,
    pub scope: Option<String>,
    pub source: Option<String>,
    pub harness_id: Option<String>,
    pub also_in: Vec<String>,
    pub also_in_harnesses: Vec<String>,
    pub plugin_name: Option<String>,
    /// The driver of the provider that lists the skill. `None` for the host's own inventory.
    pub provider_driver: Option<String>,
    /// `None` is a host that does not say, which means true.
    pub enabled: Option<bool>,
    pub user_invocable: Option<bool>,
}

impl From<&SlashSkillInput> for SkillRankInput {
    fn from(skill: &SlashSkillInput) -> Self {
        Self {
            name: skill.name.clone(),
            display_name: skill.display_name.clone(),
            description: skill.description.clone(),
            aliases: skill.aliases.clone(),
            ..Self::default()
        }
    }
}

/// Where the menu is and what was picked in it before.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SkillRankContext {
    /// The driver of the thread's provider.
    pub provider_driver: Option<String>,
    pub usage: Vec<MentionUsage>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillZone {
    /// "Available in this thread".
    Available,
    /// "Other harnesses".
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSourceKind {
    Workspace,
    Goat,
    Agents,
    Harness,
    BuiltIn,
}

/// A row to show, with its place in the input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RankedSkill {
    pub index: u32,
    /// Tells same-named skills of two harnesses apart. Picks are recorded under it.
    pub id: String,
    pub zone: SkillZone,
    pub source: SkillSourceKind,
    pub harness_id: Option<String>,
    /// The plugin, else the harness. Without one the app names the source in its language.
    pub badge: Option<String>,
    /// How many other places have the skill, shown as `+N`.
    pub also_in_count: u32,
    /// Match quality, 0 to 1.
    pub score: f64,
}

struct Entry<'a> {
    index: u32,
    skill: &'a SkillRankInput,
    name: &'a str,
    source: SkillSourceKind,
    harness: Option<String>,
    places: Vec<String>,
}

/// A harness id or a provider driver as one spelling.
fn canonical_harness(raw: &str) -> Option<String> {
    let id = raw.trim().to_lowercase();
    match id.as_str() {
        "" => None,
        "claudeagent" | "claude-code" | "claude_code" => Some("claude".to_owned()),
        "gemini" => Some("antigravity".to_owned()),
        _ => (id.chars().count() <= MAX_HARNESS_ID_CHARS).then_some(id),
    }
}

/// The kind of a `source` or `scope`, and the harness it names. `None` when it says neither.
fn read_source(raw: Option<&str>) -> Option<(SkillSourceKind, Option<String>)> {
    let word = raw?.trim().to_lowercase();
    Some(match word.as_str() {
        "workspace" | "repo" | "repository" | "project" | "local" => {
            (SkillSourceKind::Workspace, None)
        }
        "goat" => (SkillSourceKind::Goat, None),
        "builtin" | "built_in" | "built-in" => (SkillSourceKind::BuiltIn, None),
        "agents" => (SkillSourceKind::Agents, None),
        "antigravity" | "codex" | "claude" => (SkillSourceKind::Harness, Some(word)),
        _ => return None,
    })
}

fn harness_label(id: &str) -> &str {
    match id {
        "antigravity" => "Antigravity",
        "claude" => "Claude",
        "codex" => "Codex",
        "cursor" => "Cursor",
        "grok" => "Grok",
        "opencode" => "OpenCode",
        "pi" => "Pi",
        "muse" => "Muse Code",
        other => other,
    }
}

fn place(source: SkillSourceKind, harness: Option<&str>) -> String {
    match (source, harness) {
        (SkillSourceKind::Workspace, _) => "@workspace".to_owned(),
        (SkillSourceKind::Goat, _) => "@goat".to_owned(),
        (SkillSourceKind::BuiltIn, _) => "@builtin".to_owned(),
        (_, Some(harness)) => harness.to_owned(),
        _ => "@agents".to_owned(),
    }
}

impl<'a> Entry<'a> {
    fn read(index: u32, skill: &'a SkillRankInput, active: Option<&str>) -> Option<Self> {
        let name = skill.name.trim();
        if name.is_empty() {
            return None;
        }
        let said =
            read_source(skill.source.as_deref()).or_else(|| read_source(skill.scope.as_deref()));
        let (mut source, named) = said.clone().unwrap_or((SkillSourceKind::Agents, None));
        // The `goat:` names are GOAT's own.
        let is_goat_name = name.to_ascii_lowercase().starts_with("goat:");
        if skill.provider_driver.is_some() && is_goat_name && source != SkillSourceKind::Goat {
            return None;
        }
        let mut harness = None;
        if matches!(source, SkillSourceKind::Agents | SkillSourceKind::Harness) {
            harness = skill
                .harness_id
                .as_deref()
                .and_then(canonical_harness)
                .or(named)
                .or_else(|| match said {
                    None => skill.provider_driver.as_deref().and_then(canonical_harness),
                    Some(_) => None,
                });
            source = match harness {
                Some(_) => SkillSourceKind::Harness,
                None => SkillSourceKind::Agents,
            };
        }

        let mut places = vec![place(source, harness.as_deref())];
        let also_sources = skill
            .also_in
            .iter()
            .filter_map(|raw| read_source(Some(raw)));
        let also_harnesses = skill
            .also_in_harnesses
            .iter()
            .filter_map(|raw| Some((SkillSourceKind::Harness, Some(canonical_harness(raw)?))));
        let others: Vec<(SkillSourceKind, Option<String>)> =
            also_sources.chain(also_harnesses).collect();
        for (kind, named) in &others {
            let other = place(*kind, named.as_deref());
            if !places.contains(&other) {
                places.push(other);
            }
        }
        // A skill of another harness that this thread can use too belongs to the thread.
        if source == SkillSourceKind::Harness && harness.as_deref() != active {
            let reachable = others
                .into_iter()
                .filter(|(kind, named)| {
                    *kind != SkillSourceKind::Harness
                        || (named.is_some() && named.as_deref() == active)
                })
                .min_by_key(|(kind, _)| (*kind != SkillSourceKind::Harness, *kind));
            if let Some((kind, named)) = reachable {
                source = kind;
                harness = named;
            }
        }
        Some(Self {
            index,
            skill,
            name,
            source,
            harness,
            places,
        })
    }

    fn is_shown(&self) -> bool {
        self.skill.enabled != Some(false) && self.skill.user_invocable != Some(false)
    }

    fn zone(&self, active: Option<&str>) -> SkillZone {
        if self.source == SkillSourceKind::Harness && self.harness.as_deref() != active {
            SkillZone::Other
        } else {
            SkillZone::Available
        }
    }

    fn id(&self) -> String {
        let place = place(self.source, self.harness.as_deref());
        let place = place.replace('%', "%25").replace('/', "%2F");
        format!("skill:{place}/{}", self.name.to_lowercase())
    }

    fn file(&self) -> String {
        let path = self.skill.path.trim().replace('\\', "/").to_lowercase();
        path.trim_end_matches("/skill.md")
            .trim_end_matches('/')
            .to_owned()
    }

    fn label(&self) -> &str {
        let shown = self.skill.display_name.as_deref().map_or("", str::trim);
        if shown.is_empty() { self.name } else { shown }
    }

    fn badge(&self) -> Option<String> {
        let plugin = self.skill.plugin_name.as_deref().map_or("", str::trim);
        if !plugin.is_empty() {
            return Some(plugin.to_owned());
        }
        self.harness
            .as_deref()
            .map(|id| harness_label(id).to_owned())
    }

    /// The match quality, and whether a name matched. Other than a name, only the description is searched.
    fn score(&self, query: &str) -> Option<(f64, bool)> {
        let label = self.label();
        let mut aliases = self.skill.aliases.clone();
        if label != self.name {
            aliases.push(self.name.to_owned());
        }
        aliases.extend(self.name.strip_prefix("goat:").map(str::to_owned));
        aliases.extend(self.skill.plugin_name.clone());
        if let Some(score) = score_composer_text(query, label, &aliases, None, 0.0) {
            return Some((score, true));
        }
        let description = Some(self.skill.description.as_str());
        score_composer_text(query, label, &aliases, description, DESCRIPTION_WEIGHT)
            .map(|score| (score, false))
    }
}

/// One entry per harness and name, and per file and name. The first one stays and learns where else the skill is. A skill the
/// host's own inventory turned off hides the copies the providers list.
fn merge_entries<'a>(skills: &'a [SkillRankInput], active: Option<&str>) -> Vec<Entry<'a>> {
    let mut merged: Vec<Entry<'a>> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut by_file: HashMap<(String, String), usize> = HashMap::new();
    for (index, skill) in (0u32..).zip(skills) {
        let Some(entry) = Entry::read(index, skill, active) else {
            continue;
        };
        let file = entry.file();
        let file_key = (!file.is_empty()).then(|| (file, entry.name.to_lowercase()));
        let same_file = file_key
            .as_ref()
            .and_then(|key| by_file.get(key).copied())
            .filter(|at| merged[*at].is_shown() || merged[*at].skill.provider_driver.is_none());
        let known = by_id.get(&entry.id()).copied().or(same_file);
        let Some(at) = known else {
            by_id.insert(entry.id(), merged.len());
            if let Some(key) = file_key {
                by_file.entry(key).or_insert(merged.len());
            }
            merged.push(entry);
            continue;
        };
        let first = &mut merged[at];
        for place in &entry.places {
            if !first.places.contains(place) {
                first.places.push(place.clone());
            }
        }
        // Two lists of one skill: it is available here when one of them says so.
        let is_reached = entry.zone(active) == SkillZone::Available;
        if is_reached && first.zone(active) == SkillZone::Other {
            first.source = entry.source;
            first.harness = entry.harness;
            by_id.entry(first.id()).or_insert(at);
        }
    }
    merged
}

/// Zone 1 lists shared skills, then the harness of the thread, then GOAT's own.
fn tier(entry: &Entry<'_>) -> u8 {
    match entry.source {
        SkillSourceKind::Workspace | SkillSourceKind::Goat | SkillSourceKind::Agents => 0,
        SkillSourceKind::Harness => 1,
        SkillSourceKind::BuiltIn => 2,
    }
}

/// Orders the skills for what was typed after `$`. Every row of zone 1 comes before zone 2.
pub fn rank_skill_menu(
    query: &str,
    skills: &[SkillRankInput],
    context: &SkillRankContext,
) -> Vec<RankedSkill> {
    let active = context
        .provider_driver
        .as_deref()
        .and_then(canonical_harness);
    let active = active.as_deref();
    let query = normalize_query(query, true);
    let entries = merge_entries(skills, active);
    let shown = entries.iter().filter(|entry| entry.is_shown());

    if query.is_empty() {
        let rows = shown.map(|entry| (entry, 0.5, true)).collect();
        return ordered(rows, context, active, |a, b| {
            (tier(a.0), a.0.harness.as_deref()).cmp(&(tier(b.0), b.0.harness.as_deref()))
        });
    }
    let mut rows: Vec<(&Entry<'_>, f64, bool)> = shown
        .filter_map(|entry| {
            let (score, by_name) = entry.score(&query)?;
            let is_clean = by_name && score >= CLEAN_MATCH;
            (is_clean || entry.zone(active) == SkillZone::Available)
                .then_some((entry, score, by_name))
        })
        .collect();
    let has_clean = rows
        .iter()
        .any(|row| row.2 && row.1 >= CLEAN_MATCH && row.0.zone(active) == SkillZone::Available);
    if has_clean {
        // Next to a clean match, a word of a description or loose letters are noise.
        rows.retain(|row| row.2 && row.1 > 0.5);
    }
    ordered(rows, context, active, |a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| tier(a.0).cmp(&tier(b.0)))
    })
}

type Row<'e, 'a> = (&'e Entry<'a>, f64, bool);

fn ordered<'e, 'a>(
    rows: Vec<Row<'e, 'a>>,
    context: &SkillRankContext,
    active: Option<&str>,
    first_by: impl Fn(&Row<'e, 'a>, &Row<'e, 'a>) -> Ordering,
) -> Vec<RankedSkill> {
    let usage: HashMap<&str, f64> = context
        .usage
        .iter()
        .map(|entry| (entry.id.as_str(), mention_frecency(entry, context.now_ms)))
        .collect();
    let mut keyed: Vec<(Row<'e, 'a>, SkillZone, String, f64, String)> = rows
        .into_iter()
        .map(|row| {
            let id = row.0.id();
            let frecency = usage.get(id.as_str()).copied().unwrap_or(0.0);
            let label = row.0.label().to_lowercase();
            (row, row.0.zone(active), id, frecency, label)
        })
        .collect();
    keyed.sort_by(|a, b| {
        (a.1 as u8)
            .cmp(&(b.1 as u8))
            .then_with(|| first_by(&a.0, &b.0))
            .then_with(|| b.3.total_cmp(&a.3))
            .then_with(|| a.0.0.source.cmp(&b.0.0.source))
            .then_with(|| a.4.cmp(&b.4))
            .then_with(|| a.0.0.harness.cmp(&b.0.0.harness))
            .then_with(|| a.0.0.index.cmp(&b.0.0.index))
    });
    let mut counts = [0usize; 2];
    keyed
        .into_iter()
        .filter(|row| {
            counts[row.1 as usize] += 1;
            counts[row.1 as usize] <= MAX_ZONE_ROWS
        })
        .map(|((entry, score, _), zone, id, _, _)| RankedSkill {
            index: entry.index,
            id,
            zone,
            source: entry.source,
            harness_id: entry.harness.clone(),
            badge: entry.badge(),
            also_in_count: entry.places.len() as u32 - 1,
            score,
        })
        .collect()
}
