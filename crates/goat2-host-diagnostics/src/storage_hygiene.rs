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
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::device_audit::{
    DeviceVerdict, classify_avd_with_days, classify_simulator_with_days, folder_facts_with_limits,
    read_avds, read_simulator_entries,
};
use crate::storage_breakdown::is_protected_artifact_name;

pub const DEFAULT_HYGIENE_AGE_DAYS: u32 = 30;
const MAX_HYGIENE_AUDIT_DEPTH: usize = 8;
#[cfg(unix)]
const MAX_HYGIENE_UNLINK_DEPTH: usize = 9;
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

/// Strictly read-only hygiene audit across owned scratch/derived caches, managed worktrees,
/// iOS Simulators, and Android AVDs. Never modifies or deletes any file.
pub fn audit_storage_hygiene(
    roots: &HygieneRoots,
    min_age_days: u32,
    now: SystemTime,
) -> StorageHygieneReport {
    let days = min_age_days.max(1);
    let cutoff = Duration::from_secs(u64::from(days) * 24 * 60 * 60);
    let mut items = Vec::new();
    let mut reclaimable_scratch_bytes = 0u64;
    let mut report_only_stale_bytes = 0u64;
    let mut protected_count = 0u32;
    let mut skipped_symlinks = 0u32;

    if let Some(cache_root) = &roots.cache_root {
        for (sub, kind) in [
            ("scratch", HygieneItemKind::ScratchCache),
            ("derived", HygieneItemKind::DerivedCache),
        ] {
            let sub_root = cache_root.join(sub);
            scan_owned_cache_root(
                &sub_root,
                kind,
                cutoff,
                now,
                &mut items,
                &mut reclaimable_scratch_bytes,
                &mut skipped_symlinks,
            );
        }
    }

    // Managed worktrees under `<data_dir>/worktrees`: report-only, NEVER auto-deleted.
    let wt_root = roots.data_dir.join("worktrees");
    scan_report_only_worktrees(
        &wt_root,
        cutoff,
        now,
        &mut items,
        &mut report_only_stale_bytes,
        &mut skipped_symlinks,
    );

    // Simulators: report-only with `xcrun simctl delete <udid>` hints.
    if let Some(sim_root) = &roots.simulators_root {
        for sim in read_simulator_entries(sim_root) {
            match classify_simulator_with_days(&sim.row, now, days) {
                DeviceVerdict::Reclaimable { bytes } => {
                    let age_days = age_in_days(sim.row.last_booted_at, now);
                    report_only_stale_bytes = report_only_stale_bytes.saturating_add(bytes);
                    items.push(HygieneCandidate {
                        kind: HygieneItemKind::Simulator,
                        name: if sim.row.name.is_empty() {
                            sim.udid.clone()
                        } else {
                            sim.row.name.clone()
                        },
                        path: sim_root.join(&sim.udid).display().to_string(),
                        bytes,
                        age_days,
                        state: HygieneItemState::ReportOnly,
                        reclaim_hint: format!("xcrun simctl delete {}", sim.udid),
                    });
                }
                DeviceVerdict::Protected => protected_count += 1,
                DeviceVerdict::InUse | DeviceVerdict::Fresh | DeviceVerdict::Unknown => {}
            }
        }
    }

    // Android AVDs: report-only with `avdmanager delete avd -n <name>` hints.
    if let Some(avd_root) = &roots.avds_root {
        for avd in read_avds(avd_root) {
            match classify_avd_with_days(&avd, now, days) {
                DeviceVerdict::Reclaimable { bytes } => {
                    let age_days = age_in_days(avd.newest, now);
                    report_only_stale_bytes = report_only_stale_bytes.saturating_add(bytes);
                    items.push(HygieneCandidate {
                        kind: HygieneItemKind::Emulator,
                        name: avd.name.clone(),
                        path: avd_root
                            .join(format!("{}.avd", avd.name))
                            .display()
                            .to_string(),
                        bytes,
                        age_days,
                        state: HygieneItemState::ReportOnly,
                        reclaim_hint: format!("avdmanager delete avd -n {}", avd.name),
                    });
                }
                DeviceVerdict::Protected => protected_count += 1,
                DeviceVerdict::InUse | DeviceVerdict::Fresh | DeviceVerdict::Unknown => {}
            }
        }
    }

    items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));

    StorageHygieneReport {
        unused_after_days: days,
        items,
        reclaimable_scratch_bytes,
        report_only_stale_bytes,
        protected_count,
        skipped_symlinks,
    }
}

fn scan_owned_cache_root(
    root: &Path,
    kind: HygieneItemKind,
    cutoff: Duration,
    now: SystemTime,
    items: &mut Vec<HygieneCandidate>,
    reclaimable_bytes: &mut u64,
    skipped_symlinks: &mut u32,
) {
    let Ok(root_meta) = fs::symlink_metadata(root) else {
        return;
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        if root_meta.file_type().is_symlink() {
            *skipped_symlinks += 1;
        }
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            *skipped_symlinks += 1;
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_protected_artifact_name(&name) {
            continue;
        }
        let (bytes, newest, locked, truncated) = if meta.is_dir() {
            // Include directory mtimes and Unix ctime so freshly copied trees (`cp -a` preserving
            // old file mtimes) are never misclassified as stale.
            let facts = folder_facts_with_limits(
                &path,
                MAX_HYGIENE_AUDIT_DEPTH,
                MAX_HYGIENE_ENTRIES,
                Instant::now() + MAX_HYGIENE_VERIFY_TIMEOUT,
                true,
            );
            let newest = facts.newest.or_else(|| meta.modified().ok());
            (facts.bytes, newest, facts.locked, facts.truncated)
        } else if meta.is_file() {
            let newest = file_newest_stamp(&meta);
            (meta.len(), newest, false, false)
        } else {
            continue;
        };
        // Fail closed: if the walk hit depth/entry/time caps, we cannot prove the folder has no
        // recent file or lock deeper inside, so never mark it Reclaimable.
        if locked || truncated {
            continue;
        }
        let Some(last) = newest else {
            continue;
        };
        let Ok(age) = now.duration_since(last) else {
            continue;
        };
        if age <= cutoff {
            continue;
        }
        *reclaimable_bytes = reclaimable_bytes.saturating_add(bytes);
        items.push(HygieneCandidate {
            kind,
            name,
            path: path.display().to_string(),
            bytes,
            age_days: (age.as_secs() / 86_400) as u32,
            state: HygieneItemState::Reclaimable,
            reclaim_hint: "goat2 storage reclaim --yes".to_owned(),
        });
    }
}

fn scan_report_only_worktrees(
    root: &Path,
    cutoff: Duration,
    now: SystemTime,
    items: &mut Vec<HygieneCandidate>,
    report_only_bytes: &mut u64,
    skipped_symlinks: &mut u32,
) {
    let Ok(root_meta) = fs::symlink_metadata(root) else {
        return;
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        if root_meta.file_type().is_symlink() {
            *skipped_symlinks += 1;
        }
        return;
    }
    let Ok(projects) = fs::read_dir(root) else {
        return;
    };
    let overall_deadline = Instant::now() + Duration::from_secs(2);
    for proj in projects.flatten() {
        if Instant::now() >= overall_deadline {
            break;
        }
        let proj_path = proj.path();
        let Ok(pm) = fs::symlink_metadata(&proj_path) else {
            continue;
        };
        if pm.file_type().is_symlink() || !pm.is_dir() {
            if pm.file_type().is_symlink() {
                *skipped_symlinks += 1;
            }
            continue;
        }
        let Ok(wts) = fs::read_dir(&proj_path) else {
            continue;
        };
        for wt in wts.flatten() {
            if Instant::now() >= overall_deadline {
                break;
            }
            let wt_path = wt.path();
            let Ok(wm) = fs::symlink_metadata(&wt_path) else {
                continue;
            };
            if wm.file_type().is_symlink() || !wm.is_dir() {
                if wm.file_type().is_symlink() {
                    *skipped_symlinks += 1;
                }
                continue;
            }
            let facts = folder_facts_with_limits(&wt_path, 8, 20_000, overall_deadline, true);
            if facts.locked || facts.truncated {
                continue;
            }
            let Some(last) = facts.newest.or_else(|| wm.modified().ok()) else {
                continue;
            };
            let Ok(age) = now.duration_since(last) else {
                continue;
            };
            if age <= cutoff {
                continue;
            }
            *report_only_bytes = report_only_bytes.saturating_add(facts.bytes);
            items.push(HygieneCandidate {
                kind: HygieneItemKind::TempWorktree,
                name: format!(
                    "{}/{}",
                    proj.file_name().to_string_lossy(),
                    wt.file_name().to_string_lossy()
                ),
                path: wt_path.display().to_string(),
                bytes: facts.bytes,
                age_days: (age.as_secs() / 86_400) as u32,
                state: HygieneItemState::ReportOnly,
                reclaim_hint: format!("scripts/sweep-lane.sh {}", wt_path.display()),
            });
        }
    }
}

fn age_in_days(at: Option<SystemTime>, now: SystemTime) -> u32 {
    at.and_then(|t| now.duration_since(t).ok())
        .map(|d| (d.as_secs() / 86_400) as u32)
        .unwrap_or(0)
}

fn file_newest_stamp(meta: &fs::Metadata) -> Option<SystemTime> {
    let mtime = meta.modified().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let secs = meta.ctime();
        let nsecs = meta.ctime_nsec();
        if secs < 0 || !(0..1_000_000_000).contains(&nsecs) {
            return None;
        }
        let ctime = SystemTime::UNIX_EPOCH + Duration::new(secs as u64, nsecs as u32);
        Some(mtime.max(ctime))
    }
    #[cfg(not(unix))]
    {
        Some(mtime)
    }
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
            entries.push(HygieneReclaimEntry {
                kind: item.kind,
                name: item.name,
                path: item.path,
                bytes: 0,
                outcome: "refused_unsafe".to_owned(),
                reason: "cache root no longer exists".to_owned(),
            });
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
                entries.push(HygieneReclaimEntry {
                    kind: item.kind,
                    name: item.name,
                    path: item.path,
                    bytes: 0,
                    outcome: "refused_unsafe".to_owned(),
                    reason,
                });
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
                entries.push(HygieneReclaimEntry {
                    kind: item.kind,
                    name: item.name,
                    path: item.path,
                    bytes: 0,
                    outcome: outcome.to_owned(),
                    reason,
                });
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

#[cfg(not(unix))]
fn remove_entry_confined(
    _validated_cache_root: &Path,
    _sub_name: &str,
    _validated_sub_root: &Path,
    _entry_name: &str,
    _cutoff: Duration,
    _now: SystemTime,
) -> Result<u64, (&'static str, String)> {
    Err((
        "refused_unsupported_platform",
        "dirfd-confined reclaim is only supported on Unix; remove manually after review".to_owned(),
    ))
}

#[cfg(all(test, unix))]
type PreRenameHook = Box<dyn FnMut(&Path, &str)>;
#[cfg(all(test, unix))]
type PostRenameHook = Box<dyn FnMut(&Path, &str, &str)>;

#[cfg(all(test, unix))]
thread_local! {
    static TEST_PRE_RENAME_HOOK: std::cell::RefCell<Option<PreRenameHook>> =
        std::cell::RefCell::new(None);
    static TEST_POST_RENAME_HOOK: std::cell::RefCell<Option<PostRenameHook>> =
        std::cell::RefCell::new(None);
}

#[cfg(unix)]
fn map_cleanup_outcome(outcome: crate::storage_breakdown::CleanupOutcome) -> &'static str {
    use crate::storage_breakdown::CleanupOutcome;
    match outcome {
        CleanupOutcome::SkippedMissing => "skipped_missing",
        CleanupOutcome::Failed => "failed",
        CleanupOutcome::RefusedUnsupportedPlatform => "refused_unsupported_platform",
        _ => "refused_unsafe",
    }
}

#[cfg(unix)]
fn map_hygiene_open_error(err: io::Error) -> (&'static str, String) {
    let (outcome, reason) = crate::storage_breakdown::unix_cleanup::map_open_error(err);
    (map_cleanup_outcome(outcome), reason)
}

#[cfg(unix)]
fn unix_mtime_system_time(st: &libc::stat) -> Result<SystemTime, (&'static str, String)> {
    let Ok(secs) = u64::try_from(st.st_mtime) else {
        return Err((
            "refused_unsafe",
            "entry has invalid or pre-epoch mtime (fail-closed)".to_owned(),
        ));
    };
    let Ok(nsecs) = u32::try_from(st.st_mtime_nsec) else {
        return Err((
            "refused_unsafe",
            "entry has invalid or pre-epoch mtime (fail-closed)".to_owned(),
        ));
    };
    if nsecs >= 1_000_000_000 {
        return Err((
            "refused_unsafe",
            "entry has invalid or pre-epoch mtime (fail-closed)".to_owned(),
        ));
    }
    Ok(SystemTime::UNIX_EPOCH + Duration::new(secs, nsecs))
}

#[cfg(unix)]
fn unix_ctime_system_time(st: &libc::stat) -> Result<SystemTime, (&'static str, String)> {
    let Ok(secs) = u64::try_from(st.st_ctime) else {
        return Err((
            "refused_unsafe",
            "entry has invalid or pre-epoch ctime (fail-closed)".to_owned(),
        ));
    };
    let Ok(nsecs) = u32::try_from(st.st_ctime_nsec) else {
        return Err((
            "refused_unsafe",
            "entry has invalid or pre-epoch ctime (fail-closed)".to_owned(),
        ));
    };
    if nsecs >= 1_000_000_000 {
        return Err((
            "refused_unsafe",
            "entry has invalid or pre-epoch ctime (fail-closed)".to_owned(),
        ));
    }
    Ok(SystemTime::UNIX_EPOCH + Duration::new(secs, nsecs))
}

#[cfg(unix)]
fn verify_strictly_stale(
    stamp: SystemTime,
    cutoff: Duration,
    now: SystemTime,
    label: &str,
) -> Result<(), (&'static str, String)> {
    let Ok(age) = now.duration_since(stamp) else {
        return Err((
            "refused_unsafe",
            format!("refusing entry with future {label} timestamp (fail-closed)"),
        ));
    };
    if age <= cutoff {
        return Err((
            "refused_unsafe",
            format!("refusing active or fresh entry ({label} age <= cutoff)"),
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn verify_node_staleness(
    depth: usize,
    node_mtime: SystemTime,
    node_ctime: SystemTime,
    pre_rename_ctime: SystemTime,
    cutoff: Duration,
    now: SystemTime,
) -> Result<(), (&'static str, String)> {
    verify_strictly_stale(node_mtime, cutoff, now, "mtime")?;
    if depth == 0 {
        // POSIX `renameat` updates `st_ctime` of the quarantined root inode itself to current
        // wall-clock time; verify `pre_rename_ctime` at depth 0 and live `st_ctime` on descendants.
        verify_strictly_stale(pre_rename_ctime, cutoff, now, "pre-quarantine ctime")?;
    } else {
        verify_strictly_stale(node_ctime, cutoff, now, "ctime")?;
    }
    Ok(())
}

#[cfg(unix)]
struct HygieneVerifyContext<'a> {
    boundary: &'a crate::storage_breakdown::unix::MountBoundary,
    cutoff: Duration,
    now: SystemTime,
    pre_rename_ctime: SystemTime,
}

#[cfg(unix)]
struct HygieneVerifyState {
    visited: usize,
    bytes: u64,
    deadline: Instant,
}

#[cfg(unix)]
fn verify_hygiene_subtree_confined(
    parent_fd: libc::c_int,
    name: &std::ffi::CStr,
    ctx: &HygieneVerifyContext<'_>,
    depth: usize,
    state: &mut HygieneVerifyState,
) -> Result<(), (&'static str, String)> {
    use crate::storage_breakdown::unix::{
        fstat_fd, open_confined, read_dir_entries, stat_child_confined,
    };
    use crate::storage_breakdown::unix_cleanup::check_flock_unlocked;
    use std::os::fd::AsRawFd;

    if depth > MAX_HYGIENE_UNLINK_DEPTH {
        return Err((
            "refused_unsafe",
            format!("target exceeds max hygiene depth ({MAX_HYGIENE_UNLINK_DEPTH})"),
        ));
    }
    if state.visited >= MAX_HYGIENE_ENTRIES || Instant::now() >= state.deadline {
        return Err((
            "refused_unsafe",
            "post-quarantine verification hit entry or time cap (fail-closed)".to_owned(),
        ));
    }
    state.visited += 1;

    let st = stat_child_confined(parent_fd, name, ctx.boundary).map_err(map_hygiene_open_error)?;
    let ftype = st.st_mode & libc::S_IFMT;
    if ftype == libc::S_IFLNK {
        return Err((
            "refused_unsafe",
            "refusing symlink inside quarantined hygiene target".to_owned(),
        ));
    }
    if ftype != libc::S_IFREG && ftype != libc::S_IFDIR {
        return Err((
            "refused_unsafe",
            "refusing special file inside quarantined hygiene target".to_owned(),
        ));
    }

    let mtime = unix_mtime_system_time(&st)?;
    let ctime = unix_ctime_system_time(&st)?;
    verify_node_staleness(
        depth,
        mtime,
        ctime,
        ctx.pre_rename_ctime,
        ctx.cutoff,
        ctx.now,
    )?;

    check_flock_unlocked(parent_fd, name, &st, ctx.boundary)
        .map_err(|(outcome, reason)| (map_cleanup_outcome(outcome), reason))?;

    if ftype == libc::S_IFREG {
        state.bytes = state.bytes.saturating_add(st.st_size.max(0) as u64);
        return Ok(());
    }

    let dir_fd = open_confined(
        parent_fd,
        name,
        libc::O_RDONLY | libc::O_DIRECTORY,
        ctx.boundary,
    )
    .map_err(map_hygiene_open_error)?;
    let opened_st = fstat_fd(dir_fd.as_raw_fd())
        .map_err(|e| ("failed", format!("fstat quarantined dir failed: {e}")))?;
    if opened_st.st_ino != st.st_ino || opened_st.st_dev != ctx.boundary.device {
        return Err((
            "refused_unsafe",
            "quarantined directory identity changed during verification (TOCTOU detected)"
                .to_owned(),
        ));
    }

    let children = read_dir_entries(dir_fd.as_raw_fd()).map_err(|e| {
        (
            "refused_unsafe",
            format!("readdir failed (fail-closed): {e}"),
        )
    })?;
    for child in children {
        let child_str = child.to_string_lossy();
        if is_protected_artifact_name(&child_str) {
            return Err((
                "refused_unsafe",
                format!("refusing directory containing protected artifact '{child_str}'"),
            ));
        }
        verify_hygiene_subtree_confined(dir_fd.as_raw_fd(), &child, ctx, depth + 1, state)?;
    }
    Ok(())
}

#[cfg(unix)]
fn remove_entry_confined(
    validated_cache_root: &Path,
    sub_name: &str,
    validated_sub_root: &Path,
    entry_name: &str,
    cutoff: Duration,
    now: SystemTime,
) -> Result<u64, (&'static str, String)> {
    use crate::storage_breakdown::unix::{
        fstat_fd, open_confined, open_verified_root, stat_child_confined,
    };
    use crate::storage_breakdown::unix_cleanup::{
        check_flock_unlocked, restore_quarantined_non_destructively, unlink_confined_tree,
    };
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;

    if entry_name.is_empty()
        || entry_name == "."
        || entry_name == ".."
        || entry_name.contains('/')
        || entry_name.contains('\0')
        || is_protected_artifact_name(entry_name)
    {
        return Err((
            "refused_unsafe",
            "invalid or protected entry name".to_owned(),
        ));
    }

    let sub_c = CString::new(sub_name.as_bytes())
        .map_err(|_| ("refused_unsafe", "invalid sub-root name".to_owned()))?;
    let name_c = CString::new(entry_name.as_bytes())
        .map_err(|_| ("refused_unsafe", "invalid entry name".to_owned()))?;

    // Open cache_root verified against canonicalize (st_dev, st_ino) + macOS fstatfs MountIdentity.
    let (cache_fd, boundary, opened_canon) = open_verified_root(validated_cache_root)
        .map_err(|(outcome, reason)| (map_cleanup_outcome(outcome), reason))?;
    if opened_canon != validated_cache_root {
        return Err((
            "refused_unsafe",
            "cache root canonical path changed during open (TOCTOU detected)".to_owned(),
        ));
    }

    // Descend into `scratch` / `derived` via open_confined (Linux openat2 RESOLVE_NO_XDEV |
    // RESOLVE_NO_SYMLINKS without downgrade; macOS O_NOFOLLOW + fstatfs MountIdentity).
    let sub_fd = match open_confined(
        cache_fd.as_raw_fd(),
        &sub_c,
        libc::O_RDONLY | libc::O_DIRECTORY,
        &boundary,
    ) {
        Ok(fd) => fd,
        Err(e) => {
            if e.raw_os_error() == Some(libc::ENOTDIR)
                && let Ok(st) = stat_child_confined(cache_fd.as_raw_fd(), &sub_c, &boundary)
                && (st.st_mode & libc::S_IFMT) == libc::S_IFLNK
            {
                return Err((
                    "refused_unsafe",
                    format!("refusing symlink sub-root '{sub_name}'"),
                ));
            }
            return Err(map_hygiene_open_error(e));
        }
    };

    let sub_meta = fs::symlink_metadata(validated_sub_root).map_err(|e| {
        (
            "refused_unsafe",
            format!("cannot stat validated sub-root: {e}"),
        )
    })?;
    let opened_sub_st = fstat_fd(sub_fd.as_raw_fd())
        .map_err(|e| ("refused_unsafe", format!("fstat sub-root failed: {e}")))?;
    if opened_sub_st.st_dev as u64 != sub_meta.dev()
        || opened_sub_st.st_ino as u64 != sub_meta.ino()
    {
        return Err((
            "refused_unsafe",
            "sub-root identity changed during open (TOCTOU detected)".to_owned(),
        ));
    }

    // Pre-quarantine confined stat: rejects symlinks, cross-device/bind mounts, special files,
    // and unavailable openat2 before touching the entry.
    let pre_st = stat_child_confined(sub_fd.as_raw_fd(), &name_c, &boundary)
        .map_err(map_hygiene_open_error)?;
    let pre_ftype = pre_st.st_mode & libc::S_IFMT;
    if pre_ftype == libc::S_IFLNK {
        return Err((
            "refused_unsafe",
            "refusing to delete symlink entry".to_owned(),
        ));
    }
    if pre_ftype != libc::S_IFREG && pre_ftype != libc::S_IFDIR {
        return Err((
            "refused_unsafe",
            "refusing to delete special file entry".to_owned(),
        ));
    }

    let pre_mtime = unix_mtime_system_time(&pre_st)?;
    let pre_ctime = unix_ctime_system_time(&pre_st)?;
    verify_strictly_stale(pre_mtime, cutoff, now, "pre-quarantine mtime")?;
    verify_strictly_stale(pre_ctime, cutoff, now, "pre-quarantine ctime")?;

    // Best-effort pre-quarantine flock check avoids briefly displacing an actively flocked leaf
    // (authoritative recursive flock check also runs post-quarantine).
    check_flock_unlocked(sub_fd.as_raw_fd(), &name_c, &pre_st, &boundary)
        .map_err(|(outcome, reason)| (map_cleanup_outcome(outcome), reason))?;

    #[cfg(test)]
    TEST_PRE_RENAME_HOOK.with(|cell| {
        if let Some(hook) = cell.borrow_mut().as_mut() {
            hook(validated_sub_root, entry_name);
        }
    });

    // Quarantine inside the exact same verified sub_fd via renameat before verification & unlink.
    let quarantine = format!(
        ".goat2-reclaim-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let quarantine_c = CString::new(quarantine.as_bytes())
        .map_err(|_| ("failed", "quarantine name error".to_owned()))?;
    // SAFETY: `sub_fd` is an open verified directory fd and both names are NUL-terminated.
    if unsafe {
        libc::renameat(
            sub_fd.as_raw_fd(),
            name_c.as_ptr(),
            sub_fd.as_raw_fd(),
            quarantine_c.as_ptr(),
        )
    } != 0
    {
        let err = io::Error::last_os_error();
        let outcome = if err.kind() == io::ErrorKind::NotFound {
            "skipped_missing"
        } else {
            "failed"
        };
        return Err((outcome, format!("quarantine rename failed: {err}")));
    }

    #[cfg(test)]
    TEST_POST_RENAME_HOOK.with(|cell| {
        if let Some(hook) = cell.borrow_mut().as_mut() {
            hook(validated_sub_root, entry_name, &quarantine);
        }
    });

    // Determine the quarantined entry's true directory bit via fstatat(AT_SYMLINK_NOFOLLOW) so
    // non-destructive restore uses the right primitive even if `stat_child_confined` returns ELOOP/EXDEV.
    // SAFETY: `libc::stat` is plain-old-data and zero-initialization is valid before `fstatat`.
    let mut raw_q_st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `sub_fd` is a valid open directory fd, `quarantine_c` is NUL-terminated, and
    // `raw_q_st` is a valid out-pointer.
    let q_is_dir = if unsafe {
        libc::fstatat(
            sub_fd.as_raw_fd(),
            quarantine_c.as_ptr(),
            &mut raw_q_st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } == 0
    {
        (raw_q_st.st_mode & libc::S_IFMT) == libc::S_IFDIR
    } else {
        pre_ftype == libc::S_IFDIR
    };

    // Post-quarantine full dirfd verification before ANY unlink.
    let verify_result = (|| -> Result<u64, (&'static str, String)> {
        let q_st = stat_child_confined(sub_fd.as_raw_fd(), &quarantine_c, &boundary)
            .map_err(map_hygiene_open_error)?;
        let q_ftype = q_st.st_mode & libc::S_IFMT;
        if q_st.st_dev != pre_st.st_dev || q_st.st_ino != pre_st.st_ino || q_ftype != pre_ftype {
            return Err((
                "refused_unsafe",
                "entry identity changed before quarantine rename (TOCTOU detected)".to_owned(),
            ));
        }

        let ctx = HygieneVerifyContext {
            boundary: &boundary,
            cutoff,
            now,
            pre_rename_ctime: pre_ctime,
        };
        let mut state = HygieneVerifyState {
            visited: 0,
            bytes: 0,
            deadline: Instant::now() + MAX_HYGIENE_VERIFY_TIMEOUT,
        };
        verify_hygiene_subtree_confined(sub_fd.as_raw_fd(), &quarantine_c, &ctx, 0, &mut state)?;
        Ok(state.bytes)
    })();

    let verified_bytes = match verify_result {
        Ok(bytes) => bytes,
        Err((outcome, mut reason)) => {
            if let Some(preserved) = restore_quarantined_non_destructively(
                sub_fd.as_raw_fd(),
                &quarantine_c,
                &name_c,
                q_is_dir,
            ) {
                reason.push_str(&format!(
                    " (original path occupied; preserved quarantined entry as '{preserved}')"
                ));
            }
            return Err((outcome, reason));
        }
    };

    // Only unlink bottom-up via confined unlinkat AFTER post-quarantine verification succeeds.
    unlink_confined_tree(
        sub_fd.as_raw_fd(),
        &quarantine_c,
        &boundary,
        0,
        MAX_HYGIENE_UNLINK_DEPTH,
    )
    .map_err(|err| ("failed", err))?;

    Ok(verified_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_mtime(path: &Path, when: SystemTime) {
        let f = fs::File::options().write(true).open(path).unwrap();
        f.set_modified(when).unwrap();
    }

    #[test]
    fn audit_is_read_only_and_reclaim_requires_opt_in_and_containment() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data_dir = home.join(".goat2");
        let cache_root = home.join(".cache").join("goat2");
        let old_scratch = cache_root.join("scratch").join("stale-lane");
        let fresh_scratch = cache_root.join("scratch").join("fresh-lane");
        let locked_scratch = cache_root.join("scratch").join("locked-lane");
        let old_wt = data_dir.join("worktrees").join("proj").join("wt-old");
        let sims = tmp.path().join("sims");
        let old_sim = sims.join("UDID-OLD");

        for d in [
            &old_scratch,
            &fresh_scratch,
            &locked_scratch,
            &old_wt,
            &old_sim,
        ] {
            fs::create_dir_all(d).unwrap();
        }
        let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
        let old = SystemTime::now() - Duration::from_secs(10 * 86_400);
        let recent = now - Duration::from_secs(5 * 86_400);

        let f_old = old_scratch.join("capture.bin");
        fs::write(&f_old, vec![1u8; 256]).unwrap();
        set_mtime(&f_old, old);

        let f_fresh = fresh_scratch.join("recent.bin");
        fs::write(&f_fresh, vec![2u8; 128]).unwrap();
        set_mtime(&f_fresh, recent);

        let f_locked = locked_scratch.join("run.lock");
        fs::write(&f_locked, b"1").unwrap();
        set_mtime(&f_locked, old);

        let f_wt = old_wt.join("README.md");
        fs::write(&f_wt, b"worktree").unwrap();
        set_mtime(&f_wt, old);

        let f_sim = old_sim.join("device.plist");
        fs::write(
            &f_sim,
            "<key>name</key><string>Old Sim</string><key>state</key><integer>1</integer>",
        )
        .unwrap();
        set_mtime(&f_sim, old);

        let roots = HygieneRoots {
            data_dir: data_dir.clone(),
            cache_root: Some(cache_root.clone()),
            simulators_root: Some(sims),
            avds_root: None,
            home_dir: Some(home),
        };

        // Audit reports stale scratch, stale worktree (report-only), and stale sim (report-only).
        let report = audit_storage_hygiene(&roots, 30, now);
        assert_eq!(report.reclaimable_scratch_bytes, 256);
        assert!(
            report
                .items
                .iter()
                .any(|i| i.kind == HygieneItemKind::TempWorktree
                    && i.state == HygieneItemState::ReportOnly)
        );
        assert!(report.items.iter().any(
            |i| i.kind == HygieneItemKind::Simulator && i.state == HygieneItemState::ReportOnly
        ));

        // Dry-run deletes NOTHING.
        let preview = reclaim_stale_scratch(&roots, 30, false, now).unwrap();
        assert!(preview.dry_run);
        assert_eq!(preview.freed_bytes, 0);
        assert_eq!(preview.entries.len(), 1);
        assert!(old_scratch.exists());

        // Apply removes ONLY stale unlocked owned scratch entry; fresh, locked, worktree, sim, and data_dir stay intact!
        let applied = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
        assert!(!applied.dry_run);
        #[cfg(unix)]
        {
            assert_eq!(applied.freed_bytes, 256);
            assert!(!old_scratch.exists());
        }
        assert!(fresh_scratch.exists());
        assert!(locked_scratch.exists());
        assert!(old_wt.exists());
        assert!(old_sim.exists());
        assert!(data_dir.exists());
    }

    #[test]
    fn truncated_deep_scratch_dir_fails_closed_and_is_not_reclaimed() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data_dir = home.join(".goat2");
        let cache_root = home.join(".cache").join("goat2");
        let mut deep = cache_root.join("derived").join("deep-build");
        // Exceed MAX_AUDIT_DEPTH (8) so folder_facts sets truncated = true.
        for i in 0..10 {
            deep = deep.join(format!("d{i}"));
        }
        fs::create_dir_all(&deep).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        let leaf = deep.join("active.lock");
        fs::write(&leaf, b"1").unwrap();
        let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
        let roots = HygieneRoots {
            data_dir,
            cache_root: Some(cache_root.clone()),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home),
        };
        let report = audit_storage_hygiene(&roots, 30, now);
        assert_eq!(
            report.reclaimable_scratch_bytes, 0,
            "truncated deep folder must fail closed and never be marked reclaimable"
        );
        let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
        assert_eq!(res.freed_bytes, 0);
        assert!(leaf.exists());
    }

    #[test]
    fn refuses_reclaim_overlapping_live_data_dir_or_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data_dir = home.join(".goat2");
        fs::create_dir_all(data_dir.join("scratch")).unwrap();
        let roots = HygieneRoots {
            data_dir: data_dir.clone(),
            cache_root: Some(data_dir.clone()),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home.clone()),
        };
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 86_400);
        assert!(reclaim_stale_scratch(&roots, 30, true, now).is_err());
        assert!(validate_reclaim_root(&home, &roots).is_err());

        #[cfg(unix)]
        {
            let cache_root = home.join(".cache").join("goat2");
            let scratch = cache_root.join("scratch");
            fs::create_dir_all(&scratch).unwrap();
            let escape_target = tmp.path().join("outside-keep");
            fs::create_dir_all(&escape_target).unwrap();
            fs::write(escape_target.join("keep.txt"), b"important").unwrap();
            std::os::unix::fs::symlink(&escape_target, scratch.join("sneaky")).unwrap();
            let safe_roots = HygieneRoots {
                data_dir,
                cache_root: Some(cache_root),
                simulators_root: None,
                avds_root: None,
                home_dir: Some(home),
            };
            let res = reclaim_stale_scratch(&safe_roots, 30, true, now).unwrap();
            assert_eq!(res.freed_bytes, 0);
            assert!(escape_target.join("keep.txt").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn reclaim_refuses_and_restores_on_nested_symlink_dotlock_flock_and_fifo() {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data_dir = home.join(".goat2");
        let cache_root = home.join(".cache").join("goat2");
        let scratch = cache_root.join("scratch");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&scratch).unwrap();

        let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
        let old = SystemTime::now() - Duration::from_secs(10 * 86_400);

        // 1. Stale directory containing a nested symlink to an outside directory.
        let outside = tmp.path().join("outside-target");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("precious.txt"), b"keep").unwrap();
        let dir_with_link = scratch.join("with-nested-symlink");
        fs::create_dir_all(&dir_with_link).unwrap();
        fs::write(dir_with_link.join("data.bin"), vec![1u8; 64]).unwrap();
        set_mtime(&dir_with_link.join("data.bin"), old);
        std::os::unix::fs::symlink(&outside, dir_with_link.join("escape")).unwrap();

        // 2. Stale directory containing a leading-dot `.lock` file.
        let dir_with_dotlock = scratch.join("with-dotlock");
        fs::create_dir_all(&dir_with_dotlock).unwrap();
        fs::write(dir_with_dotlock.join("data.bin"), vec![2u8; 64]).unwrap();
        set_mtime(&dir_with_dotlock.join("data.bin"), old);
        fs::write(dir_with_dotlock.join(".lock"), b"1").unwrap();
        set_mtime(&dir_with_dotlock.join(".lock"), old);

        // 3. Stale directory containing a file held under an active OS flock.
        let dir_with_flock = scratch.join("with-flock");
        fs::create_dir_all(&dir_with_flock).unwrap();
        let locked_file_path = dir_with_flock.join("active.bin");
        fs::write(&locked_file_path, vec![3u8; 64]).unwrap();
        set_mtime(&locked_file_path, old);
        let locked_file = fs::File::open(&locked_file_path).unwrap();
        assert_eq!(
            unsafe { libc::flock(locked_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );

        // 4. Stale directory containing a FIFO special file.
        let dir_with_fifo = scratch.join("with-fifo");
        fs::create_dir_all(&dir_with_fifo).unwrap();
        fs::write(dir_with_fifo.join("data.bin"), vec![4u8; 64]).unwrap();
        set_mtime(&dir_with_fifo.join("data.bin"), old);
        let fifo_path = dir_with_fifo.join("pipe");
        let fifo_c = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);

        let roots = HygieneRoots {
            data_dir,
            cache_root: Some(cache_root),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home),
        };

        let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
        assert_eq!(
            res.freed_bytes, 0,
            "unsafe entries must not be deleted: {res:?}"
        );
        assert!(
            dir_with_link.join("data.bin").exists(),
            "nested-symlink dir must be restored"
        );
        assert!(outside.join("precious.txt").exists());
        assert!(
            dir_with_dotlock.join("data.bin").exists(),
            "dotlock dir must stay intact"
        );
        assert!(
            dir_with_flock.join("active.bin").exists(),
            "flocked dir must stay intact"
        );
        assert!(
            dir_with_fifo.join("data.bin").exists(),
            "fifo dir must be restored"
        );

        // No leftover quarantine entries in scratch/.
        for entry in fs::read_dir(&scratch).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(
                !name.starts_with(".goat2-reclaim-"),
                "quarantine entry leaked: {name}"
            );
        }

        drop(locked_file);
    }

    #[cfg(unix)]
    struct HookResetGuard;

    #[cfg(unix)]
    impl Drop for HookResetGuard {
        fn drop(&mut self) {
            TEST_PRE_RENAME_HOOK.with(|cell| *cell.borrow_mut() = None);
            TEST_POST_RENAME_HOOK.with(|cell| *cell.borrow_mut() = None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn post_quarantine_toctou_swap_and_concurrent_leaf_recreation_restore_non_destructively() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data_dir = home.join(".goat2");
        let cache_root = home.join(".cache").join("goat2");
        let scratch = cache_root.join("scratch");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&scratch).unwrap();

        let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
        let old = SystemTime::now() - Duration::from_secs(10 * 86_400);
        let fresh = now - Duration::from_secs(2 * 86_400);
        let roots = HygieneRoots {
            data_dir: data_dir.clone(),
            cache_root: Some(cache_root.clone()),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home.clone()),
        };

        // Case A: Pre-rename inode swap (entry replaced with a symlink right before renameat).
        let outside = tmp.path().join("outside-keep");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"outside").unwrap();
        let swap_dir = scratch.join("swap-target");
        fs::create_dir_all(&swap_dir).unwrap();
        fs::write(swap_dir.join("old.bin"), vec![1u8; 32]).unwrap();
        set_mtime(&swap_dir.join("old.bin"), old);

        {
            let _guard = HookResetGuard;
            let outside_clone = outside.clone();
            TEST_PRE_RENAME_HOOK.with(|cell| {
                *cell.borrow_mut() = Some(Box::new(move |sub_root, name| {
                    let target = sub_root.join(name);
                    let _ = fs::remove_dir_all(&target);
                    std::os::unix::fs::symlink(&outside_clone, &target).unwrap();
                }));
            });
            let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
            assert_eq!(res.freed_bytes, 0);
            assert_eq!(res.entries.len(), 1);
            assert_eq!(res.entries[0].outcome, "refused_unsafe");
            assert!(outside.join("keep.txt").exists());
            let meta = fs::symlink_metadata(&swap_dir).unwrap();
            assert!(
                meta.file_type().is_symlink(),
                "quarantined swapped symlink must be restored to original name"
            );
        }
        fs::remove_file(&swap_dir).unwrap();

        // Case B: Post-quarantine freshness mismatch + concurrent sibling recreation at original leaf.
        let raced_dir = scratch.join("raced-dir");
        fs::create_dir_all(&raced_dir).unwrap();
        fs::write(raced_dir.join("stale.bin"), b"original-quarantined").unwrap();
        set_mtime(&raced_dir.join("stale.bin"), old);

        {
            let _guard = HookResetGuard;
            TEST_POST_RENAME_HOOK.with(|cell| {
                *cell.borrow_mut() = Some(Box::new(move |sub_root, name, quarantine| {
                    // Mutate quarantined entry so post-quarantine freshness check rejects it.
                    let q_file = sub_root.join(quarantine).join("fresh.bin");
                    fs::write(&q_file, b"active-now").unwrap();
                    set_mtime(&q_file, fresh);
                    // Concurrently recreate a brand-new directory at the original leaf name.
                    let recreated = sub_root.join(name);
                    fs::create_dir_all(&recreated).unwrap();
                    fs::write(recreated.join("brand-new.txt"), b"do-not-clobber").unwrap();
                }));
            });
            let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
            assert_eq!(res.freed_bytes, 0);
            assert_eq!(res.entries.len(), 1);
            assert_eq!(res.entries[0].outcome, "refused_unsafe");
        }

        // Newly recreated leaf must remain intact with its new content.
        assert_eq!(
            fs::read(raced_dir.join("brand-new.txt")).unwrap(),
            b"do-not-clobber"
        );
        // Original refused entry must be preserved under `.storage-kept-*` with original content.
        let kept_dirs: Vec<PathBuf> = fs::read_dir(&scratch)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(".storage-kept-"))
            })
            .collect();
        assert_eq!(
            kept_dirs.len(),
            1,
            "expected 1 preserved .storage-kept-* dir"
        );
        assert_eq!(
            fs::read(kept_dirs[0].join("stale.bin")).unwrap(),
            b"original-quarantined"
        );

        // Subsequent audit and reclaim must skip `.storage-kept-*` and leave it untouched.
        let future_now = now + Duration::from_secs(120 * 86_400);
        let second = reclaim_stale_scratch(&roots, 30, true, future_now).unwrap();
        assert!(
            !second
                .entries
                .iter()
                .any(|e| e.name.starts_with(".storage-kept-")),
            "preserved .storage-kept-* entry must be skipped: {second:?}"
        );
        assert!(kept_dirs[0].join("stale.bin").exists());
    }

    #[cfg(unix)]
    #[test]
    fn verify_node_staleness_respects_renameat_root_ctime_and_rejects_fresh_descendant_ctime() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(200 * 86_400);
        let cutoff = Duration::from_secs(30 * 86_400);
        let stale = now - Duration::from_secs(45 * 86_400);
        let fresh = now - Duration::from_secs(5 * 86_400);
        let future = now + Duration::from_secs(60);

        // Depth 0: POSIX renameat sets `node_ctime = now`, while `node_mtime` and `pre_rename_ctime`
        // remain stale -> MUST PASS so real-time production reclaim works.
        assert!(verify_node_staleness(0, stale, now, stale, cutoff, now).is_ok());
        // Depth 0: fresh pre-rename ctime or future mtime -> MUST FAIL CLOSED.
        assert!(verify_node_staleness(0, stale, now, fresh, cutoff, now).is_err());
        assert!(verify_node_staleness(0, future, now, stale, cutoff, now).is_err());

        // Depth 1 (descendant): `cp -a` preserves old `node_mtime` but sets fresh `node_ctime`
        // -> MUST FAIL CLOSED.
        assert!(verify_node_staleness(1, stale, fresh, stale, cutoff, now).is_err());
        assert!(verify_node_staleness(1, stale, stale, stale, cutoff, now).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_openat2_errors_fail_closed_without_downgrade_and_restore_quarantined_entries() {
        use crate::storage_breakdown::unix::set_test_openat2_deny;

        struct Openat2Guard;
        impl Drop for Openat2Guard {
            fn drop(&mut self) {
                set_test_openat2_deny(&[], 0);
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data_dir = home.join(".goat2");
        let cache_root = home.join(".cache").join("goat2");
        let scratch = cache_root.join("scratch");
        let entry_dir = scratch.join("stale-bind-test");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&entry_dir).unwrap();

        let now = SystemTime::now() + Duration::from_secs(90 * 86_400);
        let old = SystemTime::now() - Duration::from_secs(10 * 86_400);
        let child = entry_dir.join("child.bin");
        fs::write(&child, vec![9u8; 48]).unwrap();
        set_mtime(&child, old);

        let roots = HygieneRoots {
            data_dir,
            cache_root: Some(cache_root),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home),
        };

        for errno in [libc::ENOSYS, libc::EXDEV, libc::EPERM] {
            for deny_name in [b"scratch".as_slice(), b"stale-bind-test", b"child.bin"] {
                let _guard = Openat2Guard;
                set_test_openat2_deny(&[deny_name], errno);
                let res = reclaim_stale_scratch(&roots, 30, true, now).unwrap();
                assert_eq!(
                    res.freed_bytes,
                    0,
                    "errno={errno} deny={:?} must fail closed: {res:?}",
                    String::from_utf8_lossy(deny_name)
                );
                assert!(
                    child.exists(),
                    "errno={errno} deny={:?} must restore/preserve child",
                    String::from_utf8_lossy(deny_name)
                );
                for ent in fs::read_dir(&scratch).unwrap().flatten() {
                    let n = ent.file_name().to_string_lossy().into_owned();
                    assert!(
                        !n.starts_with(".goat2-reclaim-"),
                        "quarantine leaked for errno={errno}: {n}"
                    );
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_dangling_cache_root_symlink_symlink_subroot_and_nested_goat2_ancestor() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data_dir = home.join(".goat2");
        fs::create_dir_all(&home).unwrap();

        let now = SystemTime::now() + Duration::from_secs(90 * 86_400);

        // 1. Dangling symlink cache_root fails fast instead of returning Ok.
        let dangling_cache = home.join("dangling-cache");
        std::os::unix::fs::symlink(tmp.path().join("does-not-exist"), &dangling_cache).unwrap();
        let dangling_roots = HygieneRoots {
            data_dir: data_dir.clone(),
            cache_root: Some(dangling_cache),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home.clone()),
        };
        assert!(reclaim_stale_scratch(&dangling_roots, 30, false, now).is_err());

        // 2. Deeply nested path inside a `.goat2*` ancestor is rejected by validate_reclaim_root.
        let nested_goat2 = tmp
            .path()
            .join(".goat2-prod")
            .join("a")
            .join("b")
            .join("scratch");
        fs::create_dir_all(&nested_goat2).unwrap();
        let safe_roots = HygieneRoots {
            data_dir: data_dir.clone(),
            cache_root: None,
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home.clone()),
        };
        assert!(validate_reclaim_root(&nested_goat2, &safe_roots).is_err());

        // 3. Symlink `scratch/` sub-root fails closed.
        let cache_root = home.join(".cache").join("goat2");
        fs::create_dir_all(&cache_root).unwrap();
        let outside = tmp.path().join("outside-scratch");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"precious").unwrap();
        std::os::unix::fs::symlink(&outside, cache_root.join("scratch")).unwrap();
        let sub_roots = HygieneRoots {
            data_dir,
            cache_root: Some(cache_root),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home),
        };
        let res = reclaim_stale_scratch(&sub_roots, 30, true, now).unwrap();
        assert_eq!(res.freed_bytes, 0);
        assert!(outside.join("keep.txt").exists());
    }
}
