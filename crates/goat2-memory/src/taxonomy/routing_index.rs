use std::fs;
use std::path::Path;

use crate::MemoryError;
use crate::io::{parse_frontmatter, safe_read_to_string};
use crate::paths::{TAXONOMY_DIRS, resolve_no_symlinks};

use super::TaxonomyCategory;
use super::text::{
    Normalized, entity_mention_is_primary, nfc_lower, scrub_incidental_code_and_paths,
};

/// Pages read per taxonomy folder when building a [TaxonomyIndex] (bounds the cost of a remember).
const INDEX_MAX_PAGES_PER_DIR: usize = 2_000;

#[derive(Debug, Clone)]
pub(super) struct IndexEntry {
    pub(super) path: String,
    pub(super) category: TaxonomyCategory,
    names: Vec<String>,
    pub(super) entity_kind: Option<String>,
    pub(super) title: String,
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

    pub(super) fn best_match(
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

    pub(super) fn page_named(
        &self,
        category: TaxonomyCategory,
        subject: &str,
    ) -> Option<&IndexEntry> {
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
pub(super) fn parse_routing_hints(md: &str) -> Vec<(String, Vec<String>)> {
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
