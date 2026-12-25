//! P5-09: a worktree's build output, which a build makes again: the top-level `target/` and
//! `node_modules/` and the project's `buildOutputs` (goat.json). A folder counts only while it
//! is a real folder (never a link), git ignores it and git tracks nothing inside it, so removing it
//! can never take a committed or unignored file. The inventory row shows the folders, their size and
//! how many `.dSYM` debug-info bundles `target/` holds (AGENTS.md: dev builds make none); Storage
//! offers to remove them (`clean_worktree_build_artifacts`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures_util::{StreamExt, stream};
use goat2_contracts::{
    ArtifactFolder, InventoryNote, SafeInteger, WorktreeBuildArtifacts,
    WorktreeBuildArtifactsCleanup,
};

use super::disk_usage::{self, Limits};
use super::git::{Git, GitOptions};
use super::inventory_core::{InventoryContext, InventoryError, scan_one};

/// Build-output folders every project has a name for.
pub const BUILTIN_FOLDERS: [&str; 2] = ["target", "node_modules"];
const MAX_FOLDERS: usize = 40;
const MAX_NOTES: usize = 50;
/// Counting `.dSYM` bundles stops here.
pub const DSYM_CAP: u32 = 10_000;
const DSYM_MAX_ENTRIES: u64 = 200_000;

/// What one worktree holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub folders: Vec<String>,
    /// None: not measured within the bound.
    pub bytes: Option<u64>,
    pub dsym_count: u32,
}

impl Found {
    pub fn to_contract(&self) -> WorktreeBuildArtifacts {
        WorktreeBuildArtifacts {
            folders: self
                .folders
                .iter()
                .map(|f| ArtifactFolder(f.clone()))
                .collect(),
            bytes: self.bytes.map(SafeInteger),
            dsym_count: self.dsym_count,
        }
    }
}

/// Why `clean` removed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NotAWorktree(String),
    MainCheckout,
    ProjectFolder,
    Busy,
    InUse(String),
}

impl Refusal {
    /// The command error's code, reason and message.
    pub fn wire(self) -> (goat2_contracts::AgentSurfaceErrorCode, &'static str, String) {
        use goat2_contracts::AgentSurfaceErrorCode as Code;
        match self {
            Self::NotAWorktree(m) => (Code::NotFound, "not_a_worktree", m),
            Self::MainCheckout => (
                Code::FailedPrecondition,
                "main_checkout",
                "The main checkout keeps its build output.".into(),
            ),
            Self::ProjectFolder => (
                Code::FailedPrecondition,
                "project_folder",
                "This folder holds a project; its build output is kept.".into(),
            ),
            Self::Busy => (
                Code::Conflict,
                "busy",
                "A thread is using this worktree.".into(),
            ),
            Self::InUse(m) => (
                Code::Conflict,
                "in_use",
                format!("This worktree is in use: {m}."),
            ),
        }
    }
}

/// Folders that exist as real folders: the built-in names, then the configured outputs, each once
/// and none inside another one already listed.
fn present(worktree: &Path, repository: &Path) -> Vec<String> {
    let configured = super::symlinks::load_effective_build_outputs(repository, worktree).paths;
    let mut out: Vec<String> = Vec::new();
    for folder in BUILTIN_FOLDERS
        .iter()
        .map(|s| (*s).to_owned())
        .chain(configured)
    {
        if out.len() >= MAX_FOLDERS {
            break;
        }
        let nested = out
            .iter()
            .any(|o| folder == *o || folder.starts_with(&format!("{o}/")));
        let real_dir = std::fs::symlink_metadata(worktree.join(&folder))
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
        if !nested && real_dir {
            out.retain(|o| !o.starts_with(&format!("{folder}/")));
            out.push(folder);
        }
    }
    out
}

/// Splits `folders` into the ones git ignores and tracks nothing in, and notes for the rest.
/// Any git failure keeps every folder (fail closed).
pub async fn eligible(
    git: &Git,
    worktree: &Path,
    folders: &[String],
) -> (Vec<String>, Vec<String>) {
    if folders.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let opts = || GitOptions {
        allow_non_zero_exit: true,
        ..Default::default()
    };
    let mut args = vec!["ls-files".to_owned(), "-z".to_owned(), "--".to_owned()];
    args.extend(folders.iter().cloned());
    let tracked = match git
        .run("worktree.buildArtifacts", worktree, &args, opts())
        .await
    {
        Ok(out)
            if out.success()
                && super::git::complete("worktree.buildArtifacts", worktree, &out).is_ok() =>
        {
            out.stdout
        }
        _ => {
            let notes = folders
                .iter()
                .map(|f| format!("{f}: git could not list its files"))
                .collect();
            return (Vec::new(), notes);
        }
    };
    // NUL-separated both ways: in lines git quotes a name that is not ASCII.
    let args = ["check-ignore", "-z", "--stdin"];
    let names: String = folders.iter().map(|f| format!("{f}/\0")).collect();
    let asked = GitOptions {
        stdin: Some(names),
        ..opts()
    };
    // check-ignore exits 0 when some path is ignored, 1 when none is, 128 on an error.
    let ignored = match git
        .run("worktree.buildArtifacts", worktree, &args, asked)
        .await
    {
        Ok(out) if out.exit_code == Some(0) || out.exit_code == Some(1) => out.stdout,
        _ => {
            let notes = folders
                .iter()
                .map(|f| format!("{f}: git could not say whether it is ignored"))
                .collect();
            return (Vec::new(), notes);
        }
    };
    let ignored: Vec<&str> = ignored
        .split('\0')
        .map(|l| l.trim_end_matches('/'))
        .collect();
    let mut ok = Vec::new();
    let mut notes = Vec::new();
    for folder in folders {
        let prefix = format!("{folder}/");
        if tracked
            .split('\0')
            .any(|p| p == folder || p.starts_with(&prefix))
        {
            notes.push(format!("{folder}: git tracks files in it"));
        } else if !ignored.contains(&folder.as_str()) {
            notes.push(format!("{folder}: git does not ignore it"));
        } else {
            ok.push(folder.clone());
        }
    }
    (ok, notes)
}

/// `.dSYM` bundles in `<worktree>/target` up to four levels down (`target/<profile>/deps/x.dSYM`,
/// `target/<triple>/<profile>/deps/x.dSYM`), never through a link; stops at [DSYM_CAP]. `None`
/// when `deadline` passed first.
pub fn count_dsyms(worktree: &Path, deadline: Option<Instant>) -> Option<u32> {
    let root = worktree.join("target");
    let mut count: u32 = 0;
    let mut seen: u64 = 0;
    let mut stack = vec![(root, 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > DSYM_MAX_ENTRIES || count >= DSYM_CAP {
                return Some(count);
            }
            if seen.is_multiple_of(512) && deadline.is_some_and(|d| Instant::now() >= d) {
                return None;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() || kind.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".dSYM") {
                count += 1;
            } else if depth < 3
                && !matches!(name.as_ref(), "incremental" | ".fingerprint" | "build")
            {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    Some(count)
}

/// Bytes of `folders` in `worktree`; None when one was not measured within `limits`. A size
/// measured in the last ten minutes is reused, and a folder whose walk gave no answer then is not
/// walked again (P0-1: every inventory used to walk `node_modules` and `target` from zero).
fn measure_folders(worktree: &Path, folders: &[String], limits: &Limits) -> Option<u64> {
    let mut total: u64 = 0;
    for folder in folders {
        let path = worktree.join(folder);
        let usage = match disk_usage::cached(&path) {
            Some(usage) => usage,
            None => {
                disk_usage::measure_and_remember(&path, limits, "inventory.buildArtifacts").ok()?
            }
        };
        total = total.saturating_add(usage.bytes);
    }
    Some(total)
}

/// The build output of each `(worktree, repository)` an inventory lists, all within `budget`:
/// git checks run eight at a time, then sizes and `.dSYM` counts one worktree after another. A
/// worktree not reached in time has no entry (its row leaves `buildArtifacts` out); one whose size
/// was not measured in time has null bytes.
pub async fn scan_many(
    git: &Git,
    items: Vec<(PathBuf, PathBuf)>,
    budget: Duration,
) -> HashMap<PathBuf, Found> {
    let deadline = Instant::now() + budget;
    let checks = stream::iter(items)
        .map(|(worktree, repository)| async move {
            let present = present(&worktree, &repository);
            let (ok, _) = eligible(git, &worktree, &present).await;
            (worktree, ok)
        })
        .buffer_unordered(8)
        .take_until(tokio::time::sleep_until(deadline.into()))
        .collect::<Vec<_>>();
    let checked = checks.await;
    tokio::task::spawn_blocking(move || {
        let mut out = HashMap::new();
        for (worktree, folders) in checked {
            if Instant::now() >= deadline {
                break;
            }
            let Some(dsym_count) = count_dsyms(&worktree, Some(deadline)) else {
                break;
            };
            let limits = Limits {
                max_entries: 1_000_000,
                deadline: Some(deadline),
            };
            let bytes = measure_folders(&worktree, &folders, &limits);
            out.insert(
                worktree,
                Found {
                    folders,
                    bytes,
                    dsym_count,
                },
            );
        }
        out
    })
    .await
    .unwrap_or_default()
}

/// Whether `root` holds a git repository or worktree of its own (an entry named `.git` at any
/// depth): the outer repository's `ls-files` cannot see what that one tracks. `None` when the
/// walk could not finish within `limits` (callers keep the folder). Never follows a link.
fn holds_git(root: &Path, limits: &Limits) -> Option<bool> {
    let mut seen: u64 = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).ok()? {
            let entry = entry.ok()?;
            seen += 1;
            if seen > limits.max_entries
                || (seen.is_multiple_of(512)
                    && limits.deadline.is_some_and(|d| Instant::now() >= d))
            {
                return None;
            }
            if entry.file_name() == ".git" {
                return Some(true);
            }
            let kind = entry.file_type().ok()?;
            if kind.is_dir() && !kind.is_symlink() && !is_link_like(&entry.path()) {
                stack.push(entry.path());
            }
        }
    }
    Some(false)
}

/// A Windows junction or mount point (std may report one as a plain folder); never on Unix.
#[cfg(windows)]
fn is_link_like(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(path).map_or(true, |m| m.file_attributes() & 0x400 != 0)
}

#[cfg(not(windows))]
fn is_link_like(_path: &Path) -> bool {
    false
}

/// `<worktree>/<folder>` is still a real folder reached through real folders only (no link or
/// junction at any step) and resolves to the same place inside the worktree. Checked right before
/// each removal, so a component swapped for a link since the git checks is not followed.
fn still_inside(canonical_worktree: &Path, folder: &str) -> bool {
    let mut path = canonical_worktree.to_path_buf();
    for part in folder.split('/') {
        path.push(part);
        let real_dir = std::fs::symlink_metadata(&path)
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
        if !real_dir || is_link_like(&path) {
            return false;
        }
    }
    std::fs::canonicalize(&path).is_ok_and(|real| real == path)
}

/// `clean_worktree_build_artifacts`: removes the build output of the linked worktree at `target`.
/// Refuses a folder that is not a worktree of a registered project, the main checkout, a folder
/// holding a project and a worktree a thread is using. It then takes the worktree's exclusive
/// workspace lease (v1 `WorktreeInventoryService.ts:75` takes a subtree lease the same way): no run
/// holds the worktree and none starts in it until the removal ends, also when the caller goes away
/// (the lease moves into the removal). Under the lease it asks `terminal` whether a live terminal
/// works there (or terminals could not be read). Each folder is checked again right before it goes:
/// still a real folder inside the worktree, holding no git repository of its own. Folders that fail
/// a check or cannot be removed are kept with a note.
pub async fn clean(
    git: &Git,
    ctx: &InventoryContext,
    target: &Path,
    terminal: impl AsyncFnOnce(&Path) -> Option<String>,
) -> Result<WorktreeBuildArtifactsCleanup, Refusal> {
    let facts = match scan_one(git, ctx, target).await {
        Ok(Some(facts)) => facts,
        Ok(None) => {
            return Err(Refusal::NotAWorktree(
                "This folder is not a worktree.".into(),
            ));
        }
        Err(InventoryError::InvalidRequest(m) | InventoryError::Unavailable(m)) => {
            return Err(Refusal::NotAWorktree(m));
        }
    };
    let entry = &facts.entry;
    if entry.main {
        return Err(Refusal::MainCheckout);
    }
    if facts.holds_project {
        return Err(Refusal::ProjectFolder);
    }
    if entry.missing {
        return Err(Refusal::NotAWorktree(
            "The worktree folder is missing.".into(),
        ));
    }
    if entry.threads.iter().any(|t| t.busy) {
        return Err(Refusal::Busy);
    }
    let Some(lease) = super::lease::try_lease(&entry.path) else {
        return Err(Refusal::Busy);
    };
    if let Some(why) = terminal(&entry.path).await {
        return Err(Refusal::InUse(why));
    }
    let worktree = entry.path.clone();
    let present = present(&worktree, &entry.repository);
    let (ok, mut notes) = eligible(git, &worktree, &present).await;
    let (removed, bytes_freed, kept) = tokio::task::spawn_blocking(move || {
        let _lease = lease;
        let limits = Limits::within(2_000_000, Duration::from_secs(60));
        let canonical = std::fs::canonicalize(&worktree).unwrap_or_else(|_| worktree.clone());
        let mut removed = Vec::new();
        let mut kept = Vec::new();
        let mut bytes: Option<u64> = Some(0);
        for folder in ok {
            let path = canonical.join(&folder);
            match holds_git(&path, &limits) {
                Some(false) => {}
                Some(true) => {
                    kept.push(format!("{folder}: holds a git repository of its own"));
                    continue;
                }
                None => {
                    kept.push(format!("{folder}: too large to check in time"));
                    continue;
                }
            }
            let size = disk_usage::measure(&path, &limits, "buildArtifacts.clean")
                .ok()
                .map(|u| u.bytes);
            if !still_inside(&canonical, &folder) {
                kept.push(format!("{folder}: changed while it was checked"));
                continue;
            }
            // Validate path bounds & depth/symlink safety before iterative deletion.
            match goat2_host_kit::safe_delete::safe_remove_dir_all(&path, Some(&canonical)) {
                Ok(()) => {
                    bytes = bytes.zip(size).map(|(a, b)| a.saturating_add(b));
                    removed.push(folder);
                }
                Err(e) => {
                    // Part of it may be gone: what was freed is not known.
                    bytes = None;
                    kept.push(format!("{folder}: could not be removed ({e})"));
                }
            }
        }
        // The worktree and every folder measured inside it.
        disk_usage::forget(&worktree);
        (removed, bytes, kept)
    })
    .await
    .map_err(|_| Refusal::InUse("The cleanup stopped unexpectedly.".into()))?;
    notes.extend(kept);
    notes.truncate(MAX_NOTES);
    Ok(WorktreeBuildArtifactsCleanup {
        removed: removed.into_iter().map(ArtifactFolder).collect(),
        bytes_freed: bytes_freed.map(SafeInteger),
        notes: notes
            .into_iter()
            .map(|n| InventoryNote(n.chars().take(1000).collect()))
            .collect(),
    })
}

#[cfg(all(test, unix))]
#[path = "build_artifacts_tests.rs"]
mod tests;
