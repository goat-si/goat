//! Page families for dream consolidation. A semantic page `<dir>/<stem>.md` is consolidated
//! together with its part pages (`<stem>/part-<n>.md`) and history page (`<stem>/history.md`):
//!
//! 1. [PageFamily::merged_base] folds the members into one virtual page (part claims into
//!    `## Current`, older history first into `## History`, duplicates left by an interrupted
//!    commit dropped), so supersession and the claim-level gate see the whole family.
//! 2. `consolidate_topic_page` and `validate_claim_level_diff_gate` run unchanged on that page.
//! 3. [PageFamily::split] lays the result back out: claims stay in the file that held them, new
//!    claims fill the main page up to [PAGE_CURRENT_BUDGET_CHARS] and then the last part (or a new
//!    one); the main page keeps the latest [MAIN_HISTORY_ENTRIES] history entries and older ones
//!    move to the history page. A self-check refuses any layout that drops a line.
//!
//! Each output carries a write order in which every file receiving lines is written before the
//! file losing them, so any prefix of the writes leaves duplicates at worst (healed by step 1 on
//! the next run) and never loses a line.

use std::collections::{BTreeMap, BTreeSet};

use goat2_memory::MemoryError;
use goat2_memory::forget::ForgetTombstone;
use goat2_memory::parts::{FamilyMember, list_family_members, member_page_path, same_page_family};

use super::{
    CurrentItem, ParsedTopicSections, is_bullet_line, parse_topic_sections, render_current_item,
    render_topic_page,
};
use crate::memory::service::MemoryService;

/// Character budget of one page's `## Current` section.
pub(super) const PAGE_CURRENT_BUDGET_CHARS: usize = 6_000;
/// History entries kept on the main page; older ones live on the history page.
pub(super) const MAIN_HISTORY_ENTRIES: usize = 10;
/// Bytes of entries the history page takes (below the 64 KiB page cap). Once full, older entries
/// stay on the main page instead of failing every later write of the family.
pub(super) const HISTORY_PAGE_BUDGET_BYTES: usize = 48 * 1024;

const CONTINUED_IN: &str = "Continued in: [part ";
const CONTINUED_FROM: &str = "Continued from: [";

/// One file of a family as read before consolidation.
#[derive(Debug, Clone)]
pub(super) struct FamilyFile {
    pub path: String,
    /// `None` for the main page.
    pub member: Option<FamilyMember>,
    pub content: String,
    pub revision: Option<String>,
}

/// A file the split wants written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FamilyOutput {
    pub path: String,
    pub base_content: String,
    pub base_revision: Option<String>,
    pub new_content: String,
    /// Write order inside the family (lower first).
    pub order: u32,
}

#[derive(Debug, Default)]
struct MemberBody {
    current: Vec<String>,
    history: Vec<String>,
}

/// A main page and its existing members.
#[derive(Debug, Clone)]
pub(super) struct PageFamily {
    pub main: String,
    project_name: Option<String>,
    /// Main page first, then parts by number, then the history page.
    pub files: Vec<FamilyFile>,
    /// False when the main page cannot have members or a member holds anything besides
    /// generated structure, claims and history (a hand-written section): the family is then
    /// consolidated as a single page, exactly as before families existed.
    pub mergeable: bool,
}

fn strip_frontmatter(content: &str) -> &str {
    let mut offset = 0;
    let mut lines = content.split_inclusive('\n');
    match lines.next() {
        Some(first) if first.trim() == "---" => offset += first.len(),
        _ => return content,
    }
    for line in lines {
        offset += line.len();
        if matches!(line.trim(), "---" | "...") {
            return &content[offset..];
        }
    }
    content
}

fn frontmatter_value(lines: &[String], key: &str) -> Option<String> {
    lines.iter().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key)
            .then(|| v.trim().trim_matches('"').trim_matches('\'').to_owned())
            .filter(|v| !v.is_empty())
    })
}

fn is_h2(trimmed: &str) -> bool {
    trimmed.starts_with("## ") && !trimmed.starts_with("###")
}

/// Parses a part or history page; `None` when it holds anything else.
fn parse_member_body(content: &str) -> Option<MemberBody> {
    #[derive(PartialEq)]
    enum Sec {
        Pre,
        Current,
        History,
    }
    let mut body = MemberBody::default();
    let mut sec = Sec::Pre;
    for line in strip_frontmatter(content).lines() {
        let t = line.trim();
        if is_h2(t) {
            sec = match t {
                "## Current" => Sec::Current,
                "## History" => Sec::History,
                _ => return None,
            };
            continue;
        }
        match sec {
            Sec::Pre if t.is_empty() || t.starts_with(CONTINUED_FROM) => {}
            Sec::Pre => return None,
            Sec::Current if t.starts_with("###") => return None,
            Sec::Current if !t.is_empty() => body.current.push(line.to_owned()),
            Sec::History if !t.is_empty() => body.history.push(line.to_owned()),
            _ => {}
        }
    }
    Some(body)
}

/// Groups history lines into entries: a `<!-- -->` comment starts one, a bullet not right after
/// a comment starts one, any other line continues the open entry.
fn history_entries(lines: &[String]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut after_comment = false;
    for line in lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let is_comment = t.starts_with("<!--") && t.ends_with("-->");
        let starts = is_comment || (is_bullet_line(line) && !after_comment) || out.is_empty();
        if starts {
            out.push(vec![line.clone()]);
        } else if let Some(last) = out.last_mut() {
            last.push(line.clone());
        }
        after_comment = is_comment;
    }
    out
}

fn entry_key(entry: &[String]) -> String {
    entry
        .iter()
        .map(|l| l.trim())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Splits `## Current` lines into blocks; a claim block (an optional `<!-- -->` comment plus its
/// bullet) carries its exact key (trimmed lines), any other line is a block without a key.
fn current_blocks(lines: &[String]) -> Vec<(&[String], Option<String>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        let is_comment = t.starts_with("<!--") && t.ends_with("-->");
        let block = if is_comment && lines.get(i + 1).is_some_and(|n| is_bullet_line(n)) {
            &lines[i..i + 2]
        } else {
            &lines[i..i + 1]
        };
        i += block.len();
        let is_claim = block.last().is_some_and(|l| is_bullet_line(l));
        out.push((block, is_claim.then(|| entry_key(block))));
    }
    out
}

/// Exact key of a parsed `## Current` claim (its comment and bullet lines, trimmed).
fn item_key(item: &CurrentItem, today: &str) -> String {
    let mut s = String::new();
    render_current_item(&mut s, item, today);
    let lines: Vec<String> = s.lines().map(str::to_owned).collect();
    entry_key(&lines)
}

/// Exact keys of a page's `## Current` claims.
fn page_claim_keys(content: &str) -> BTreeSet<String> {
    parse_topic_sections(content)
        .current_items
        .iter()
        .filter(|i| matches!(i, CurrentItem::Claim(_)))
        .map(|i| item_key(i, ""))
        .collect()
}

/// Appends `lines` (part `## Current` lines) to `out`, dropping only exact copies of a claim
/// already seen (same comment and same bullet): the duplicates an interrupted family commit
/// leaves. Claims that merely read alike keep their own metadata.
fn push_dedup_current(lines: &[String], seen: &mut BTreeSet<String>, out: &mut Vec<String>) {
    for (block, key) in current_blocks(lines) {
        if let Some(k) = key
            && !seen.insert(k)
        {
            continue;
        }
        out.extend(block.iter().cloned());
    }
}

fn section_end(lines: &[String], heading: usize) -> usize {
    lines
        .iter()
        .enumerate()
        .skip(heading + 1)
        .find(|(_, l)| is_h2(l.trim()))
        .map_or(lines.len(), |(i, _)| i)
}

impl PageFamily {
    /// Builds a family from files read by the caller (main first).
    pub(super) fn from_files(main: &str, files: Vec<FamilyFile>) -> Self {
        let capable = member_page_path(main, FamilyMember::History).is_some();
        let members_ok = files
            .iter()
            .filter(|f| f.member.is_some())
            .all(|f| parse_member_body(&f.content).is_some());
        let parts_have_current = files.iter().any(|f| {
            matches!(f.member, Some(FamilyMember::Part(_)))
                && parse_member_body(&f.content).is_some_and(|b| !b.current.is_empty())
        });
        let main_has_current = files
            .first()
            .is_some_and(|f| f.content.lines().any(|l| l.trim() == "## Current"));
        // A first split writes parts before the main page, so parts must not hold history that
        // the split would move to an earlier-written file.
        let parts_have_history = files.iter().any(|f| {
            matches!(f.member, Some(FamilyMember::Part(_)))
                && parse_member_body(&f.content).is_some_and(|b| !b.history.is_empty())
        });
        let mergeable = capable
            && members_ok
            && (!parts_have_current || main_has_current || files[0].content.is_empty())
            && (parts_have_current || !parts_have_history);
        Self {
            main: main.to_owned(),
            project_name: None,
            files,
            mergeable,
        }
    }

    /// Reads `main` and every existing member.
    pub(super) async fn load(service: &MemoryService, main: &str) -> Result<Self, MemoryError> {
        let mut files = Vec::new();
        let mut paths = vec![(None, main.to_owned())];
        paths.extend(
            list_family_members(service.memory_root(), main)?
                .into_iter()
                .map(|(m, p)| (Some(m), p)),
        );
        for (member, path) in paths {
            let (content, revision) = match service.read_file(path.clone(), false).await {
                Ok(doc) => (doc.content, Some(doc.revision)),
                Err(MemoryError::NotFound { .. }) => (String::new(), None),
                Err(e) => return Err(e),
            };
            if member.is_some() && revision.is_none() {
                continue;
            }
            files.push(FamilyFile {
                path,
                member,
                content,
                revision,
            });
        }
        let mut family = Self::from_files(main, files);
        if main.starts_with("projects/") {
            family.project_name = service.project_page_name(main).or_else(|| {
                goat2_memory::io::parse_frontmatter(&family.main_file().content)
                    .fields
                    .remove("projectname")
            });
        }
        Ok(family)
    }

    fn main_file(&self) -> &FamilyFile {
        &self.files[0]
    }

    pub(super) fn has_members(&self) -> bool {
        self.files.len() > 1
    }

    /// Tombstones scoped to any family member, re-scoped to the main page (consolidation filters
    /// candidate bullets against the main path).
    pub(super) fn family_tombstones(&self, tombstones: &[ForgetTombstone]) -> Vec<ForgetTombstone> {
        tombstones
            .iter()
            .map(|t| {
                let mut t = t.clone();
                if !t.is_whole_path_tombstone()
                    && let Some(p) = t.path.as_deref()
                    && same_page_family(p, &self.main)
                {
                    t.path = Some(self.main.clone());
                }
                t
            })
            .collect()
    }

    /// The family as one page (see the module docs). A family without members (or one that is not
    /// mergeable) is the main page verbatim.
    pub(super) fn merged_base(&self) -> String {
        let main = &self.main_file().content;
        if !self.mergeable || !self.has_members() {
            return main.clone();
        }
        let mut lines: Vec<String> = main
            .lines()
            .filter(|l| !l.trim().starts_with(CONTINUED_IN))
            .map(str::to_owned)
            .collect();

        let mut part_current = Vec::new();
        let mut older_history: Vec<String> = Vec::new();
        let mut part_history: Vec<String> = Vec::new();
        let mut seen = page_claim_keys(main);
        for file in &self.files[1..] {
            let Some(body) = parse_member_body(&file.content) else {
                continue;
            };
            match file.member {
                Some(FamilyMember::History) => older_history.extend(body.history),
                _ => {
                    push_dedup_current(&body.current, &mut seen, &mut part_current);
                    part_history.extend(body.history);
                }
            }
        }

        if !part_current.is_empty() {
            if !lines.iter().any(|l| l.trim() == "## Current") {
                lines.push(String::new());
                lines.push("## Current".to_owned());
            }
            let cur = lines
                .iter()
                .position(|l| l.trim() == "## Current")
                .unwrap_or(0);
            let end = section_end(&lines, cur);
            let mut at = (cur + 1..end)
                .find(|&i| lines[i].trim().starts_with("###"))
                .unwrap_or(end);
            while at > cur + 1 && lines[at - 1].trim().is_empty() {
                at -= 1;
            }
            lines.splice(at..at, part_current);
        }

        let hist = lines.iter().position(|l| l.trim() == "## History");
        let main_history: Vec<String> = match hist {
            Some(h) => lines[h + 1..section_end(&lines, h)].to_vec(),
            None => Vec::new(),
        };
        let mut all = older_history;
        all.extend(part_history);
        all.extend(main_history);
        let mut keys = BTreeSet::new();
        let merged_history: Vec<String> = history_entries(&all)
            .into_iter()
            .filter(|e| keys.insert(entry_key(e)))
            .flatten()
            .collect();
        match hist {
            Some(h) => {
                let end = section_end(&lines, h);
                lines.splice(h + 1..end, merged_history);
            }
            None if !merged_history.is_empty() => {
                lines.push(String::new());
                lines.push("## History".to_owned());
                lines.extend(merged_history);
            }
            None => {}
        }
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }

    /// Lays `consolidated` (the result of consolidating [Self::merged_base]) back out over the
    /// family. Returns only files whose content changes; `Err` names a layout that would drop a
    /// line (the caller then skips the page).
    pub(super) fn split(
        &self,
        consolidated: &str,
        today: &str,
    ) -> Result<Vec<FamilyOutput>, String> {
        let mut outputs = self.split_content(consolidated, today)?;
        // A family is gated against the consolidated, pre-layout text. A single
        // page is gated against its output directly, so name it after that gate.
        if !self.has_members() && outputs.iter().all(|out| out.path == self.main) {
            return Ok(outputs);
        }
        for out in &mut outputs {
            goat2_memory::labels::name_project_page(
                &out.path,
                &mut out.new_content,
                self.project_name.as_deref(),
            );
        }
        Ok(outputs)
    }

    fn split_content(&self, consolidated: &str, today: &str) -> Result<Vec<FamilyOutput>, String> {
        let main_file = self.main_file();
        let single = |content: String| {
            Ok(if content == main_file.content {
                Vec::new()
            } else {
                vec![FamilyOutput {
                    path: self.main.clone(),
                    base_content: main_file.content.clone(),
                    base_revision: main_file.revision.clone(),
                    new_content: content,
                    order: 1,
                }]
            })
        };
        if !self.mergeable {
            return single(consolidated.to_owned());
        }
        let parsed = parse_topic_sections(consolidated);

        // Where each existing claim lives now.
        let mut origin: BTreeMap<String, u32> = BTreeMap::new();
        let mut parts_with_claims = false;
        for f in &self.files[1..] {
            if let (Some(FamilyMember::Part(n)), Some(body)) =
                (f.member, parse_member_body(&f.content))
            {
                for key in current_blocks(&body.current)
                    .into_iter()
                    .filter_map(|(_, k)| k)
                {
                    parts_with_claims = true;
                    origin.entry(key).or_insert(n);
                }
            }
        }
        let main_claims = page_claim_keys(&main_file.content);
        let first_split = !parts_with_claims;

        let rendered = |item: &CurrentItem| {
            let mut s = String::new();
            render_current_item(&mut s, item, today);
            s.chars().count()
        };
        // Assignment per current item: 0 = main, n >= 2 = part n.
        let mut assign: Vec<Option<u32>> = vec![None; parsed.current_items.len()];
        let mut main_chars = 0usize;
        let mut part_chars: BTreeMap<u32, usize> = BTreeMap::new();
        for f in &self.files[1..] {
            if let Some(FamilyMember::Part(n)) = f.member {
                part_chars.entry(n).or_insert(0);
            }
        }
        for (i, item) in parsed.current_items.iter().enumerate() {
            match item {
                CurrentItem::RawLine(_) => {
                    assign[i] = Some(0);
                    main_chars += rendered(item);
                }
                CurrentItem::Claim(_) if !first_split => {
                    let key = item_key(item, today);
                    if let Some(&n) = origin.get(&key) {
                        assign[i] = Some(n);
                        *part_chars.entry(n).or_insert(0) += rendered(item);
                    } else if main_claims.contains(&key) {
                        assign[i] = Some(0);
                        main_chars += rendered(item);
                    }
                }
                CurrentItem::Claim(_) => {}
            }
        }
        for (i, item) in parsed.current_items.iter().enumerate() {
            if assign[i].is_some() {
                continue;
            }
            let size = rendered(item);
            if main_chars + size <= PAGE_CURRENT_BUDGET_CHARS {
                assign[i] = Some(0);
                main_chars += size;
                continue;
            }
            let last = part_chars.keys().next_back().copied();
            let target = match last {
                Some(n) if part_chars[&n] + size <= PAGE_CURRENT_BUDGET_CHARS => n,
                Some(n) if n >= goat2_memory::parts::MAX_PART_NUMBER => n,
                Some(n) => n + 1,
                None => 2,
            };
            *part_chars.entry(target).or_insert(0) += size;
            assign[i] = Some(target);
        }

        // History: entries already on the history page stay there; the rest keeps its latest
        // MAIN_HISTORY_ENTRIES on the main page.
        let page_keys: BTreeSet<String> = self.files[1..]
            .iter()
            .filter(|f| f.member == Some(FamilyMember::History))
            .filter_map(|f| parse_member_body(&f.content))
            .flat_map(|b| history_entries(&b.history))
            .map(|e| entry_key(&e))
            .collect();
        let entries = history_entries(&parsed.history_lines);
        let candidates = entries
            .iter()
            .filter(|e| !page_keys.contains(&entry_key(e)))
            .count();
        let mut to_page = candidates.saturating_sub(MAIN_HISTORY_ENTRIES);
        let entry_bytes = |e: &Vec<String>| e.iter().map(|l| l.len() + 1).sum::<usize>();
        let mut page_bytes: usize = entries
            .iter()
            .filter(|e| page_keys.contains(&entry_key(e)))
            .map(entry_bytes)
            .sum();
        let mut main_history = Vec::new();
        let mut page_history = Vec::new();
        for e in entries {
            if page_keys.contains(&entry_key(&e)) {
                page_history.push(e);
            } else if to_page > 0 && page_bytes + entry_bytes(&e) <= HISTORY_PAGE_BUDGET_BYTES {
                to_page -= 1;
                page_bytes += entry_bytes(&e);
                page_history.push(e);
            } else {
                to_page = 0;
                main_history.push(e);
            }
        }

        let nothing_moves =
            !self.has_members() && assign.iter().all(|a| *a == Some(0)) && page_history.is_empty();
        if nothing_moves {
            return single(consolidated.to_owned());
        }

        let stem = self
            .main
            .rsplit('/')
            .next()
            .unwrap_or(&self.main)
            .trim_end_matches(".md")
            .to_owned();
        let title = frontmatter_value(&parsed.frontmatter, "title").unwrap_or_else(|| stem.clone());
        let kind = frontmatter_value(&parsed.frontmatter, "kind")
            .unwrap_or_else(|| self.main.split('/').next().unwrap_or("concept").to_owned());

        let mut part_items: BTreeMap<u32, Vec<&CurrentItem>> = BTreeMap::new();
        for n in part_chars.keys() {
            part_items.entry(*n).or_default();
        }
        let mut main_items: Vec<CurrentItem> = Vec::new();
        for (item, a) in parsed.current_items.iter().zip(&assign) {
            match a {
                Some(0) | None => main_items.push(item.clone()),
                Some(n) => part_items.entry(*n).or_default().push(item),
            }
        }
        let links: Vec<String> = part_items
            .iter()
            .filter(|(_, items)| !items.is_empty())
            .map(|(n, _)| format!("[part {n}]({stem}/part-{n}.md)"))
            .collect();
        if !links.is_empty() {
            main_items.push(CurrentItem::RawLine(String::new()));
            main_items.push(CurrentItem::RawLine(format!(
                "Continued in: {}",
                links.join(", ")
            )));
        }
        let main_parsed = ParsedTopicSections {
            frontmatter: parsed.frontmatter.clone(),
            preamble: parsed.preamble.clone(),
            current_items: main_items,
            current_claims: Vec::new(),
            extra_sections: parsed.extra_sections.clone(),
            history_lines: main_history.into_iter().flatten().collect(),
        };
        let main_new = render_topic_page(&self.main, &main_parsed, today);

        let existing = |member: FamilyMember| self.files.iter().find(|f| f.member == Some(member));
        let member_page = |member: FamilyMember, label: String, heading: &str, body: String| {
            let base = existing(member);
            let fm = base
                .map(|f| {
                    let c = &f.content;
                    c[..c.len() - strip_frontmatter(c).len()].to_owned()
                })
                .filter(|fm| !fm.is_empty())
                .unwrap_or_else(|| {
                    format!(
                        "---\nkind: {kind}\ntitle: {title} ({label})\nparent: {}\n---\n",
                        self.main
                    )
                });
            let title = self.project_name.as_ref().unwrap_or(&title);
            format!("{fm}\n{CONTINUED_FROM}{title}](../{stem}.md)\n\n{heading}\n{body}")
        };

        let mut outputs: Vec<(FamilyMember, String)> = Vec::new();
        for (n, items) in &part_items {
            let member = FamilyMember::Part(*n);
            if items.is_empty() && existing(member).is_none() {
                continue;
            }
            let mut body = String::new();
            for item in items {
                render_current_item(&mut body, item, today);
            }
            outputs.push((
                member,
                member_page(member, format!("part {n}"), "## Current", body),
            ));
        }
        if !page_history.is_empty() || existing(FamilyMember::History).is_some() {
            let mut body = String::new();
            for line in page_history.iter().flatten() {
                body.push_str(line);
                body.push('\n');
            }
            outputs.push((
                FamilyMember::History,
                member_page(
                    FamilyMember::History,
                    "history".to_owned(),
                    "## History",
                    body,
                ),
            ));
        }

        // Lossless self-check: every line of the consolidated page survives somewhere.
        let mut need: BTreeMap<&str, usize> = BTreeMap::new();
        for l in consolidated
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
        {
            *need.entry(l).or_insert(0) += 1;
        }
        let mut have: BTreeMap<String, usize> = BTreeMap::new();
        let untouched = self.files[1..]
            .iter()
            .filter(|f| !outputs.iter().any(|(m, _)| Some(*m) == f.member))
            .map(|f| f.content.as_str());
        for text in std::iter::once(main_new.as_str())
            .chain(outputs.iter().map(|(_, c)| c.as_str()))
            .chain(untouched)
        {
            for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                *have.entry(l.to_owned()).or_insert(0) += 1;
            }
        }
        for (line, n) in need {
            if have.get(line).copied().unwrap_or(0) < n {
                return Err(format!("family split would drop line: {line}"));
            }
        }

        let (part_order, main_order) = if first_split { (1, 2) } else { (2, 1) };
        let mut result = Vec::new();
        if main_new != main_file.content {
            result.push(FamilyOutput {
                path: self.main.clone(),
                base_content: main_file.content.clone(),
                base_revision: main_file.revision.clone(),
                new_content: main_new,
                order: main_order,
            });
        }
        for (member, content) in outputs {
            let base = existing(member);
            if base.is_some_and(|f| f.content == content) {
                continue;
            }
            let Some(path) = base
                .map(|f| f.path.clone())
                .or_else(|| member_page_path(&self.main, member))
            else {
                return Err(format!("{} cannot have family members", self.main));
            };
            result.push(FamilyOutput {
                path,
                base_content: base.map(|f| f.content.clone()).unwrap_or_default(),
                base_revision: base.and_then(|f| f.revision.clone()),
                new_content: content,
                order: if member == FamilyMember::History {
                    0
                } else {
                    part_order
                },
            });
        }
        result.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.path.cmp(&b.path)));
        Ok(result)
    }
}
