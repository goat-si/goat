//! The read-only audit: what is stale, what is only reported, and what is never touched.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use super::{
    HygieneCandidate, HygieneItemKind, HygieneItemState, HygieneRoots, MAX_HYGIENE_ENTRIES,
    MAX_HYGIENE_VERIFY_TIMEOUT, StorageHygieneReport,
};
use crate::device_audit::{
    DeviceVerdict, classify_avd_with_days, classify_simulator_with_days, folder_facts_with_limits,
    read_avds, read_simulator_entries,
};
use crate::storage_breakdown::is_protected_artifact_name;

const MAX_HYGIENE_AUDIT_DEPTH: usize = 8;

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

/// The metadata of `path` when it is a folder itself; a link is counted and never followed.
fn real_dir(path: &Path, skipped_symlinks: &mut u32) -> Option<fs::Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        *skipped_symlinks += 1;
    }
    meta.is_dir().then_some(meta)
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
    if real_dir(root, skipped_symlinks).is_none() {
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
    if real_dir(root, skipped_symlinks).is_none() {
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
        if real_dir(&proj_path, skipped_symlinks).is_none() {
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
            let Some(wm) = real_dir(&wt_path, skipped_symlinks) else {
                continue;
            };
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
