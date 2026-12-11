//! Page families: the semantic page `<dir>/<stem>.md` may continue in part pages
//! `<dir>/<stem>/part-<n>.md` (n >= 2) once its `## Current` outgrows the page budget, and keeps
//! older `## History` entries in `<dir>/<stem>/history.md`. Members are ordinary synced pages with
//! their parent's kind and sync flag, so listing, search, snapshots, sync, forget and revert see
//! them. `threads/` pages never get members, so thread-scoped memory stays one `threads/<id>.md`.

use std::fs;
use std::path::Path;

use crate::MemoryError;
use crate::paths::{resolve_no_symlinks, validate_slug};

/// Page folders whose pages may have family members (every scoped folder except `threads`).
pub const FAMILY_PAGE_DIRS: &[&str] = &[
    "projects",
    "machines",
    "companies",
    "concepts",
    "agent",
    "people",
    "sites",
    "entities",
    "work",
    "playbooks",
    "tasks",
];

/// Highest part number accepted in a path (keeps family scans bounded).
pub const MAX_PART_NUMBER: u32 = 999;

/// File name of a family's history page.
pub const HISTORY_PAGE_FILE: &str = "history.md";

/// Which member of a family a path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FamilyMember {
    /// `part-<n>.md`
    Part(u32),
    /// `history.md`
    History,
}

/// Parsed family member path `<dir>/<stem>/<member>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberPath<'a> {
    pub dir: &'a str,
    pub stem: &'a str,
    pub member: FamilyMember,
}

/// Parses `part-<n>.md` (n in 2..=[MAX_PART_NUMBER], no leading zero) or `history.md`.
pub fn parse_member_file(file: &str) -> Option<FamilyMember> {
    if file == HISTORY_PAGE_FILE {
        return Some(FamilyMember::History);
    }
    let digits = file.strip_suffix(".md")?.strip_prefix("part-")?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = digits.parse().ok()?;
    (2..=MAX_PART_NUMBER)
        .contains(&n)
        .then_some(FamilyMember::Part(n))
}

/// Parses `<dir>/<stem>/<member>` for a family-capable `dir` whose stem is a valid slug.
pub fn parse_member_path(path: &str) -> Option<MemberPath<'_>> {
    let mut it = path.split('/');
    let (dir, stem, file) = (it.next()?, it.next()?, it.next()?);
    if it.next().is_some() || !FAMILY_PAGE_DIRS.contains(&dir) || validate_slug(stem, path).is_err()
    {
        return None;
    }
    Some(MemberPath {
        dir,
        stem,
        member: parse_member_file(file)?,
    })
}

/// The main page a path belongs to: `concepts/x/part-3.md` and `concepts/x/history.md` ->
/// `concepts/x.md`; any other path is its own root.
pub fn page_family_root(path: &str) -> String {
    match parse_member_path(path) {
        Some(p) => format!("{}/{}.md", p.dir, p.stem),
        None => path.to_owned(),
    }
}

/// True when both paths belong to the same page family.
pub fn same_page_family(a: &str, b: &str) -> bool {
    a == b || page_family_root(a) == page_family_root(b)
}

/// Path of `member` in the family of `main` (`concepts/x.md`). `None` when `main` is not a
/// family-capable page.
pub fn member_page_path(main: &str, member: FamilyMember) -> Option<String> {
    let (dir, file) = main.split_once('/')?;
    let stem = file.strip_suffix(".md")?;
    if !FAMILY_PAGE_DIRS.contains(&dir) || stem.contains('/') || validate_slug(stem, main).is_err()
    {
        return None;
    }
    match member {
        FamilyMember::History => Some(format!("{dir}/{stem}/{HISTORY_PAGE_FILE}")),
        FamilyMember::Part(n) if (2..=MAX_PART_NUMBER).contains(&n) => {
            Some(format!("{dir}/{stem}/part-{n}.md"))
        }
        FamilyMember::Part(_) => None,
    }
}

fn collect_members_in(
    root: &Path,
    stem_dir: &str,
    out: &mut Vec<(FamilyMember, String)>,
) -> Result<(), MemoryError> {
    let abs = resolve_no_symlinks(root, Path::new(stem_dir))?;
    if !abs.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(&abs)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let rel = format!("{stem_dir}/{name}");
        if let Some(m) = parse_member_path(&rel) {
            out.push((m.member, rel));
        }
    }
    Ok(())
}

/// Lists every family member file under one page folder (`<dir>/<stem>/part-<n>.md` and
/// `<dir>/<stem>/history.md`), sorted by stem then member. Dot-prefixed entries, symlinks and
/// other files are skipped.
pub fn list_member_pages(root: &Path, dir: &str) -> Result<Vec<String>, MemoryError> {
    if !FAMILY_PAGE_DIRS.contains(&dir) {
        return Ok(Vec::new());
    }
    let abs = resolve_no_symlinks(root, Path::new(dir))?;
    if !abs.is_dir() {
        return Ok(Vec::new());
    }
    let mut stems = Vec::new();
    for stem_entry in fs::read_dir(&abs)? {
        let stem_entry = stem_entry?;
        if !stem_entry.file_type()?.is_dir() {
            continue;
        }
        if let Some(stem) = stem_entry.file_name().to_str()
            && !stem.starts_with('.')
        {
            stems.push(stem.to_owned());
        }
    }
    stems.sort();
    let mut out = Vec::new();
    for stem in stems {
        let mut members = Vec::new();
        collect_members_in(root, &format!("{dir}/{stem}"), &mut members)?;
        members.sort();
        out.extend(members.into_iter().map(|(_, rel)| rel));
    }
    Ok(out)
}

/// Lists the existing members of `main`'s family: every part number (gaps included) in order,
/// then the history page.
pub fn list_family_members(
    root: &Path,
    main: &str,
) -> Result<Vec<(FamilyMember, String)>, MemoryError> {
    let Some(history) = member_page_path(main, FamilyMember::History) else {
        return Ok(Vec::new());
    };
    let Some(stem_dir) = history.strip_suffix(&format!("/{HISTORY_PAGE_FILE}")) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    collect_members_in(root, stem_dir, &mut out)?;
    out.sort();
    Ok(out)
}

/// Bot-private taxonomy pages `bots/<botId>/<entities|work|playbooks|tasks>/<slug>.md`, sorted. Entries
/// that are not regular markdown pages with a valid slug (or are symlinks) are skipped.
pub fn list_bot_taxonomy_pages(root: &Path, bot_id: &str) -> Result<Vec<String>, MemoryError> {
    let mut out = Vec::new();
    for dir in crate::paths::TAXONOMY_DIRS {
        let rel = Path::new("bots").join(bot_id).join(dir);
        let Ok(abs) = resolve_no_symlinks(root, &rel) else {
            continue;
        };
        if !abs.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&abs)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let logical = format!("bots/{bot_id}/{dir}/{name}");
            if !name.starts_with('.') && crate::paths::classify_path(&logical).is_ok() {
                out.push(logical);
            }
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_paths_parse_and_build() {
        let p = parse_member_path("concepts/workflow/part-2.md").unwrap();
        assert_eq!(
            (p.dir, p.stem, p.member),
            ("concepts", "workflow", FamilyMember::Part(2))
        );
        assert_eq!(
            parse_member_path("sites/github.com/history.md")
                .unwrap()
                .member,
            FamilyMember::History
        );
        assert_eq!(
            page_family_root("concepts/workflow/part-12.md"),
            "concepts/workflow.md"
        );
        assert_eq!(
            page_family_root("concepts/workflow/history.md"),
            "concepts/workflow.md"
        );
        assert_eq!(
            page_family_root("concepts/workflow.md"),
            "concepts/workflow.md"
        );
        assert!(same_page_family("projects/p/part-2.md", "projects/p.md"));
        assert!(!same_page_family("projects/p/part-2.md", "projects/q.md"));
        assert_eq!(
            member_page_path("projects/a-b.md", FamilyMember::Part(3)).as_deref(),
            Some("projects/a-b/part-3.md")
        );
        for bad in [
            "threads/thr_a/part-2.md",
            "threads/thr_a/history.md",
            "concepts/x/part-1.md",
            "concepts/x/part-02.md",
            "concepts/x/part-1000.md",
            "concepts/x/notes.md",
            "concepts/.x/part-2.md",
            "concepts/x/y/part-2.md",
            "bots/b/part-2.md",
        ] {
            assert!(parse_member_path(bad).is_none(), "{bad}");
        }
        assert!(member_page_path("threads/thr_a.md", FamilyMember::Part(2)).is_none());
        assert!(member_page_path("MEMORY.md", FamilyMember::History).is_none());
    }

    #[test]
    fn family_listing_includes_gaps_and_history() {
        let dir = tempfile::TempDir::new().unwrap();
        let fam = dir.path().join("concepts/x");
        fs::create_dir_all(&fam).unwrap();
        for f in [
            "part-2.md",
            "part-5.md",
            "history.md",
            "notes.md",
            ".part-3.md",
        ] {
            fs::write(fam.join(f), "x").unwrap();
        }
        let members = list_family_members(dir.path(), "concepts/x.md").unwrap();
        assert_eq!(
            members.iter().map(|(_, p)| p.as_str()).collect::<Vec<_>>(),
            [
                "concepts/x/part-2.md",
                "concepts/x/part-5.md",
                "concepts/x/history.md"
            ]
        );
        assert_eq!(
            list_member_pages(dir.path(), "concepts").unwrap(),
            [
                "concepts/x/part-2.md",
                "concepts/x/part-5.md",
                "concepts/x/history.md"
            ]
        );
    }
}
