//! Report-only count of simulator and emulator bytes unused for more than 30 days.
//! This module never deletes a file and never runs a developer-tool shim.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

pub const DEVICE_UNUSED_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);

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

pub struct SimRow {
    pub name: String,
    pub shutdown: bool,
    pub last_booted_at: Option<SystemTime>,
    pub bytes: u64,
}

pub struct AvdRow {
    pub name: String,
    pub locked: bool,
    pub newest: Option<SystemTime>,
    pub bytes: u64,
}

pub fn classify_simulator(row: &SimRow, now: SystemTime) -> DeviceVerdict {
    if row.name.starts_with("GOAT Dev") {
        return DeviceVerdict::Protected;
    }
    if !row.shutdown {
        return DeviceVerdict::InUse;
    }
    let Some(at) = row.last_booted_at else {
        return DeviceVerdict::Unknown;
    };
    match now.duration_since(at) {
        Ok(age) if age > DEVICE_UNUSED_AFTER => DeviceVerdict::Reclaimable { bytes: row.bytes },
        _ => DeviceVerdict::Fresh,
    }
}

pub fn classify_avd(row: &AvdRow, now: SystemTime) -> DeviceVerdict {
    if row.name == "goat-dev" {
        return DeviceVerdict::Protected;
    }
    if row.locked {
        return DeviceVerdict::InUse;
    }
    let Some(at) = row.newest else {
        return DeviceVerdict::Unknown;
    };
    match now.duration_since(at) {
        Ok(age) if age > DEVICE_UNUSED_AFTER => DeviceVerdict::Reclaimable { bytes: row.bytes },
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
/// The newest file time is the last use. Missing roots yield an empty list.
pub fn read_avds(root: &Path) -> Vec<AvdRow> {
    let mut rows = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return rows;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("avd") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        let (bytes, newest, locked) = folder_facts(&path);
        rows.push(AvdRow {
            name,
            locked,
            newest,
            bytes,
        });
    }
    rows
}

/// Reads one subdirectory per simulator under a CoreSimulator Devices directory.
/// The name comes from device.plist when present. Last use is the newest file time.
/// A lock file marks the simulator in use. A missing directory yields an empty list.
/// This never starts a developer-tool process.
pub fn read_simulators(root: &Path) -> Vec<SimRow> {
    let mut rows = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return rows;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let (bytes, newest, locked) = folder_facts(&path);
        let name = plist_name(&path.join("device.plist")).unwrap_or_default();
        rows.push(SimRow {
            name,
            shutdown: !locked,
            last_booted_at: newest,
            bytes,
        });
    }
    rows
}

fn plist_name(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let key = text.find("<key>name</key>")?;
    let rest = &text[key..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")? + start;
    Some(rest[start..end].trim().to_owned())
}

fn folder_facts(path: &Path) -> (u64, Option<SystemTime>, bool) {
    let mut bytes = 0u64;
    let mut newest = None;
    let mut locked = false;
    let Ok(entries) = fs::read_dir(path) else {
        return (0, None, false);
    };
    for entry in entries.flatten() {
        let child = entry.path();
        let Ok(meta) = fs::symlink_metadata(&child) else {
            continue;
        };
        if child.extension().and_then(|ext| ext.to_str()) == Some("lock") {
            locked = true;
        }
        if meta.is_file() {
            bytes = bytes.saturating_add(meta.len());
            if let Ok(modified) = meta.modified() {
                newest = Some(newest.map_or(modified, |cur: SystemTime| cur.max(modified)));
            }
        }
    }
    (bytes, newest, locked)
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
    fn simulator_folder_uses_the_plist_name_and_is_not_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let device = dir.path().join("UDID");
        fs::create_dir(&device).unwrap();
        let plist = device.join("device.plist");
        fs::write(&plist, "<key>name</key><string>GOAT Dev iPhone</string>").unwrap();
        fs::write(device.join("data"), b"abc").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
        filetime_set(&plist, old).unwrap();
        filetime_set(&device.join("data"), old).unwrap();
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(40 * 24 * 60 * 60);
        let rows = read_simulators(dir.path());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "GOAT Dev iPhone");
        let report = audit(&rows, &[], now);
        assert_eq!(report.protected, 1);
        assert_eq!(report.reclaimable_bytes, 0);
        assert!(plist.exists());
    }
}
