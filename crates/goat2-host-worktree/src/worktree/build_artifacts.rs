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
    let mut args = vec!["check-ignore".to_owned(), "--".to_owned()];
    args.extend(folders.iter().map(|f| format!("{f}/")));
    // check-ignore exits 0 when some path is ignored, 1 when none is, 128 on an error.
    let ignored = match git
        .run("worktree.buildArtifacts", worktree, &args, opts())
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
    let ignored: Vec<&str> = ignored.lines().map(|l| l.trim_end_matches('/')).collect();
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
/// `target/<triple>/<profile>/deps/x.dSYM`), never through a link; stops at [DSYM_CAP].
pub fn count_dsyms(worktree: &Path) -> u32 {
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
                return count;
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
    count
}

/// Bytes of `folders` in `worktree`; None when one was not measured within `limits`.
fn measure_folders(worktree: &Path, folders: &[String], limits: &Limits) -> Option<u64> {
    let mut total: u64 = 0;
    for folder in folders {
        total = total.saturating_add(
            disk_usage::measure(&worktree.join(folder), limits)
                .ok()?
                .bytes,
        );
    }
    Some(total)
}

/// The build output of each `(worktree, repository)` an inventory lists. Git checks run eight at
/// a time; sizes are measured until `budget` is spent (later ones are null).
pub async fn scan_many(
    git: &Git,
    items: Vec<(PathBuf, PathBuf)>,
    budget: Duration,
) -> HashMap<PathBuf, Found> {
    let deadline = Instant::now() + budget;
    let checked: Vec<(PathBuf, Vec<String>)> = stream::iter(items)
        .map(|(worktree, repository)| async move {
            let present = present(&worktree, &repository);
            let (ok, _) = eligible(git, &worktree, &present).await;
            (worktree, ok)
        })
        .buffer_unordered(8)
        .collect()
        .await;
    tokio::task::spawn_blocking(move || {
        checked
            .into_iter()
            .map(|(worktree, folders)| {
                let limits = Limits {
                    max_entries: 1_000_000,
                    deadline: Some(deadline),
                };
                let bytes = if Instant::now() >= deadline {
                    None
                } else {
                    measure_folders(&worktree, &folders, &limits)
                };
                let dsym_count = count_dsyms(&worktree);
                (
                    worktree,
                    Found {
                        folders,
                        bytes,
                        dsym_count,
                    },
                )
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// `clean_worktree_build_artifacts`: removes the build output of the linked worktree at `target`.
/// Refuses a folder that is not a worktree of a registered project, the main checkout, a folder
/// holding a project, a worktree a thread is using and one a live terminal works in (`terminal`
/// answers why, or that terminals could not be read). Folders that fail the git checks or cannot
/// be removed are kept with a note.
pub async fn clean(
    git: &Git,
    ctx: &InventoryContext,
    target: &Path,
    terminal: impl Fn(&Path) -> Option<String>,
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
    if let Some(why) = terminal(&entry.path) {
        return Err(Refusal::InUse(why));
    }
    let worktree = entry.path.clone();
    let present = present(&worktree, &entry.repository);
    let (ok, mut notes) = eligible(git, &worktree, &present).await;
    let (removed, bytes_freed, failed) = tokio::task::spawn_blocking(move || {
        let limits = Limits::within(2_000_000, Duration::from_secs(30));
        let bytes = measure_folders(&worktree, &ok, &limits);
        let mut removed = Vec::new();
        let mut failed = Vec::new();
        for folder in ok {
            // remove_dir_all never follows a link inside the folder.
            match std::fs::remove_dir_all(worktree.join(&folder)) {
                Ok(()) => removed.push(folder),
                Err(e) => failed.push(format!("{folder}: could not be removed ({})", e.kind())),
            }
        }
        disk_usage::forget(&worktree);
        // A partly removed set frees an unknown amount.
        let bytes = if failed.is_empty() { bytes } else { None };
        (removed, bytes, failed)
    })
    .await
    .map_err(|_| Refusal::InUse("The cleanup stopped unexpectedly.".into()))?;
    notes.extend(failed);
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
