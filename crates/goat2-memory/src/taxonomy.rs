//! Memory v3 taxonomy (docs/design/memory-v3-personal-assistant.md §2-§4): the deterministic
//! classifier shared by `memory.remember` and dreaming, the routing index built from
//! `TAXONOMY.md` hints and existing taxonomy pages, task formatting and archiving, and the
//! skeleton of a new taxonomy page.
//!
//! The classifier only routes when it can name a real subject; anything else returns `None`
//! and the caller keeps its pre-v3 target (`MEMORY.md` or a concept page).

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::MemoryError;
use crate::io::{parse_frontmatter, safe_read_to_string};
use crate::paths::{TAXONOMY_DIRS, resolve_no_symlinks, sanitize_label_slug};

/// Default task ledger page.
pub const DEFAULT_TASKS_PAGE: &str = "tasks/open.md";

/// Pages read per taxonomy folder when building a [TaxonomyIndex] (bounds the cost of a remember).
const INDEX_MAX_PAGES_PER_DIR: usize = 2_000;

/// Filing guide written to `TAXONOMY.md` the first time a fact is filed into a taxonomy folder.
pub const DEFAULT_TAXONOMY_MD: &str = "# Filing guide

Where GOAT files lasting memory. This page is never added to prompts; agents and the nightly
consolidation read it to file facts consistently. Edit it freely.

## Folders
- USER.md: who you are and lasting personal preferences.
- MEMORY.md: operating rules for agents.
- entities/<name>.md: people, organizations, schools, courses, services and places.
- work/<name>.md: non-coding projects such as classes, contracts, applications and life projects.
- playbooks/<name>.md: recurring procedures, checklists and rules for using a service.
- tasks/<list>.md: commitments and action items (tasks/open.md by default).
- projects/<repository>.md: facts about one code repository.
- concepts/<topic>.md: general knowledge that fits nowhere else.

## Page format
Frontmatter, a title, then `## Current` (what is true now) and `## History` (what used to be true).
Entity pages set `kind` (person, org, school, course, service, place, other), `name` and optional
comma-separated `aliases`.

## Tasks
One bullet per item: `- [ ] Submit the report (due 2026-12-20)`. Resolved items are marked `[x]`
(done) or `[-]` (cancelled) and move to `## History`.

## Routing hints
One line per page: the page path without `.md`, a colon, then words that send a fact there.

<!-- Example: - work/kitchen-renovation: kitchen, contractor -->
";

/// Taxonomy folder a fact is filed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaxonomyCategory {
    Entity,
    Work,
    Playbook,
    Task,
}

impl TaxonomyCategory {
    /// Folder name (`entities`, `work`, `playbooks`, `tasks`).
    pub fn dir(self) -> &'static str {
        match self {
            Self::Entity => "entities",
            Self::Work => "work",
            Self::Playbook => "playbooks",
            Self::Task => "tasks",
        }
    }

    /// Category of a folder name.
    pub fn from_dir(dir: &str) -> Option<Self> {
        match dir {
            "entities" => Some(Self::Entity),
            "work" => Some(Self::Work),
            "playbooks" => Some(Self::Playbook),
            "tasks" => Some(Self::Task),
            _ => None,
        }
    }

    /// Category of a page path (`entities/x.md`, also `bots/<id>/entities/x.md`).
    pub fn from_path(path: &str) -> Option<Self> {
        let rel = strip_bot_prefix(path);
        Self::from_dir(rel.split('/').next()?)
    }
}

/// Where a fact goes, with what the classifier learned about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxonomyRoute {
    pub category: TaxonomyCategory,
    /// Scope-relative page path, e.g. `entities/dana-kim.md`.
    pub path: String,
    /// Human subject used for a new page's title and `name`.
    pub subject: String,
    /// Entity kind (`person`, `org`, `school`, `course`, `service`, `place`).
    pub entity_kind: Option<String>,
    /// Due date `YYYY-MM-DD` of a task.
    pub due: Option<String>,
}

#[derive(Debug, Clone)]
struct IndexEntry {
    path: String,
    category: TaxonomyCategory,
    names: Vec<String>,
    entity_kind: Option<String>,
    title: String,
}

/// Routing index: person-written hints from `TAXONOMY.md` plus the names, aliases and titles of
/// existing taxonomy pages, so a fact about a known subject returns to its page.
#[derive(Debug, Clone, Default)]
pub struct TaxonomyIndex {
    entries: Vec<IndexEntry>,
}

impl TaxonomyIndex {
    /// Builds the index from `(scope-relative path, content)` pairs and the `TAXONOMY.md` text.
    pub fn from_pages<'a>(
        pages: impl IntoIterator<Item = (&'a str, &'a str)>,
        taxonomy_md: Option<&str>,
    ) -> Self {
        let mut entries: Vec<IndexEntry> = Vec::new();
        for (path, content) in pages {
            let mut parts = path.split('/');
            let (Some(dir), Some(file), None) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            let Some(category) = TaxonomyCategory::from_dir(dir) else {
                continue;
            };
            let Some(stem) = file.strip_suffix(".md") else {
                continue;
            };
            let fm = parse_frontmatter(content);
            let mut names: Vec<String> = Vec::new();
            let heading = content[fm.body_start_offset.min(content.len())..]
                .lines()
                .find_map(|l| l.trim().strip_prefix("# "))
                .map(str::trim)
                .filter(|h| !h.is_empty());
            let fm_name = fm
                .fields
                .get("name")
                .or_else(|| fm.fields.get("title"))
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let title = fm_name
                .clone()
                .or_else(|| heading.map(str::to_owned))
                .unwrap_or_else(|| stem.replace('-', " "));
            if let Some(aliases) = fm.fields.get("aliases") {
                names.extend(
                    aliases
                        .trim_matches(|c| c == '[' || c == ']')
                        .split(',')
                        .map(|a| a.trim().trim_matches('"').trim_matches('\'').to_owned()),
                );
            }
            // A task list is matched only through aliases and hints: its title ("Open tasks") and
            // slug ("open") are words every task contains.
            if category != TaxonomyCategory::Task {
                names.extend(fm_name);
                names.extend(heading.map(str::to_owned));
                names.push(stem.replace('-', " "));
            }
            let names = clean_names(names);
            let entity_kind = (category == TaxonomyCategory::Entity)
                .then(|| fm.kind().map(str::to_owned))
                .flatten()
                .filter(|k| k != "entity");
            entries.push(IndexEntry {
                path: path.to_owned(),
                category,
                names,
                entity_kind,
                title,
            });
        }
        if let Some(md) = taxonomy_md {
            for (path, keywords) in parse_routing_hints(md) {
                let Some(category) = TaxonomyCategory::from_path(&path) else {
                    continue;
                };
                if let Some(existing) = entries.iter_mut().find(|e| e.path == path) {
                    existing.names.extend(keywords);
                    existing.names = clean_names(std::mem::take(&mut existing.names));
                } else {
                    let stem = path
                        .rsplit('/')
                        .next()
                        .and_then(|f| f.strip_suffix(".md"))
                        .unwrap_or_default();
                    entries.push(IndexEntry {
                        title: stem.replace('-', " "),
                        path,
                        category,
                        names: clean_names(keywords),
                        entity_kind: None,
                    });
                }
            }
        }
        Self { entries }
    }

    /// Loads the index from disk. `bot_id` reads `bots/<botId>/<folder>/*.md` (paths stay
    /// scope-relative) and skips the shared `TAXONOMY.md` so an isolated bot reads nothing shared.
    pub fn load(root: &Path, bot_id: Option<&str>) -> Result<Self, MemoryError> {
        let prefix = bot_id.map(|b| format!("bots/{b}/")).unwrap_or_default();
        let mut pages: Vec<(String, String)> = Vec::new();
        for dir in TAXONOMY_DIRS {
            let rel_dir = format!("{prefix}{dir}");
            let Ok(abs) = resolve_no_symlinks(root, Path::new(&rel_dir)) else {
                continue;
            };
            if !abs.is_dir() {
                continue;
            }
            let mut names: Vec<String> = Vec::new();
            for entry in fs::read_dir(&abs)? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                if let Some(name) = entry.file_name().to_str()
                    && name.ends_with(".md")
                    && !name.starts_with('.')
                {
                    names.push(name.to_owned());
                }
            }
            names.sort();
            names.truncate(INDEX_MAX_PAGES_PER_DIR);
            for name in names {
                let rel = format!("{rel_dir}/{name}");
                if let Ok(Some(content)) = safe_read_to_string(root, Path::new(&rel)) {
                    pages.push((format!("{dir}/{name}"), content));
                }
            }
        }
        let taxonomy_md = if bot_id.is_none() {
            safe_read_to_string(root, Path::new("TAXONOMY.md"))
                .ok()
                .flatten()
        } else {
            None
        };
        Ok(Self::from_pages(
            pages.iter().map(|(p, c)| (p.as_str(), c.as_str())),
            taxonomy_md.as_deref(),
        ))
    }

    /// Display names (lower-cased) of every indexed page in a category, with its path; used by
    /// recall to spot a known entity named in a message.
    pub fn names_for(&self, category: TaxonomyCategory) -> Vec<(String, String)> {
        self.entries
            .iter()
            .filter(|e| e.category == category)
            .flat_map(|e| e.names.iter().map(|n| (e.path.clone(), n.clone())))
            .collect()
    }

    fn best_match(
        &self,
        text: &Normalized,
        raw: &str,
        filter: impl Fn(TaxonomyCategory) -> bool,
    ) -> Option<&IndexEntry> {
        let scrubbed_raw = scrub_incidental_code_and_paths(raw);
        let scrubbed_norm = Normalized::new(&scrubbed_raw);
        let is_long_note = raw.chars().count() > 80;
        let mut best: Option<(&IndexEntry, usize)> = None;
        for entry in self.entries.iter().filter(|e| filter(e.category)) {
            let match_norm = if entry.category == TaxonomyCategory::Entity {
                &scrubbed_norm
            } else {
                text
            };
            for name in &entry.names {
                if !match_norm.contains_term(name) {
                    continue;
                }
                if entry.category == TaxonomyCategory::Entity
                    && !entity_mention_is_primary(&scrubbed_norm.lower, name, is_long_note)
                {
                    continue;
                }
                let len = name.chars().count();
                if best.is_none_or(|(_, l)| len > l) {
                    best = Some((entry, len));
                }
            }
        }
        best.map(|(e, _)| e)
    }

    fn page_named(&self, category: TaxonomyCategory, subject: &str) -> Option<&IndexEntry> {
        let wanted = nfc_lower(subject);
        self.entries.iter().find(|e| {
            e.category == category && (e.names.contains(&wanted) || nfc_lower(&e.title) == wanted)
        })
    }
}

fn clean_names(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in names {
        let n = nfc_lower(raw.trim());
        let alnum = n.chars().filter(|c| c.is_alphanumeric()).count();
        let long_enough = if n.is_ascii() { alnum >= 3 } else { alnum >= 2 };
        if long_enough && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// `- <dir>/<slug>[.md]: kw, kw` lines under `## Routing hints`.
fn parse_routing_hints(md: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let mut in_hints = false;
    for line in md.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("## ") {
            in_hints = h.trim().eq_ignore_ascii_case("routing hints");
            continue;
        }
        if !in_hints {
            continue;
        }
        let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) else {
            continue;
        };
        let Some((path, kws)) = rest.split_once(':') else {
            continue;
        };
        let path = path.trim().trim_matches('`');
        let path = if path.ends_with(".md") {
            path.to_owned()
        } else {
            format!("{path}.md")
        };
        let mut parts = path.split('/');
        let (Some(dir), Some(file), None) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if TaxonomyCategory::from_dir(dir).is_none()
            || crate::paths::validate_slug(file.trim_end_matches(".md"), &path).is_err()
        {
            continue;
        }
        let keywords: Vec<String> = kws
            .split(',')
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .collect();
        if !keywords.is_empty() {
            out.push((path, keywords));
        }
    }
    out
}

/// Strips a leading `bots/<botId>/` from a taxonomy page path.
pub fn strip_bot_prefix(path: &str) -> &str {
    if let Some(rest) = path.strip_prefix("bots/")
        && let Some((_, tail)) = rest.split_once('/')
    {
        return tail;
    }
    path
}

fn nfc_lower(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}

/// Lower-cased text with its whole-word form for ASCII term matching.
struct Normalized {
    lower: String,
    padded_words: String,
}

impl Normalized {
    fn new(text: &str) -> Self {
        let lower = nfc_lower(text);
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        Self {
            padded_words: format!(" {} ", words.join(" ")),
            lower,
        }
    }

    /// ASCII terms match whole words (or a phrase of whole words); non-ASCII terms require a left
    /// token boundary so Korean particles can still attach on the right (`김민수님`, `박민준에게`)
    /// without matching mid-word substrings (`브라우저는` matching `저는`, `안내` matching `내`).
    fn contains_term(&self, term: &str) -> bool {
        if term.is_empty() {
            return false;
        }
        if term.is_ascii() {
            let words: Vec<&str> = term
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();
            !words.is_empty()
                && self
                    .padded_words
                    .contains(&format!(" {} ", words.join(" ")))
        } else {
            let mut from = 0;
            while let Some(rel) = self.lower[from..].find(term) {
                let start = from + rel;
                let left_ok = self.lower[..start]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric());
                if left_ok {
                    return true;
                }
                let step = self.lower[start..].chars().next().map_or(1, char::len_utf8);
                from = start + step;
            }
            false
        }
    }

    fn contains_any(&self, terms: &[&str]) -> bool {
        terms.iter().any(|t| self.contains_term(t))
    }
}

/// Whether `term` occurs in `text` by the classifier's matching rule (ASCII whole words, other
/// scripts as substrings).
pub fn text_mentions(text: &str, term: &str) -> bool {
    Normalized::new(text).contains_term(&nfc_lower(term))
}

// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static ISO_DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d{4}-\d{2}-\d{2})").expect("valid date regex"));

/// First valid `YYYY-MM-DD` date in the text.
pub fn first_iso_date(text: &str) -> Option<String> {
    ISO_DATE
        .captures_iter(text)
        .filter_map(|c| c.get(1))
        .map(|m| m.as_str())
        .find(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
        .map(str::to_owned)
}

/// Strips inline backtick code spans, URLs, and Unix/tilde file paths before matching an
/// existing entity page name so passing CLI/code/path references never hijack an unrelated note.
fn scrub_incidental_code_and_paths(raw: &str) -> String {
    let mut no_code = String::with_capacity(raw.len());
    let mut in_tick = false;
    for ch in raw.chars() {
        if ch == '`' {
            in_tick = !in_tick;
            no_code.push(' ');
            continue;
        }
        if !in_tick {
            no_code.push(ch);
        }
    }
    no_code
        .split_whitespace()
        .filter(|tok| {
            let t = tok.trim_matches(|c: char| {
                matches!(
                    c,
                    '(' | ')' | '[' | ']' | '<' | '>' | ',' | '.' | ';' | ':' | '"' | '\''
                )
            });
            let lower = t.to_ascii_lowercase();
            !(lower.starts_with("http://")
                || lower.starts_with("https://")
                || t.starts_with('/')
                || t.starts_with("~/")
                || t.starts_with("./"))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns `true` when `name` is a real subject mention of an existing entity rather than a passing
/// CLI invocation (e.g. `aside exec`) or a lone incidental mention late in a long unrelated note.
fn entity_mention_is_primary(lower: &str, name: &str, is_long_note: bool) -> bool {
    if name.is_empty() {
        return false;
    }
    const CLI_SUBCOMMANDS: &[&str] = &[
        " exec", " run", " cli", " guide", " --", " -", "/", ".md", ".json", ".rs", ".ts",
    ];
    const TOPIC_FOLLOWERS: &[&str] = &[
        " is ",
        " was ",
        " has ",
        " uses ",
        " runs ",
        " handles ",
        "은 ",
        "는 ",
        "이 ",
        "가 ",
        "의 ",
        "에서 ",
        "에게 ",
        "님",
        "교수",
        "대표",
        "팀장",
    ];
    let single_short_token = !name.contains(' ') && name.chars().count() <= 8;
    let total_chars = lower.chars().count().max(1);

    let mut valid_positions: Vec<usize> = Vec::new();
    let mut has_topic_follower = false;
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find(name) {
        let start = from + rel;
        let end = start + name.len();
        let left_ok = lower[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let right_ok = if name.is_ascii() {
            lower[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphanumeric())
        } else {
            true
        };
        if left_ok && right_ok {
            let tail = &lower[end..];
            let is_cli = single_short_token
                && name.is_ascii()
                && CLI_SUBCOMMANDS.iter().any(|sub| tail.starts_with(sub));
            if !is_cli {
                let char_pos = lower[..start].chars().count();
                valid_positions.push(char_pos);
                if TOPIC_FOLLOWERS.iter().any(|f| tail.starts_with(f)) {
                    has_topic_follower = true;
                }
            }
        }
        let step = lower[start..].chars().next().map_or(1, char::len_utf8);
        from = start + step;
    }

    if valid_positions.is_empty() {
        return false;
    }
    if !is_long_note || !single_short_token {
        return true;
    }
    // For a long note mentioning a short single-word entity, require either subject position
    // (within the first 40% of the note), repetition (>= 2 mentions), or explicit topic syntax.
    valid_positions.len() >= 2
        || has_topic_follower
        || valid_positions[0].saturating_mul(100) <= total_chars.saturating_mul(40)
}

const TASK_EXPLICIT: &[&str] = &[
    "todo",
    "action item",
    "remind me",
    "reminder",
    "follow up with",
    "할 일",
    "할일",
    "리마인드",
    "잊지 말고",
];
const TASK_COMMITMENT: &[&str] = &[
    "need to",
    "needs to",
    "have to",
    "has to",
    "must",
    "should",
    "promised to",
    "해야",
    "제출",
    "납부",
];
const DEADLINE_WORDS: &[&str] = &[
    "by tomorrow",
    "by tonight",
    "by monday",
    "by tuesday",
    "by wednesday",
    "by thursday",
    "by friday",
    "by saturday",
    "by sunday",
    "by next week",
    "by the end of",
    "by end of",
    "deadline",
    "마감",
    "까지",
    "내일",
    "다음 주",
    "이번 주",
];
const RULE_POLICY_EXCLUSIONS: &[&str] = &[
    "always",
    "never",
    "operating rule",
    "operating rules",
    "landing/review",
    "rule:",
    "policy:",
    "invariant",
    "convention",
    "항상",
    "절대",
    "운영규칙",
    "운영 규칙",
    "원칙",
    "규칙",
    "정책",
    "철칙",
    "금지",
    "리뷰 규칙",
    "머지 규칙",
];

fn has_deadline_iso_date(raw: &str) -> bool {
    let lower = nfc_lower(raw);
    let is_short = raw.chars().count() <= 160;
    for m in ISO_DATE.find_iter(&lower) {
        let d = m.as_str();
        if NaiveDate::parse_from_str(d, "%Y-%m-%d").is_err() {
            continue;
        }
        let prefix = &lower[..m.start()];
        let suffix = &lower[m.end()..];
        let trimmed_prefix = prefix.trim_end();
        // Metadata/owner date stamps like `(owner 2026-12-07)`, `[2026-12-07]`, `observed:2026-12-07`
        // are NOT task deadlines.
        let is_metadata_stamp = trimmed_prefix.ends_with("owner")
            || trimmed_prefix.ends_with("observed:")
            || trimmed_prefix.ends_with("updated:")
            || trimmed_prefix.ends_with("created:")
            || trimmed_prefix.ends_with("as of")
            || trimmed_prefix.ends_with("since")
            || (trimmed_prefix.ends_with('[') && suffix.starts_with(']'))
            || (trimmed_prefix.ends_with('(') && suffix.starts_with(')'));
        if is_metadata_stamp {
            continue;
        }
        let has_deadline_cue = ["due", "by", "before", "until", "on", "deadline"]
            .iter()
            .any(|cue| {
                trimmed_prefix.ends_with(cue)
                    && trimmed_prefix[..trimmed_prefix.len() - cue.len()]
                        .chars()
                        .next_back()
                        .is_none_or(|c| !c.is_alphanumeric())
            })
            || suffix.trim_start().starts_with("까지")
            || suffix.trim_start().starts_with("마감");
        if has_deadline_cue || is_short {
            return true;
        }
    }
    false
}

fn has_explicit_due_phrase(lower: &str) -> bool {
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find("due ") {
        let start = from + rel;
        let left_ok = lower[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        if left_ok {
            let rest = lower[start + 4..].trim_start();
            // Reject causal English "due to ..." while keeping "due Friday / due 2026-12-20 / due tomorrow".
            if !rest.starts_with("to ") && !rest.is_empty() {
                return true;
            }
        }
        from = start + 4;
    }
    false
}

fn is_task(text: &Normalized, raw: &str) -> bool {
    let trimmed = raw.trim_start();
    if trimmed.starts_with("[ ]") || trimmed.starts_with("- [ ]") {
        return true;
    }
    if text.contains_any(TASK_EXPLICIT) || text.lower.contains("to-do") {
        return true;
    }
    // Standing operating rules / multi-item policy dumps are never tasks even when they contain
    // `must`/`should` and an owner/release date stamp or `마감`.
    if text.contains_any(RULE_POLICY_EXCLUSIONS) {
        return false;
    }
    if raw.chars().count() > 260 {
        let numbered_items = raw.matches("1.").count()
            + raw.matches("2.").count()
            + raw.matches("3.").count()
            + raw.matches("항목").count();
        if numbered_items >= 2 || raw.matches(';').count() >= 3 {
            return false;
        }
    }
    let has_attached_ko_deadline = text.lower.contains("까지");
    let has_deadline = has_deadline_iso_date(raw)
        || text.contains_any(DEADLINE_WORDS)
        || has_attached_ko_deadline
        || has_explicit_due_phrase(&text.lower);
    if !has_deadline {
        return false;
    }
    // Standalone Korean deadline statement ("졸업 논문 마감은 2026-12-30까지", "월말까지 논문 마감")
    // is a real task when it carries an explicit deadline date or `까지` and is not a standing rule.
    if text.contains_term("마감") && (has_deadline_iso_date(raw) || has_attached_ko_deadline) {
        return true;
    }
    let has_attached_ko_commitment = text.lower.contains("해야");
    text.contains_any(TASK_COMMITMENT)
        || has_attached_ko_commitment
        || has_explicit_due_phrase(&text.lower)
}

const PLAYBOOK_PREFIXES: &[&str] = &[
    "how to ",
    "steps to ",
    "steps for ",
    "procedure for ",
    "process for ",
    "checklist for ",
    "playbook for ",
    "the way to ",
];
const PLAYBOOK_KO: &[&str] = &["방법", "절차", "순서", "체크리스트"];
const CLAUSE_END: &[char] = &[':', ';', ',', '.', '!', '?', '\n', '(', ')'];
const HANGUL_PARTICLES: &[&str] = &["의", "을", "를", "은", "는", "이", "가", "에"];
const KO_PLAYBOOK_STOPWORDS: &[&str] = &[
    "할", "수", "있", "있는", "없", "없는", "하", "하는", "되", "되는", "될", "된", "한", "해",
    "볼", "줄", "쓸", "그", "이", "저", "것", "거", "게", "등", "때", "좀", "더", "잘", "안", "못",
    "다", "또", "및", "위해", "대한", "통해", "같은", "이런", "그런", "저런", "어떤", "무슨",
    "다른", "모든", "내", "제", "우리", "여기", "거기", "어디", "지금", "나중", "그냥", "일단",
    "먼저", "다시", "맞지", "같아", "아닌", "이거", "저거", "그거", "가장", "제일", "좋은", "빠른",
    "쉬운",
];
const EN_PLAYBOOK_STOPWORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "to",
    "for",
    "of",
    "in",
    "on",
    "with",
    "this",
    "that",
    "it",
    "be",
    "do",
    "can",
    "use",
    "get",
    "make",
    "way",
    "thing",
    "stuff",
    "something",
    "anything",
];

fn strip_particle(token: &str) -> &str {
    for p in HANGUL_PARTICLES {
        if let Some(stem) = token.strip_suffix(p)
            && !stem.is_empty()
        {
            return stem;
        }
    }
    token
}

fn is_substantive_playbook_token(token: &str, is_korean: bool) -> bool {
    let trimmed = token.trim();
    if trimmed.is_empty() || trimmed.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    if is_korean {
        if KO_PLAYBOOK_STOPWORDS.contains(&trimmed) {
            return false;
        }
        let stem = strip_particle(trimmed);
        if KO_PLAYBOOK_STOPWORDS.contains(&stem) {
            return false;
        }
        stem.chars().filter(|c| c.is_alphabetic()).count() >= 2
    } else {
        let lower = trimmed.to_ascii_lowercase();
        !EN_PLAYBOOK_STOPWORDS.contains(&lower.as_str())
            && lower.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 3
    }
}

fn playbook_subject(text: &str) -> Option<String> {
    // Long unstructured voice transcripts / prose paragraphs without a heading or colon separator
    // must not auto-mint new playbook pages from incidental "방법"/"how to" clauses.
    if text.chars().count() > 220 && !text.contains(':') && !text.contains('\n') {
        return None;
    }
    let lower = nfc_lower(text);
    for prefix in PLAYBOOK_PREFIXES {
        if let Some(at) = lower.find(prefix) {
            let rest = &lower[at + prefix.len()..];
            let clause = rest.split(CLAUSE_END).next().unwrap_or("");
            let clause = clause.split(" - ").next().unwrap_or("");
            let words: Vec<&str> = clause.split_whitespace().take(5).collect();
            if words
                .iter()
                .any(|w| is_substantive_playbook_token(w, false))
            {
                return Some(words.join(" "));
            }
        }
    }
    let nfc: String = text.nfc().collect();
    for marker in PLAYBOOK_KO {
        let Some(at) = nfc.find(marker) else {
            continue;
        };
        let before = &nfc[..at];
        let clause = before.rsplit(CLAUSE_END).next().unwrap_or("");
        let mut tokens: Vec<&str> = clause.split_whitespace().collect();
        if tokens.len() > 3 {
            tokens = tokens.split_off(tokens.len() - 3);
        }
        // Strip trailing auxiliary/stopword tokens directly before `방법`/`절차` (e.g. `할 수 있는`).
        while tokens.last().is_some_and(|t| {
            KO_PLAYBOOK_STOPWORDS.contains(t) || KO_PLAYBOOK_STOPWORDS.contains(&strip_particle(t))
        }) {
            tokens.pop();
        }
        let cleaned: Vec<&str> = tokens
            .into_iter()
            .filter(|t| !KO_PLAYBOOK_STOPWORDS.contains(t))
            .map(strip_particle)
            .filter(|t| !t.is_empty() && !KO_PLAYBOOK_STOPWORDS.contains(t))
            .collect();
        if cleaned
            .iter()
            .any(|t| is_substantive_playbook_token(t, true))
        {
            return Some(cleaned.join(" "));
        }
    }
    None
}

// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static EN_ENTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:The\s+)?((?:[A-Z][A-Za-z0-9'&.\-]*)(?:\s+(?:[A-Z][A-Za-z0-9'&.\-]*|of|and|&|de|van|von)){0,4})\s+(?:is|was|works|teaches|runs|handles|manages|leads|owns|offers|provides|charges|helps|answers|coaches|tutors)\b(.*)$",
    )
    .expect("valid entity regex")
});
// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static KO_PERSON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\s)([가-힣A-Za-z]{2,10})\s?(?:교수님|교수|선생님|박사님|원장님|대표님|팀장님|과장님|부장님|변호사님|세무사님|님|씨)(?:[^가-힣]|은|는|이|가|께|에게|과|와|의|$)")
        .expect("valid korean person regex")
});
// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static KO_ORG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\s)([가-힣A-Za-z0-9]{1,12}(?:대학교|대학|학교|학원|병원|은행|회사|재단|연구소|센터|보험))")
        .expect("valid korean org regex")
});

const NAME_STOPWORDS: &[&str] = &[
    "i",
    "we",
    "you",
    "he",
    "she",
    "they",
    "it",
    "this",
    "that",
    "these",
    "those",
    "my",
    "our",
    "your",
    "user",
    "the user",
    "memory",
    "goat",
    "lunch",
    "dinner",
    "breakfast",
    "today",
    "tomorrow",
    "everything",
    "nothing",
    "something",
    "everyone",
    "there",
    "here",
];
const KO_STOPNAMES: &[&str] = &[
    "고객",
    "사용자",
    "여러분",
    "우리",
    "저희",
    "당신",
    "선생",
    "교수",
    "손",
    "어머",
    "아버",
];
const PERSON_ROLES: &[&str] = &[
    "advisor",
    "adviser",
    "professor",
    "teacher",
    "tutor",
    "manager",
    "boss",
    "doctor",
    "dentist",
    "therapist",
    "lawyer",
    "attorney",
    "accountant",
    "landlord",
    "landlady",
    "friend",
    "colleague",
    "coworker",
    "co-worker",
    "mentor",
    "recruiter",
    "plumber",
    "electrician",
    "wife",
    "husband",
    "partner",
    "mother",
    "father",
    "mom",
    "dad",
    "sister",
    "brother",
    "son",
    "daughter",
    "aunt",
    "uncle",
    "cousin",
    "grandmother",
    "grandfather",
    "assistant",
    "coach",
    "realtor",
    "cofounder",
    "co-founder",
    "founder",
    "ceo",
    "cto",
    "investor",
    "client",
    "neighbor",
    "roommate",
    "nanny",
    "babysitter",
    "vet",
    "veterinarian",
    "pharmacist",
    "contact",
    "supervisor",
    "classmate",
    "instructor",
    "lecturer",
    "dean",
    "editor",
];
const SCHOOL_WORDS: &[&str] = &["university", "college", "school", "academy", "institute"];
const COURSE_WORDS: &[&str] = &["course", "lecture", "seminar", "module", "class"];
const SERVICE_WORDS: &[&str] = &[
    "service",
    "subscription",
    "app",
    "provider",
    "insurance",
    "plan",
    "platform",
    "airline",
    "carrier",
    "bank",
    "telecom",
    "isp",
    "membership",
    "account",
];
const PLACE_WORDS: &[&str] = &[
    "restaurant",
    "cafe",
    "café",
    "gym",
    "apartment",
    "building",
    "hotel",
    "airport",
    "station",
    "park",
    "office",
    "clinic",
    "hospital",
    "store",
    "shop",
    "salon",
    "pharmacy",
];
const ORG_WORDS: &[&str] = &[
    "company",
    "startup",
    "agency",
    "firm",
    "lab",
    "labs",
    "inc",
    "corp",
    "llc",
    "ltd",
    "department",
    "ministry",
    "nonprofit",
    "foundation",
    "organization",
    "employer",
    "vendor",
    "supplier",
];

fn kind_from_words(words: &Normalized) -> Option<&'static str> {
    if words.contains_any(PERSON_ROLES) {
        Some("person")
    } else if words.contains_any(SCHOOL_WORDS) {
        Some("school")
    } else if words.contains_any(COURSE_WORDS) {
        Some("course")
    } else if words.contains_any(SERVICE_WORDS) {
        Some("service")
    } else if words.contains_any(PLACE_WORDS) {
        Some("place")
    } else if words.contains_any(ORG_WORDS) {
        Some("org")
    } else {
        None
    }
}

fn english_entity(text: &str) -> Option<(String, &'static str)> {
    let first_line = text.trim().lines().next().unwrap_or("");
    let caps = EN_ENTITY.captures(first_line)?;
    let name = caps.get(1)?.as_str().trim().trim_end_matches(['.', '\'']);
    let name = name.strip_suffix("'s").unwrap_or(name);
    if NAME_STOPWORDS.contains(&nfc_lower(name).as_str())
        || name.chars().filter(|c| c.is_alphabetic()).count() < 2
        || (name.len() <= 4 && name.chars().all(|c| c.is_ascii_uppercase()))
    {
        return None;
    }
    let name_words = Normalized::new(name);
    // A kind word inside the name ("Hanbit University", "Acme Labs") decides it first.
    let kind = if name_words.contains_any(SCHOOL_WORDS) {
        Some("school")
    } else if name_words.contains_any(ORG_WORDS) {
        Some("org")
    } else if name_words.contains_any(PLACE_WORDS) {
        Some("place")
    } else {
        kind_from_words(&Normalized::new(caps.get(2).map_or("", |m| m.as_str())))
    }?;
    Some((name.to_owned(), kind))
}

fn korean_entity(text: &str) -> Option<(String, &'static str)> {
    if let Some(c) = KO_PERSON.captures(text)
        && let Some(name) = c.get(1).map(|m| m.as_str())
        && !KO_STOPNAMES.iter().any(|s| name.starts_with(s))
    {
        return Some((name.to_owned(), "person"));
    }
    if let Some(c) = KO_ORG.captures(text)
        && let Some(name) = c.get(1).map(|m| m.as_str())
        && !KO_STOPNAMES.iter().any(|s| name.starts_with(s))
    {
        let kind = if ["대학교", "대학", "학교", "학원"]
            .iter()
            .any(|s| name.ends_with(s))
        {
            "school"
        } else if name.ends_with("병원") {
            "place"
        } else if name.ends_with("보험") || name.ends_with("은행") {
            "service"
        } else {
            "org"
        };
        return Some((name.to_owned(), kind));
    }
    None
}

// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static EN_WORK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b((?:[A-Z][A-Za-z0-9'&\-]*\s+){1,4})(?:project|contract|application|thesis|grant|renovation|proposal)\b",
    )
    .expect("valid work regex")
});
// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static KO_WORK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"([가-힣A-Za-z0-9]{2,12}\s?(?:프로젝트|계약|논문|과제|공모전|신청서|리모델링|이사))",
    )
    .expect("valid korean work regex")
});

fn work_subject(text: &str) -> Option<String> {
    if let Some(c) = EN_WORK.captures(text) {
        let name = c.get(1)?.as_str().trim();
        let name = name.strip_prefix("The ").unwrap_or(name).trim();
        if !name.is_empty() && !NAME_STOPWORDS.contains(&nfc_lower(name).as_str()) {
            return Some(name.to_owned());
        }
    }
    if let Some(c) = KO_WORK.captures(text) {
        return Some(c.get(1)?.as_str().trim().to_owned());
    }
    None
}

// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static EN_NAME_RUN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[A-Z][A-Za-z0-9'&\-]+(?:\s+[A-Z][A-Za-z0-9'&\-]+){0,3}")
        .expect("valid name run regex")
});

/// Proper-name phrases a message names (`Dana Kim`, `Hanbit University`, `김민수`, `한빛대학교`), at most
/// four, in order. A single capitalized word counts only when it is not the first word of a
/// sentence; stop words never count. Recall searches each phrase so a page about a named subject is
/// found even when the rest of the message shares nothing with it.
pub fn name_phrases(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let s = s.trim().trim_end_matches("'s");
        if !s.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(s)) && out.len() < 4 {
            out.push(s.to_owned());
        }
    };
    for m in EN_NAME_RUN.find_iter(text) {
        let words: Vec<&str> = m
            .as_str()
            .split_whitespace()
            .filter(|w| !NAME_STOPWORDS.contains(&nfc_lower(w).as_str()))
            .collect();
        let sentence_start = text[..m.start()]
            .trim_end()
            .chars()
            .last()
            .is_none_or(|c| matches!(c, '.' | '!' | '?' | '\n'));
        let words: Vec<&str> = if sentence_start {
            words.into_iter().skip(1).collect()
        } else {
            words
        };
        let joined = words.join(" ");
        let letters = joined.chars().filter(|c| c.is_alphabetic()).count();
        if (words.len() >= 2 || (words.len() == 1 && letters >= 3))
            && !(joined.len() <= 4 && joined.chars().all(|c| c.is_ascii_uppercase()))
        {
            push(&joined);
        }
    }
    for re in [&*KO_PERSON, &*KO_ORG] {
        for c in re.captures_iter(text) {
            if let Some(name) = c.get(1).map(|m| m.as_str())
                && !KO_STOPNAMES.iter().any(|s| name.starts_with(s))
            {
                push(name);
            }
        }
    }
    out
}

/// Scope-relative page path for a subject in a category.
pub fn page_path(category: TaxonomyCategory, subject: &str) -> String {
    format!(
        "{}/{}.md",
        category.dir(),
        sanitize_label_slug(&nfc_lower(subject))
    )
}

fn route(
    category: TaxonomyCategory,
    subject: String,
    entity_kind: Option<String>,
    due: Option<String>,
) -> TaxonomyRoute {
    TaxonomyRoute {
        path: page_path(category, &subject),
        category,
        subject,
        entity_kind,
        due,
    }
}

fn route_to_entry(entry: &IndexEntry, due: Option<String>) -> TaxonomyRoute {
    TaxonomyRoute {
        category: entry.category,
        path: entry.path.clone(),
        subject: entry.title.clone(),
        entity_kind: entry.entity_kind.clone(),
        due,
    }
}

fn task_route(text: &Normalized, raw: &str, index: &TaxonomyIndex) -> TaxonomyRoute {
    let due = first_iso_date(raw);
    match index.best_match(text, raw, |c| c == TaxonomyCategory::Task) {
        Some(entry) => route_to_entry(entry, due),
        None => TaxonomyRoute {
            category: TaxonomyCategory::Task,
            path: DEFAULT_TASKS_PAGE.to_owned(),
            subject: "Open tasks".to_owned(),
            entity_kind: None,
            due,
        },
    }
}

/// Classifies one fact (order: task, known pages and hints, playbook, entity, work).
pub fn classify(text: &str, index: &TaxonomyIndex) -> Option<TaxonomyRoute> {
    let raw = text.trim();
    if raw.is_empty() {
        return None;
    }
    let norm = Normalized::new(raw);
    if is_task(&norm, raw) {
        return Some(task_route(&norm, raw, index));
    }
    if let Some(entry) = index.best_match(&norm, raw, |c| c != TaxonomyCategory::Task) {
        return Some(route_to_entry(entry, None));
    }
    if let Some(subject) = playbook_subject(raw) {
        return Some(route(TaxonomyCategory::Playbook, subject, None, None));
    }
    if let Some((name, kind)) = english_entity(raw).or_else(|| korean_entity(raw)) {
        if let Some(entry) = index.page_named(TaxonomyCategory::Entity, &name) {
            return Some(route_to_entry(entry, None));
        }
        return Some(route(
            TaxonomyCategory::Entity,
            name,
            Some(kind.to_owned()),
            None,
        ));
    }
    if let Some(subject) = work_subject(raw) {
        if let Some(entry) = index.page_named(TaxonomyCategory::Work, &subject) {
            return Some(route_to_entry(entry, None));
        }
        return Some(route(TaxonomyCategory::Work, subject, None, None));
    }
    None
}

/// Route for an explicitly chosen category. `subject` names the page; without it the classifier
/// must derive a subject of the same category (tasks fall back to [DEFAULT_TASKS_PAGE]).
pub fn route_for_category(
    category: TaxonomyCategory,
    subject: Option<&str>,
    text: &str,
    index: &TaxonomyIndex,
) -> Result<TaxonomyRoute, String> {
    let subject = subject.map(str::trim).filter(|s| !s.is_empty());
    let raw = text.trim();
    let due = first_iso_date(raw);
    if let Some(subject) = subject {
        if let Some(entry) = index.page_named(category, subject) {
            return Ok(route_to_entry(entry, due));
        }
        let entity_kind = (category == TaxonomyCategory::Entity)
            .then(|| english_entity(raw).or_else(|| korean_entity(raw)))
            .flatten()
            .map(|(_, k)| k.to_owned());
        return Ok(route(category, subject.to_owned(), entity_kind, due));
    }
    if category == TaxonomyCategory::Task {
        return Ok(task_route(&Normalized::new(raw), raw, index));
    }
    match classify(raw, index) {
        Some(r) if r.category == category => Ok(r),
        _ => Err(format!(
            "pass subject to file this fact under {}/ (the page name, e.g. a person, service or project)",
            category.dir()
        )),
    }
}

/// Task state written into a bullet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Open,
    Done,
    Cancelled,
}

/// Visible bullet text of a task: `[ ] text (due YYYY-MM-DD)`, `[x] text (done YYYY-MM-DD)` or
/// `[-] text`. Any checkbox already in `text` is replaced.
pub fn format_task_text(text: &str, due: Option<&str>, status: TaskState, today: &str) -> String {
    let base = strip_task_markup(text);
    match status {
        TaskState::Open => match due {
            Some(d) if !base.contains(d) => format!("[ ] {base} (due {d})"),
            _ => format!("[ ] {base}"),
        },
        TaskState::Done => format!("[x] {base} (done {today})"),
        TaskState::Cancelled => format!("[-] {base}"),
    }
}

// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static TASK_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\s*\((?:due|done)\s+\d{4}-\d{2}-\d{2}\)\s*$").expect("valid task suffix regex")
});

/// Text of a task without its checkbox and `(due …)` / `(done …)` suffix.
pub fn strip_task_markup(text: &str) -> String {
    let t = text.trim();
    let t = ["[ ]", "[x]", "[X]", "[-]"]
        .iter()
        .find_map(|b| t.strip_prefix(b))
        .unwrap_or(t)
        .trim();
    TASK_SUFFIX.replace(t, "").trim().to_owned()
}

/// Due date and state of a task bullet (`[ ] … (due 2026-12-20)`), or `None` for a non-task line.
pub fn parse_task_bullet(text: &str) -> Option<(TaskState, Option<String>)> {
    let t = text.trim();
    let state = if t.starts_with("[ ]") {
        TaskState::Open
    } else if t.starts_with("[x]") || t.starts_with("[X]") {
        TaskState::Done
    } else if t.starts_with("[-]") {
        TaskState::Cancelled
    } else {
        return None;
    };
    let due = t
        .rfind("(due ")
        .and_then(|at| t.get(at + 5..at + 15))
        .filter(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
        .map(str::to_owned);
    Some((state, due))
}

/// Dedup key of a fact: lower-cased, task markup removed, punctuation and spacing collapsed.
pub fn fact_key(text: &str) -> String {
    let lower = nfc_lower(&strip_task_markup(text));
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `(memory id, bullet text)` of the current (non-History) single-bullet `<!-- mem:<id> -->` block
/// whose [fact_key] equals `key`.
pub fn find_block_by_key(existing: &str, key: &str) -> Option<(String, String)> {
    if key.is_empty() {
        return None;
    }
    let lines: Vec<&str> = existing.lines().collect();
    let mut in_history = false;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("## ") {
            in_history = h.trim().to_ascii_lowercase().starts_with("history");
            continue;
        }
        if in_history {
            continue;
        }
        let Some(rest) = t.strip_prefix("<!-- mem:").filter(|_| t.ends_with("-->")) else {
            continue;
        };
        let id = rest
            .trim_end_matches("-->")
            .split_whitespace()
            .next()
            .unwrap_or("");
        let Some(bullet) = lines.get(i + 1).map(|l| l.trim()) else {
            continue;
        };
        let Some(body) = bullet.strip_prefix("- ") else {
            continue;
        };
        if !id.is_empty() && fact_key(body) == key {
            return Some((id.to_owned(), body.to_owned()));
        }
    }
    None
}

fn is_resolved_task_bullet(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("- [x]") || t.starts_with("- [X]") || t.starts_with("- [-]")
}

/// Moves resolved task items (`[x]`, `[-]`) and their `<!-- mem: -->` comment from above
/// `## History` to the top of `## History` (created when missing). Open items stay, overdue or
/// not. Returns the new text and how many items moved; a page with nothing to move is returned as is.
pub fn archive_resolved_tasks(content: &str) -> (String, usize) {
    let lines: Vec<&str> = content.lines().collect();
    let history_at = lines.iter().position(|l| {
        l.trim()
            .strip_prefix("## ")
            .is_some_and(|h| h.trim().to_ascii_lowercase().starts_with("history"))
    });
    let head_end = history_at.unwrap_or(lines.len());
    let mut kept: Vec<&str> = Vec::new();
    let mut moved: Vec<&str> = Vec::new();
    let mut count = 0;
    let mut i = 0;
    while i < head_end {
        let line = lines[i];
        let t = line.trim();
        let is_comment = t.starts_with("<!-- mem:") && t.ends_with("-->");
        if is_comment && i + 1 < head_end && is_resolved_task_bullet(lines[i + 1]) {
            moved.push(line);
            moved.push(lines[i + 1]);
            count += 1;
            i += 2;
            continue;
        }
        if is_resolved_task_bullet(line) {
            moved.push(line);
            count += 1;
            i += 1;
            continue;
        }
        kept.push(line);
        i += 1;
    }
    if count == 0 {
        return (content.to_owned(), 0);
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }
    let mut out: Vec<String> = kept.iter().map(|l| (*l).to_owned()).collect();
    out.push(String::new());
    match history_at {
        Some(h) => {
            out.push(lines[h].to_owned());
            out.extend(moved.iter().map(|l| (*l).to_owned()));
            out.extend(lines[h + 1..].iter().map(|l| (*l).to_owned()));
        }
        None => {
            out.push("## History".to_owned());
            out.extend(moved.iter().map(|l| (*l).to_owned()));
        }
    }
    let mut text = out.join("\n");
    text.push('\n');
    (text, count)
}

/// Skeleton of a new taxonomy page: frontmatter (`kind` for entities, `name`), title and an
/// empty `## Current`.
pub fn page_skeleton(route: &TaxonomyRoute) -> String {
    let clean = |s: &str| s.replace(['\r', '\n'], " ").trim().to_owned();
    let title = clean(&display_title(&route.subject));
    let mut out = String::from("---\n");
    if route.category == TaxonomyCategory::Entity
        && let Some(kind) = route
            .entity_kind
            .as_deref()
            .map(clean)
            .filter(|k| !k.is_empty())
    {
        out.push_str(&format!("kind: {kind}\n"));
    }
    out.push_str(&format!("name: {title}\n---\n# {title}\n\n## Current\n"));
    out
}

fn display_title(subject: &str) -> String {
    let s = subject.trim();
    let mut chars = s.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => first.to_uppercase().chain(chars).collect(),
        Some(_) => s.to_owned(),
        None => "Untitled".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fact_key_ignores_case_spacing_punctuation_and_task_markup() {
        assert_eq!(
            fact_key("Dana Kim is my thesis advisor."),
            fact_key("dana kim is my   thesis advisor")
        );
        assert_eq!(
            fact_key("[x] Submit the grant report (done 2026-12-12)"),
            fact_key("[ ] Submit the grant report (due 2026-12-20)")
        );
    }

    #[test]
    fn routing_hints_ignore_invalid_paths() {
        let hints = parse_routing_hints(
            "## Routing hints\n- work/kitchen: tiles\n- projects/x: y\n- ../etc: z\n- tasks/a/b: c\n",
        );
        assert_eq!(
            hints,
            vec![("work/kitchen.md".to_owned(), vec!["tiles".to_owned()])]
        );
    }

    #[test]
    fn task_formatting_and_parsing() {
        assert_eq!(
            format_task_text(
                "Submit report",
                Some("2026-12-20"),
                TaskState::Open,
                "2026-12-12"
            ),
            "[ ] Submit report (due 2026-12-20)"
        );
        assert_eq!(
            format_task_text(
                "[ ] Submit report (due 2026-12-20)",
                None,
                TaskState::Done,
                "2026-12-12"
            ),
            "[x] Submit report (done 2026-12-12)"
        );
        assert_eq!(
            parse_task_bullet("[ ] Submit report (due 2026-12-20)"),
            Some((TaskState::Open, Some("2026-12-20".to_owned())))
        );
        assert_eq!(parse_task_bullet("Plain fact"), None);
    }

    #[test]
    fn name_phrases_find_people_and_organizations() {
        assert_eq!(
            name_phrases("Can you set up a meeting with Dana Kim about the grant report?"),
            vec!["Dana Kim".to_owned()]
        );
        assert_eq!(
            name_phrases("Ask Hanbit University and Acme about the invoice. Thanks"),
            vec!["Hanbit University".to_owned(), "Acme".to_owned()]
        );
        assert_eq!(
            name_phrases("김민수 교수님께 메일 보내줘"),
            vec!["김민수".to_owned()]
        );
        assert!(name_phrases("Please run the tests. Then push it.").is_empty());
        assert!(name_phrases("I think CI is red").is_empty());
    }
}
