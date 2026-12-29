//! Memory v3 taxonomy (docs/design/memory-v3-personal-assistant.md §2-§4): the deterministic
//! classifier shared by `memory.remember` and dreaming, the routing index built from
//! `TAXONOMY.md` hints and existing taxonomy pages, task formatting and archiving, and the
//! skeleton of a new taxonomy page.
//!
//! The classifier only routes when it can name a real subject; anything else returns `None`
//! and the caller keeps its pre-v3 target (`MEMORY.md` or a concept page).

mod detectors;
mod entities;
mod routing_index;
mod tasks;
mod text;

use crate::paths::sanitize_label_slug;

use self::detectors::{is_task, playbook_subject};
use self::entities::{english_entity, korean_entity, work_subject};
use self::routing_index::IndexEntry;
use self::text::{Normalized, nfc_lower};

pub use self::entities::name_phrases;
pub use self::routing_index::TaxonomyIndex;
pub use self::tasks::{
    TaskState, archive_resolved_tasks, fact_key, find_block_by_key, format_task_text,
    parse_task_bullet, strip_task_markup,
};
pub use self::text::{first_iso_date, text_mentions};

/// Default task ledger page.
pub const DEFAULT_TASKS_PAGE: &str = "tasks/open.md";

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

/// Strips a leading `bots/<botId>/` from a taxonomy page path.
pub fn strip_bot_prefix(path: &str) -> &str {
    if let Some(rest) = path.strip_prefix("bots/")
        && let Some((_, tail)) = rest.split_once('/')
    {
        return tail;
    }
    path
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
    use super::routing_index::parse_routing_hints;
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
