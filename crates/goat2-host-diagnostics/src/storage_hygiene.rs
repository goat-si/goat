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
//! - On Unix, deletion is anchored to a root directory fd opened with `O_RDONLY | O_DIRECTORY |
//!   O_NOFOLLOW | O_CLOEXEC`, quarantines the entry via `renameat` inside the same root fd,
//!   verifies same-device regular/dir metadata via `fstatat`/`fstat`, and unlinks bottom-up with
//!   `unlinkat` (never plain `remove_dir_all(path)`). Off Unix, deletion fails closed (report-only).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::device_audit::{
    DeviceVerdict, classify_avd_with_days, classify_simulator_with_days, folder_facts_with_limits,
    read_avds, read_simulator_entries,
};

pub const DEFAULT_HYGIENE_AGE_DAYS: u32 = 30;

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
        if name.starts_with(".goat2-reclaim-") {
            continue;
        }
        let (bytes, newest, locked, truncated) = if meta.is_dir() {
            // Include directory mtimes and Unix ctime so freshly copied trees (`cp -a` preserving
            // old file mtimes) are never misclassified as stale.
            let facts = folder_facts_with_limits(
                &path,
                8,
                20_000,
                Instant::now() + Duration::from_secs(2),
                true,
            );
            let newest = facts.newest.or_else(|| meta.modified().ok());
            (facts.bytes, newest, facts.locked, facts.truncated)
        } else if meta.is_file() {
            (
                meta.len(),
                meta.modified().ok(),
                path.extension().and_then(|e| e.to_str()) == Some("lock"),
                false,
            )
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

    if let Ok(canon_data) = fs::canonicalize(&roots.data_dir)
        && overlaps(&canonical, &canon_data)
    {
        return Err("refusing reclaim root overlapping live GOAT data directory".to_owned());
    }
    if overlaps(&canonical, &roots.data_dir) {
        return Err("refusing reclaim root overlapping live GOAT data directory".to_owned());
    }
    let homes = roots.home_dir.iter().cloned();
    #[cfg(windows)]
    let homes = homes.chain(goat2_engine_api::home::protected_homes());
    for home in homes {
        let canon_home = fs::canonicalize(&home).unwrap_or(home);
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
    // Also reject any target whose own leaf or direct parent is a `.goat2*` live data dir.
    if canonical
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with(".goat2"))
        || canonical
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n.to_string_lossy().starts_with(".goat2"))
    {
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

    // Validate cache_root itself before touching anything (even for dry-run so unsafe roots fail fast).
    if cache_root.exists() {
        validate_reclaim_root(cache_root, roots)?;
    }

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

        let sub_name = match item.kind {
            HygieneItemKind::ScratchCache => "scratch",
            HygieneItemKind::DerivedCache => "derived",
            _ => continue,
        };
        let sub_root = cache_root.join(sub_name);
        let validated_root = match validate_reclaim_root(&sub_root, roots) {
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

        match remove_entry_confined(&validated_root, &item.name) {
            Ok(()) => {
                freed_bytes = freed_bytes.saturating_add(item.bytes);
                entries.push(HygieneReclaimEntry {
                    kind: item.kind,
                    name: item.name,
                    path: item.path,
                    bytes: item.bytes,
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
fn remove_entry_confined(_root: &Path, _entry_name: &str) -> Result<(), (&'static str, String)> {
    Err((
        "refused_unsupported_platform",
        "dirfd-confined reclaim is only supported on Unix; remove manually after review".to_owned(),
    ))
}

#[cfg(unix)]
fn remove_entry_confined(root: &Path, entry_name: &str) -> Result<(), (&'static str, String)> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    if entry_name.is_empty()
        || entry_name == "."
        || entry_name == ".."
        || entry_name.contains('/')
        || entry_name.contains('\0')
    {
        return Err(("refused_unsafe", "invalid entry name".to_owned()));
    }

    let root_c = CString::new(root.as_os_str().as_bytes())
        .map_err(|_| ("refused_unsafe", "invalid root path".to_owned()))?;
    let name_c = CString::new(entry_name.as_bytes())
        .map_err(|_| ("refused_unsafe", "invalid entry name".to_owned()))?;

    // Open root directory with O_NOFOLLOW | O_DIRECTORY so a symlink swap on the root fails closed.
    let raw_root = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw_root < 0 {
        return Err((
            "refused_unsafe",
            format!(
                "cannot open root no-follow: {}",
                std::io::Error::last_os_error()
            ),
        ));
    }
    let root_fd = unsafe { OwnedFd::from_raw_fd(raw_root) };

    let mut root_st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(root_fd.as_raw_fd(), &mut root_st) } != 0 {
        return Err((
            "refused_unsafe",
            format!("fstat root failed: {}", std::io::Error::last_os_error()),
        ));
    }

    // Re-verify child without following symlinks and require same device.
    let mut child_st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            root_fd.as_raw_fd(),
            name_c.as_ptr(),
            &mut child_st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err((
            "skipped_missing",
            format!("entry unavailable: {}", std::io::Error::last_os_error()),
        ));
    }
    let ftype = child_st.st_mode & libc::S_IFMT;
    if ftype == libc::S_IFLNK {
        return Err((
            "refused_unsafe",
            "refusing to delete symlink entry".to_owned(),
        ));
    }
    if child_st.st_dev != root_st.st_dev {
        return Err(("refused_unsafe", "refusing cross-device entry".to_owned()));
    }

    // Quarantine inside the exact same root_fd via renameat before removing.
    let quarantine = format!(
        ".goat2-reclaim-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let quarantine_c = CString::new(quarantine.as_bytes())
        .map_err(|_| ("failed", "quarantine name error".to_owned()))?;
    if unsafe {
        libc::renameat(
            root_fd.as_raw_fd(),
            name_c.as_ptr(),
            root_fd.as_raw_fd(),
            quarantine_c.as_ptr(),
        )
    } != 0
    {
        return Err((
            "failed",
            format!(
                "quarantine rename failed: {}",
                std::io::Error::last_os_error()
            ),
        ));
    }

    if ftype == libc::S_IFDIR {
        remove_dir_fd_recursive(root_fd.as_raw_fd(), &quarantine_c, root_st.st_dev, 0)
    } else if unsafe { libc::unlinkat(root_fd.as_raw_fd(), quarantine_c.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err((
            "failed",
            format!("unlinkat file failed: {}", std::io::Error::last_os_error()),
        ))
    }
}

#[cfg(unix)]
fn remove_dir_fd_recursive(
    parent_fd: libc::c_int,
    name: &std::ffi::CStr,
    expected_dev: libc::dev_t,
    depth: usize,
) -> Result<(), (&'static str, String)> {
    use std::ffi::CStr;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    if depth > 32 {
        return Err(("refused_unsafe", "directory depth cap exceeded".to_owned()));
    }

    let raw_dir = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw_dir < 0 {
        return Err((
            "failed",
            format!("openat dir failed: {}", std::io::Error::last_os_error()),
        ));
    }
    let dir_fd = unsafe { OwnedFd::from_raw_fd(raw_dir) };
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(dir_fd.as_raw_fd(), &mut st) } != 0 || st.st_dev != expected_dev {
        return Err((
            "refused_unsafe",
            "cross-device directory refused".to_owned(),
        ));
    }

    let dup_fd = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(("failed", "fcntl F_DUPFD_CLOEXEC failed".to_owned()));
    }
    let stream = unsafe { libc::fdopendir(dup_fd) };
    if stream.is_null() {
        unsafe { libc::close(dup_fd) };
        return Err(("failed", "fdopendir failed".to_owned()));
    }

    let mut children = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            break;
        }
        let cname = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        let bytes = cname.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        children.push(cname.to_owned());
    }
    unsafe { libc::closedir(stream) };

    for child in children {
        let mut cst: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::fstatat(
                dir_fd.as_raw_fd(),
                child.as_ptr(),
                &mut cst,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            continue;
        }
        if (cst.st_mode & libc::S_IFMT) == libc::S_IFDIR {
            if cst.st_dev != expected_dev {
                return Err(("refused_unsafe", "cross-device child refused".to_owned()));
            }
            remove_dir_fd_recursive(dir_fd.as_raw_fd(), &child, expected_dev, depth + 1)?;
        } else if unsafe { libc::unlinkat(dir_fd.as_raw_fd(), child.as_ptr(), 0) } != 0 {
            return Err((
                "failed",
                format!("unlinkat child failed: {}", std::io::Error::last_os_error()),
            ));
        }
    }

    drop(dir_fd);
    if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
        return Err((
            "failed",
            format!("unlinkat dir failed: {}", std::io::Error::last_os_error()),
        ));
    }
    Ok(())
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
}
