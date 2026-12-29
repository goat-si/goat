//! Safe, opt-in 30-day storage hygiene audit and scratch-cache reclaim (§2.8).
//!
//! Safety guarantees:
//! - Auditing is strictly read-only and never follows symlinks.
//! - Simulators, Android AVDs, and managed worktrees are NEVER deleted by this module: they are
//!   reported with explicit copy-pasteable reclaim hints (`xcrun simctl delete`, `avdmanager`,
//!   `git worktree remove` / `scripts/sweep-lane.sh`).
//! - Opt-in deletion (`reclaim_stale_scratch`) applies ONLY to stale (`> min_age_days`, default 30,
//!   floor 1), unlocked entries inside explicitly owned scratch/derived cache roots (`scratch/`,
//!   `derived/`), and REFUSES any root that overlaps `data_dir` (e.g. `~/.goat2`), any `~/.goat2*`
//!   folder, `HOME`, or the filesystem root in either direction.
//! - On Unix, deletion is anchored via `storage_breakdown::unix` (`open_verified_root` +
//!   `open_confined`: Linux `SYS_openat2` with `RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS` without
//!   downgrade, macOS `O_NOFOLLOW` + `fstatfs` mount identity), quarantines the entry via
//!   `renameat` inside the verified sub-root fd, re-verifies the entire quarantined subtree
//!   (inode identity, staleness, OS `flock`, protected artifact names, symlink/mount/special-file
//!   absence, depth/entry/time bounds) with non-destructive rollback on any mismatch, and only then
//!   unlinks bottom-up via `unlink_confined_tree`. Off Unix, deletion fails closed (report-only).

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

mod audit;
mod confined;

pub use audit::audit_storage_hygiene;
use confined::remove_entry_confined;

pub const DEFAULT_HYGIENE_AGE_DAYS: u32 = 30;
const MAX_HYGIENE_ENTRIES: usize = 20_000;
const MAX_HYGIENE_VERIFY_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HygieneItemKind {
    ScratchCache,
    DerivedCache,
    TempWorktree,
    Simulator,
    Emulator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HygieneItemState {
    Reclaimable,
    ReportOnly,
    Protected,
    InUse,
    Fresh,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HygieneCandidate {
    pub kind: HygieneItemKind,
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub age_days: u32,
    pub state: HygieneItemState,
    pub reclaim_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageHygieneReport {
    pub unused_after_days: u32,
    pub items: Vec<HygieneCandidate>,
    pub reclaimable_scratch_bytes: u64,
    pub report_only_stale_bytes: u64,
    pub protected_count: u32,
    pub skipped_symlinks: u32,
}

#[derive(Debug, Clone)]
pub struct HygieneRoots {
    /// Live host data directory (e.g. `~/.goat2`); NEVER deleted, only audited for worktree hints.
    pub data_dir: PathBuf,
    /// Owned cache root (e.g. `~/.cache/goat2`), whose `scratch/` and `derived/` children may be
    /// reclaimed on explicit opt-in.
    pub cache_root: Option<PathBuf>,
    /// Optional CoreSimulator Devices directory (report-only).
    pub simulators_root: Option<PathBuf>,
    /// Optional Android AVD directory (report-only).
    pub avds_root: Option<PathBuf>,
    /// User home directory used for overlap protection against `~/.goat2*` and `HOME`.
    pub home_dir: Option<PathBuf>,
}

impl HygieneRoots {
    /// Resolves default platform roots from `data_dir` and standard env vars (`HOME` / `USERPROFILE`,
    /// `ANDROID_AVD_HOME`).
    pub fn discover(data_dir: PathBuf, cache_override: Option<PathBuf>) -> Self {
        let home = goat2_engine_api::home::host_home();
        let cache_root =
            cache_override.or_else(|| home.as_ref().map(|h| h.join(".cache").join("goat2")));
        let simulators_root = home.as_ref().map(|h| {
            h.join("Library")
                .join("Developer")
                .join("CoreSimulator")
                .join("Devices")
        });
        let avds_root = std::env::var_os("ANDROID_AVD_HOME")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(".android").join("avd")));
        Self {
            data_dir,
            cache_root,
            simulators_root,
            avds_root,
            home_dir: home,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HygieneReclaimEntry {
    pub kind: HygieneItemKind,
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub outcome: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HygieneReclaimResult {
    pub dry_run: bool,
    pub unused_after_days: u32,
    pub freed_bytes: u64,
    pub entries: Vec<HygieneReclaimEntry>,
    pub report_only_hints: Vec<String>,
}

fn resolve_best_effort(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };
    if let Ok(canon) = fs::canonicalize(&abs) {
        return canon;
    }

    let mut suffix = Vec::new();
    let mut cur = abs.as_path();
    let base = loop {
        if let Ok(canon) = fs::canonicalize(cur) {
            break canon;
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) => {
                suffix.push(name.to_os_string());
                cur = parent;
            }
            _ => return lexically_normalize(&abs),
        }
    };

    let mut combined = base;
    for part in suffix.into_iter().rev() {
        combined.push(part);
    }
    lexically_normalize(&combined)
}

fn lexically_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}

impl HygieneCandidate {
    /// The answer for an entry that stays.
    fn refused(self, outcome: &str, reason: impl Into<String>) -> HygieneReclaimEntry {
        HygieneReclaimEntry {
            kind: self.kind,
            name: self.name,
            path: self.path,
            bytes: 0,
            outcome: outcome.to_owned(),
            reason: reason.into(),
        }
    }
}

/// Validates that `candidate_root` is a safe owned scratch/derived cache directory that does NOT
/// overlap `data_dir`, any `~/.goat2*` folder, `HOME`, or the filesystem root in either direction.
pub fn validate_reclaim_root(
    candidate_root: &Path,
    roots: &HygieneRoots,
) -> Result<PathBuf, String> {
    let meta = fs::symlink_metadata(candidate_root)
        .map_err(|e| format!("cannot inspect cache root: {e}"))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("cache root must be a non-symlink directory".to_owned());
    }
    let canonical =
        fs::canonicalize(candidate_root).map_err(|e| format!("cannot canonicalize root: {e}"))?;
    if canonical.parent().is_none() {
        return Err("refusing filesystem root as reclaim target".to_owned());
    }

    let overlaps = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);

    let resolved_data = resolve_best_effort(&roots.data_dir);
    if overlaps(&canonical, &resolved_data) || overlaps(&canonical, &roots.data_dir) {
        return Err("refusing reclaim root overlapping live GOAT data directory".to_owned());
    }
    let homes = roots.home_dir.iter().cloned();
    #[cfg(windows)]
    let homes = homes.chain(goat2_engine_api::home::protected_homes());
    for home in homes {
        let canon_home = resolve_best_effort(&home);
        if canonical == canon_home || canon_home.starts_with(&canonical) {
            return Err("refusing home or ancestor directory as reclaim target".to_owned());
        }
        if let Ok(rel) = canonical.strip_prefix(&canon_home)
            && let Some(first) = rel.components().next()
            && first.as_os_str().to_string_lossy().starts_with(".goat2")
        {
            return Err("refusing reclaim root inside ~/.goat2* live data home".to_owned());
        }
    }
    // Also reject any target with any `.goat2*` ancestor/leaf path component.
    if canonical.components().any(|comp| {
        matches!(comp, Component::Normal(seg) if seg.to_string_lossy().starts_with(".goat2"))
    }) {
        return Err("refusing reclaim root inside a .goat2* data folder".to_owned());
    }
    Ok(canonical)
}

/// Opt-in safe reclaim for stale (`> min_age_days`, default 30) unlocked entries in owned
/// `scratch/` and `derived/` cache subdirectories. When `apply == false`, acts as a pure dry-run.
/// Simulators, AVDs, worktrees, and live `<data_dir>` are NEVER modified.
pub fn reclaim_stale_scratch(
    roots: &HygieneRoots,
    min_age_days: u32,
    apply: bool,
    now: SystemTime,
) -> Result<HygieneReclaimResult, String> {
    let days = min_age_days.max(1);
    let cutoff = Duration::from_secs(u64::from(days) * 24 * 60 * 60);
    let report = audit_storage_hygiene(roots, days, now);
    let report_only_hints: Vec<String> = report
        .items
        .iter()
        .filter(|i| i.state == HygieneItemState::ReportOnly)
        .map(|i| format!("{} ({} B): {}", i.name, i.bytes, i.reclaim_hint))
        .collect();

    let Some(cache_root) = &roots.cache_root else {
        return Ok(HygieneReclaimResult {
            dry_run: !apply,
            unused_after_days: days,
            freed_bytes: 0,
            entries: Vec::new(),
            report_only_hints,
        });
    };

    // Validate cache_root itself before touching anything (even for dry-run so unsafe roots or
    // dangling/unreadable symlinks fail fast).
    let validated_cache_root = match fs::symlink_metadata(cache_root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        _ => Some(validate_reclaim_root(cache_root, roots)?),
    };

    let mut entries = Vec::new();
    let mut freed_bytes = 0u64;

    for item in report
        .items
        .into_iter()
        .filter(|i| i.state == HygieneItemState::Reclaimable)
    {
        if !apply {
            entries.push(HygieneReclaimEntry {
                kind: item.kind,
                name: item.name,
                path: item.path,
                bytes: item.bytes,
                outcome: "preview".to_owned(),
                reason: format!(
                    "stale ({}d > {}d); pass --yes to reclaim",
                    item.age_days, days
                ),
            });
            continue;
        }

        let Some(ref canon_cache_root) = validated_cache_root else {
            entries.push(item.refused("refused_unsafe", "cache root no longer exists"));
            continue;
        };

        let sub_name = match item.kind {
            HygieneItemKind::ScratchCache => "scratch",
            HygieneItemKind::DerivedCache => "derived",
            _ => continue,
        };
        let sub_root = canon_cache_root.join(sub_name);
        let validated_sub_root = match validate_reclaim_root(&sub_root, roots) {
            Ok(p) => p,
            Err(reason) => {
                entries.push(item.refused("refused_unsafe", reason));
                continue;
            }
        };

        match remove_entry_confined(
            canon_cache_root,
            sub_name,
            &validated_sub_root,
            &item.name,
            cutoff,
            now,
        ) {
            Ok(verified_bytes) => {
                freed_bytes = freed_bytes.saturating_add(verified_bytes);
                entries.push(HygieneReclaimEntry {
                    kind: item.kind,
                    name: item.name,
                    path: item.path,
                    bytes: verified_bytes,
                    outcome: "removed".to_owned(),
                    reason: "Removed stale owned scratch entry.".to_owned(),
                });
            }
            Err((outcome, reason)) => {
                entries.push(item.refused(outcome, reason));
            }
        }
    }

    Ok(HygieneReclaimResult {
        dry_run: !apply,
        unused_after_days: days,
        freed_bytes,
        entries,
        report_only_hints,
    })
}

#[cfg(test)]
mod tests;
