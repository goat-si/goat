//! Report-only count of simulator and emulator bytes unused for more than 30 days.
//! This module never deletes a file and never runs a developer-tool shim.
//!
//! Safety & bounds:
//! - Skips symlinks at top level and at every recursive step (`symlink_metadata`).
//! - Bounds recursive folder scans by depth, entry count, and wall-clock deadline.
//! - Caps `device.plist` reads at 64 KiB (with `O_NOFOLLOW` on Unix) and checks CoreSimulator's
//!   `<key>state</key><integer>3</integer>` booted state in addition to lock files.

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

pub const DEVICE_UNUSED_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MAX_AUDIT_DEPTH: usize = 8;
const MAX_AUDIT_ENTRIES: usize = 20_000;
const MAX_AUDIT_TIME: Duration = Duration::from_secs(2);
const MAX_PLIST_BYTES: u64 = 64 * 1024;
const CORESIM_STATE_BOOTED: i64 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStorageAudit {
    pub unused_after_days: u32,
    pub simulators_unused: u32,
    pub emulators_unused: u32,
    pub protected: u32,
    pub reclaimable_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceVerdict {
    Reclaimable { bytes: u64 },
    Protected,
    InUse,
    Fresh,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct SimRow {
    pub name: String,
    pub shutdown: bool,
    pub last_booted_at: Option<SystemTime>,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct SimEntry {
    pub udid: String,
    pub row: SimRow,
}

#[derive(Debug, Clone)]
pub struct AvdRow {
    pub name: String,
    pub locked: bool,
    pub newest: Option<SystemTime>,
    pub bytes: u64,
}

pub fn classify_simulator(row: &SimRow, now: SystemTime) -> DeviceVerdict {
    classify_simulator_with_days(row, now, 30)
}

pub fn classify_simulator_with_days(
    row: &SimRow,
    now: SystemTime,
    unused_after_days: u32,
) -> DeviceVerdict {
    if row.name.starts_with("GOAT Dev") {
        return DeviceVerdict::Protected;
    }
    if !row.shutdown {
        return DeviceVerdict::InUse;
    }
    let Some(at) = row.last_booted_at else {
        return DeviceVerdict::Unknown;
    };
    let cutoff = Duration::from_secs(u64::from(unused_after_days.max(1)) * 24 * 60 * 60);
    match now.duration_since(at) {
        Ok(age) if age > cutoff => DeviceVerdict::Reclaimable { bytes: row.bytes },
        _ => DeviceVerdict::Fresh,
    }
}

pub fn classify_avd(row: &AvdRow, now: SystemTime) -> DeviceVerdict {
    classify_avd_with_days(row, now, 30)
}

pub fn classify_avd_with_days(
    row: &AvdRow,
    now: SystemTime,
    unused_after_days: u32,
) -> DeviceVerdict {
    if row.name == "goat-dev" {
        return DeviceVerdict::Protected;
    }
    if row.locked {
        return DeviceVerdict::InUse;
    }
    let Some(at) = row.newest else {
        return DeviceVerdict::Unknown;
    };
    let cutoff = Duration::from_secs(u64::from(unused_after_days.max(1)) * 24 * 60 * 60);
    match now.duration_since(at) {
        Ok(age) if age > cutoff => DeviceVerdict::Reclaimable { bytes: row.bytes },
        _ => DeviceVerdict::Fresh,
    }
}

pub fn audit(simulators: &[SimRow], avds: &[AvdRow], now: SystemTime) -> DeviceStorageAudit {
    let mut report = DeviceStorageAudit {
        unused_after_days: 30,
        simulators_unused: 0,
        emulators_unused: 0,
        protected: 0,
        reclaimable_bytes: 0,
    };
    for row in simulators {
        fold(&mut report, true, classify_simulator(row, now));
    }
    for row in avds {
        fold(&mut report, false, classify_avd(row, now));
    }
    report
}

fn fold(report: &mut DeviceStorageAudit, simulator: bool, verdict: DeviceVerdict) {
    match verdict {
        DeviceVerdict::Reclaimable { bytes } => {
            if simulator {
                report.simulators_unused += 1;
            } else {
                report.emulators_unused += 1;
            }
            report.reclaimable_bytes = report.reclaimable_bytes.saturating_add(bytes);
        }
        DeviceVerdict::Protected => report.protected += 1,
        DeviceVerdict::InUse | DeviceVerdict::Fresh | DeviceVerdict::Unknown => {}
    }
}

/// Reads an AVD root (`*.avd` folders). A `*.lock` entry marks the folder in use.
/// The newest file time is the last use. Missing roots yield an empty list. Symlinks are skipped.
pub fn read_avds(root: &Path) -> Vec<AvdRow> {
    let mut rows = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return rows;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("avd") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        let facts = folder_facts(&path);
        rows.push(AvdRow {
            name,
            locked: facts.locked,
            newest: facts.newest,
            bytes: facts.bytes,
        });
    }
    rows
}

/// Reads one subdirectory per simulator under a CoreSimulator Devices directory, including its
/// directory name (`udid`). Never follows symlinks and never starts a developer-tool process.
pub fn read_simulator_entries(root: &Path) -> Vec<SimEntry> {
    let mut rows = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return rows;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        let udid = entry.file_name().to_string_lossy().into_owned();
        let facts = folder_facts(&path);
        let plist_text = read_plist_bounded(&path.join("device.plist"));
        let name = plist_text
            .as_deref()
            .and_then(plist_name_from_str)
            .unwrap_or_default();
        let booted = plist_text
            .as_deref()
            .and_then(plist_state_from_str)
            .is_some_and(|st| st == CORESIM_STATE_BOOTED);
        rows.push(SimEntry {
            udid,
            row: SimRow {
                name,
                shutdown: !facts.locked && !booted,
                last_booted_at: facts.newest,
                bytes: facts.bytes,
            },
        });
    }
    rows
}

/// Reads one subdirectory per simulator under a CoreSimulator Devices directory.
/// The name and booted state come from `device.plist` when present. Last use is the newest file
/// time. A lock file or booted state marks the simulator in use. Never follows symlinks.
pub fn read_simulators(root: &Path) -> Vec<SimRow> {
    read_simulator_entries(root)
        .into_iter()
        .map(|entry| entry.row)
        .collect()
}

fn read_plist_bounded(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_PLIST_BYTES {
        return None;
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let file = opts.open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_PLIST_BYTES + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > MAX_PLIST_BYTES {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn plist_name_from_str(text: &str) -> Option<String> {
    let key = text.find("<key>name</key>")?;
    let rest = &text[key..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")? + start;
    Some(rest[start..end].trim().to_owned())
}

fn plist_state_from_str(text: &str) -> Option<i64> {
    let key = text.find("<key>state</key>")?;
    let rest = &text[key..];
    let start = rest.find("<integer>")? + "<integer>".len();
    let end = rest[start..].find("</integer>")? + start;
    rest[start..end].trim().parse::<i64>().ok()
}

/// Outcome of a bounded, symlink-skipping recursive walk.
/// `truncated == true` means depth, entry count, or deadline was hit, so callers making deletion
/// decisions MUST fail closed and treat the folder as active/unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FolderFacts {
    pub bytes: u64,
    pub newest: Option<SystemTime>,
    pub locked: bool,
    pub truncated: bool,
}

fn newest_stamp(meta: &fs::Metadata, include_ctime: bool) -> Option<SystemTime> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut best = meta.modified().ok();
    #[cfg(unix)]
    if include_ctime {
        use std::os::unix::fs::MetadataExt;
        if meta.ctime() > 0 {
            let ct = SystemTime::UNIX_EPOCH + Duration::from_secs(meta.ctime() as u64);
            best = Some(best.map_or(ct, |cur| cur.max(ct)));
        }
    }
    #[cfg(not(unix))]
    let _ = include_ctime;
    best
}

pub(crate) fn folder_facts(root: &Path) -> FolderFacts {
    folder_facts_with_limits(
        root,
        MAX_AUDIT_DEPTH,
        MAX_AUDIT_ENTRIES,
        Instant::now() + MAX_AUDIT_TIME,
        false,
    )
}

pub(crate) fn folder_facts_with_limits(
    root: &Path,
    max_depth: usize,
    max_entries: usize,
    deadline: Instant,
    include_dir_and_ctime: bool,
) -> FolderFacts {
    let mut bytes = 0u64;
    let mut newest: Option<SystemTime> = if include_dir_and_ctime {
        fs::symlink_metadata(root)
            .ok()
            .and_then(|m| newest_stamp(&m, true))
    } else {
        None
    };
    let mut locked = false;
    let mut truncated = false;
    let mut visited = 0usize;

    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if visited >= max_entries || Instant::now() >= deadline {
            truncated = true;
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if visited >= max_entries || Instant::now() >= deadline {
                truncated = true;
                break;
            }
            visited += 1;
            let child = entry.path();
            let Ok(meta) = fs::symlink_metadata(&child) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if child.extension().and_then(|ext| ext.to_str()) == Some("lock") {
                locked = true;
            }
            if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
                if let Some(stamp) = newest_stamp(&meta, include_dir_and_ctime) {
                    newest = Some(newest.map_or(stamp, |cur| cur.max(stamp)));
                }
            } else if meta.is_dir() {
                if include_dir_and_ctime && let Some(stamp) = newest_stamp(&meta, true) {
                    newest = Some(newest.map_or(stamp, |cur| cur.max(stamp)));
                }
                if depth < max_depth {
                    stack.push((child, depth + 1));
                } else {
                    truncated = true;
                }
            }
        }
    }
    FolderFacts {
        bytes,
        newest,
        locked,
        truncated,
    }
}

/// Confirms a scan does not remove anything under `root`.
pub fn audit_tree_keeps_files(root: &Path, now: SystemTime) -> (DeviceStorageAudit, Vec<PathBuf>) {
    let before = list_files(root);
    let report = audit(&[], &read_avds(root), now);
    let after = list_files(root);
    debug_assert_eq!(before, after);
    (report, after)
}

fn list_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        out.push(entry.path());
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ago(now: SystemTime, days: u64) -> SystemTime {
        now.checked_sub(Duration::from_secs(days * 24 * 60 * 60))
            .unwrap()
    }

    #[test]
    fn reports_old_devices_and_keeps_protected_and_live_ones() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 24 * 60 * 60);
        let sims = vec![
            SimRow {
                name: "Old Phone".into(),
                shutdown: true,
                last_booted_at: Some(ago(now, 31)),
                bytes: 100,
            },
            SimRow {
                name: "GOAT Dev iPhone".into(),
                shutdown: true,
                last_booted_at: Some(ago(now, 400)),
                bytes: 9,
            },
            SimRow {
                name: "Recent".into(),
                shutdown: true,
                last_booted_at: Some(ago(now, 2)),
                bytes: 50,
            },
            SimRow {
                name: "Booted".into(),
                shutdown: false,
                last_booted_at: Some(ago(now, 40)),
                bytes: 70,
            },
            SimRow {
                name: "No stamp".into(),
                shutdown: true,
                last_booted_at: None,
                bytes: 80,
            },
        ];
        let avds = vec![
            AvdRow {
                name: "old".into(),
                locked: false,
                newest: Some(ago(now, 31)),
                bytes: 40,
            },
            AvdRow {
                name: "goat-dev".into(),
                locked: false,
                newest: Some(ago(now, 400)),
                bytes: 5,
            },
            AvdRow {
                name: "locked".into(),
                locked: true,
                newest: Some(ago(now, 90)),
                bytes: 60,
            },
        ];
        let report = audit(&sims, &avds, now);
        assert_eq!(report.simulators_unused, 1);
        assert_eq!(report.emulators_unused, 1);
        assert_eq!(report.protected, 2);
        assert_eq!(report.reclaimable_bytes, 140);
    }

    #[test]
    fn folder_scan_does_not_delete() {
        let dir = tempfile::tempdir().unwrap();
        let avd = dir.path().join("old.avd");
        fs::create_dir(&avd).unwrap();
        let file = avd.join("config.ini");
        fs::write(&file, b"x").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
        let _ = filetime_set(&file, old);
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(40 * 24 * 60 * 60);
        let (report, files) = audit_tree_keeps_files(dir.path(), now);
        assert!(files.iter().any(|p| p.ends_with("old.avd")));
        assert!(file.exists());
        assert_eq!(report.emulators_unused, 1);
    }

    fn filetime_set(path: &Path, when: SystemTime) -> std::io::Result<()> {
        let file = fs::File::options().write(true).open(path)?;
        file.set_modified(when)
    }

    #[test]
    fn simulator_folder_uses_plist_name_booted_state_recursive_bytes_and_skips_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.bin"), vec![1u8; 5000]).unwrap();

        let device = dir.path().join("UDID-1");
        fs::create_dir_all(device.join("data").join("Library")).unwrap();
        let plist = device.join("device.plist");
        fs::write(
            &plist,
            "<key>name</key><string>Old Phone</string><key>state</key><integer>1</integer>",
        )
        .unwrap();
        let nested = device.join("data").join("Library").join("payload.bin");
        fs::write(&nested, vec![0u8; 128]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), device.join("data").join("escape")).unwrap();

        let booted_dev = dir.path().join("UDID-BOOTED");
        fs::create_dir_all(&booted_dev).unwrap();
        fs::write(
            booted_dev.join("device.plist"),
            "<key>name</key><string>Booted Sim</string><key>state</key><integer>3</integer>",
        )
        .unwrap();

        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
        filetime_set(&plist, old).unwrap();
        filetime_set(&nested, old).unwrap();
        filetime_set(&booted_dev.join("device.plist"), old).unwrap();

        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(40 * 24 * 60 * 60);
        let entries = read_simulator_entries(dir.path());
        assert_eq!(entries.len(), 2);

        let old_sim = entries.iter().find(|e| e.udid == "UDID-1").unwrap();
        assert_eq!(old_sim.row.name, "Old Phone");
        assert!(old_sim.row.shutdown);
        // Includes nested 128-byte file + plist, NOT the 5000-byte symlinked outside file.
        assert!(old_sim.row.bytes >= 128 && old_sim.row.bytes < 1000);

        let booted_sim = entries.iter().find(|e| e.udid == "UDID-BOOTED").unwrap();
        assert!(
            !booted_sim.row.shutdown,
            "CoreSimulator state=3 must be treated as booted"
        );

        let rows: Vec<SimRow> = entries.into_iter().map(|e| e.row).collect();
        let report = audit(&rows, &[], now);
        assert_eq!(report.simulators_unused, 1);
        assert!(plist.exists());
    }
}
