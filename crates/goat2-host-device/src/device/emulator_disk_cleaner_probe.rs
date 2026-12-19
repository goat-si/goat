//! Reading platform state for the unused device cleaner: the Simulator tool's JSON device list,
//! the AVD tool's `list avd` report, adb's device list, emulator console replies, RFC 3339
//! timestamps and AVD folders, plus the real tool runner. Parsers fail the whole list on anything
//! unexpected.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::super::actions::run_direct_command;
use super::super::android_env::{AndroidTool, discover_android_sdk};
use super::{
    AvdFolderSnapshot, AvdFolderView, CleanupTool, CleanupToolRunner, MAX_AVD_FOLDER_ENTRIES,
    TOOL_TIMEOUT, ToolOutput,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SimulatorRow {
    pub(super) udid: String,
    pub(super) name: String,
    pub(super) state: String,
    pub(super) last_booted_at: Option<String>,
}

#[derive(serde::Deserialize)]
struct SimulatorRowWire {
    udid: String,
    name: String,
    state: String,
    #[serde(rename = "lastBootedAt", default)]
    last_booted_at: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct SimulatorListWire {
    devices: BTreeMap<String, Vec<SimulatorRowWire>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AvdRow {
    pub(super) name: String,
    pub(super) folder: PathBuf,
    /// False for rows under the AVD tool's "could not be loaded" heading.
    pub(super) loadable: bool,
}

/// AVD names the AVD tool accepts; anything else is never passed to a delete.
pub(super) fn valid_avd_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The device rows of the Simulator tool's JSON device list. A row without a UDID, name or state,
/// or a UDID listed twice, fails the whole list.
pub(super) fn parse_simulator_list(stdout: &str) -> Result<Vec<SimulatorRow>, String> {
    let list: SimulatorListWire =
        serde_json::from_str(stdout).map_err(|err| format!("unreadable device list: {err}"))?;
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for wire in list.devices.into_values().flatten() {
        if !seen.insert(wire.udid.clone()) {
            return Err(format!("device {} is listed twice", wire.udid));
        }
        rows.push(SimulatorRow {
            udid: wire.udid,
            name: wire.name,
            state: wire.state,
            last_booted_at: wire
                .last_booted_at
                .as_ref()
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        });
    }
    Ok(rows)
}

/// The AVD tool's `list avd` report: `Name:` starts a row, `Path:` gives its folder. A row
/// without an absolute folder or a name listed twice fails the whole list.
pub(super) fn parse_avd_list(stdout: &str) -> Result<Vec<AvdRow>, String> {
    let mut rows: Vec<AvdRow> = Vec::new();
    let mut pending: Option<String> = None;
    let mut loadable = true;
    for line in stdout.lines().map(str::trim) {
        if line.starts_with("The following Android Virtual Devices could not be loaded") {
            if let Some(name) = pending.take() {
                return Err(format!("AVD {name} has no folder"));
            }
            loadable = false;
        } else if let Some(name) = line.strip_prefix("Name:") {
            if let Some(previous) = pending.replace(name.trim().to_owned()) {
                return Err(format!("AVD {previous} has no folder"));
            }
        } else if let Some(path) = line.strip_prefix("Path:") {
            let Some(name) = pending.take() else {
                return Err("folder listed without an AVD name".to_owned());
            };
            let folder = PathBuf::from(path.trim());
            if !folder.is_absolute() {
                return Err(format!("AVD {name} has a relative folder"));
            }
            if rows.iter().any(|r| r.name == name) {
                return Err(format!("AVD {name} is listed twice"));
            }
            rows.push(AvdRow {
                name,
                folder,
                loadable,
            });
        }
    }
    if let Some(name) = pending {
        return Err(format!("AVD {name} has no folder"));
    }
    Ok(rows)
}

/// The AVD name in an emulator console reply (`<name>` then `OK`). A `KO` reply or no name fails.
pub(super) fn parse_emu_avd_name(stdout: &str) -> Result<String, String> {
    let lines: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.iter().any(|l| l.starts_with("KO")) {
        return Err("the emulator console refused the request".to_owned());
    }
    lines
        .into_iter()
        .find(|l| *l != "OK")
        .filter(|name| valid_avd_name(name))
        .map(str::to_owned)
        .ok_or_else(|| "the emulator console returned no AVD name".to_owned())
}

/// Connection states adb prints after a serial. Any other state fails the listing.
const ADB_STATES: [&str; 10] = [
    "device",
    "offline",
    "unauthorized",
    "authorizing",
    "connecting",
    "bootloader",
    "recovery",
    "rescue",
    "sideload",
    "host",
];
/// `key:value` fields adb adds in its long listing.
const ADB_LONG_FIELDS: [&str; 5] = ["usb", "product", "model", "device", "transport_id"];
const ADB_HEADER: &str = "List of devices attached";

/// Every serial in an `adb devices` listing, read strictly so a truncated or unexpected listing can
/// never pass for "no emulator is running". Before the `List of devices attached` header only adb's
/// own `* daemon ...` start-up lines may appear; the header is required; after it every line up to
/// the blank line adb prints at the end of the list must be a serial, a known state and nothing else (or long-listing
/// `key:value` fields, or adb's `no permissions ...` note). That terminating blank line is the only proof the
/// listing is complete: output cut right after the header or after a device line would otherwise read as fewer
/// running emulators. A listing without it, or with text after it, fails the whole listing.
///
/// The shared `android_adb::parse_adb_devices_l` stays lenient for device listings; only the
/// cleaner needs a listing that proves what is running.
pub(super) fn parse_adb_serials_strict(stdout: &str) -> Result<Vec<String>, String> {
    enum Part {
        BeforeHeader,
        List,
        Ended,
    }
    let mut part = Part::BeforeHeader;
    let mut serials = Vec::new();
    for line in stdout.lines().map(str::trim) {
        match part {
            Part::BeforeHeader if line.is_empty() || line.starts_with("* daemon ") => {}
            Part::BeforeHeader if line == ADB_HEADER => part = Part::List,
            Part::BeforeHeader => {
                return Err(format!(
                    "unexpected line before the device list: {}",
                    excerpt(line)
                ));
            }
            Part::List if line.is_empty() => part = Part::Ended,
            Part::List => serials.push(parse_adb_line(line)?),
            Part::Ended if line.is_empty() => {}
            Part::Ended => {
                return Err(format!(
                    "unexpected line after the device list: {}",
                    excerpt(line)
                ));
            }
        }
    }
    match part {
        Part::BeforeHeader => Err("the device list header is missing".to_owned()),
        Part::List => Err("the device list has no end; the output may be cut off".to_owned()),
        Part::Ended => Ok(serials),
    }
}

fn parse_adb_line(line: &str) -> Result<String, String> {
    let unreadable = || format!("unreadable device line: {}", excerpt(line));
    let mut fields = line.split_whitespace();
    let serial = fields
        .next()
        .filter(|s| !s.starts_with('-'))
        .ok_or_else(unreadable)?;
    let state = fields.next().ok_or_else(unreadable)?;
    if state == "no" {
        // `no permissions (...); see [...]`: free text follows, only for USB phones.
        return match fields.next() {
            Some("permissions") => Ok(serial.to_owned()),
            _ => Err(unreadable()),
        };
    }
    if !ADB_STATES.contains(&state) {
        return Err(format!(
            "unknown state {} for {}",
            excerpt(state),
            excerpt(serial)
        ));
    }
    for field in fields {
        match field.split_once(':') {
            Some((key, value)) if ADB_LONG_FIELDS.contains(&key) && !value.is_empty() => {}
            _ => return Err(unreadable()),
        }
    }
    Ok(serial.to_owned())
}

fn excerpt(text: &str) -> String {
    text.chars().take(80).collect()
}

/// Nanosecond-precision timestamp relative to [`UNIX_EPOCH`], independent of the host OS
/// [`SystemTime`] tick resolution (100 ns `FILETIME` on Windows vs 1 ns `timespec` on Unix).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ExactTimestamp(i128);

impl ExactTimestamp {
    const NANOS_PER_SEC: i128 = 1_000_000_000;

    pub(super) fn from_nanos(nanos: i128) -> Self {
        Self(nanos)
    }

    pub(super) fn as_nanos(self) -> i128 {
        self.0
    }

    pub(super) fn from_system_time(time: SystemTime) -> Self {
        match time.duration_since(UNIX_EPOCH) {
            Ok(d) => {
                Self(i128::from(d.as_secs()) * Self::NANOS_PER_SEC + i128::from(d.subsec_nanos()))
            }
            Err(err) => {
                let d = err.duration();
                Self(
                    -(i128::from(d.as_secs()) * Self::NANOS_PER_SEC + i128::from(d.subsec_nanos())),
                )
            }
        }
    }

    /// Converts to [`SystemTime`], rounding up to the platform's finest representable tick so the
    /// result is never earlier than `self` (on Windows `FILETIME` has 100 ns ticks and
    /// `SystemTime::checked_add` truncates sub-100 ns remainders down).
    pub(super) fn to_system_time_ceil(self) -> Option<SystemTime> {
        let secs = self.0.div_euclid(Self::NANOS_PER_SEC);
        let nanos = self.0.rem_euclid(Self::NANOS_PER_SEC) as u64;
        #[cfg(windows)]
        let nanos = nanos.div_ceil(100) * 100;
        let whole_secs = u64::try_from(secs.unsigned_abs()).ok()?;
        let whole = if secs >= 0 {
            UNIX_EPOCH.checked_add(Duration::from_secs(whole_secs))
        } else {
            UNIX_EPOCH.checked_sub(Duration::from_secs(whole_secs))
        }?;
        whole.checked_add(Duration::from_nanos(nanos))
    }
}

/// Parses an RFC 3339 timestamp (`2026-10-01T08:30:00.123Z`, `...+09:00`) to an exact nanosecond
/// [`ExactTimestamp`]; `None` for anything else.
/// Fractions of a second are kept to the nanosecond; further digits round up to the next nanosecond.
/// A leap second (`:60`) counts as the start of the next minute. Both round toward "used more
/// recently", so a device is never judged older than it is.
pub(super) fn parse_rfc3339_exact(text: &str) -> Option<ExactTimestamp> {
    let b = text.as_bytes();
    let at = |i: usize, c: u8| b.get(i) == Some(&c);
    let num = |from: usize, to: usize| -> Option<i64> {
        let digits = b.get(from..to)?;
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(digits).ok()?.parse().ok()
    };
    let year = num(0, 4)?;
    let month = num(5, 7)?;
    let day = num(8, 10)?;
    let hour = num(11, 13)?;
    let minute = num(14, 16)?;
    let second = num(17, 19)?;
    let separators = at(4, b'-') && at(7, b'-') && at(13, b':') && at(16, b':');
    if !(separators && matches!(b.get(10), Some(b'T' | b't' | b' '))) {
        return None;
    }
    let mut i = 19;
    let mut nanos: u64 = 0;
    if at(i, b'.') {
        i += 1;
        let start = i;
        let mut round_up = false;
        while let Some(&digit) = b.get(i).filter(|c| c.is_ascii_digit()) {
            let digit = u64::from(digit - b'0');
            if i - start < 9 {
                nanos = nanos * 10 + digit;
            } else if digit != 0 {
                round_up = true;
            }
            i += 1;
        }
        if i == start {
            return None;
        }
        for _ in (i - start)..9 {
            nanos *= 10;
        }
        if round_up {
            nanos += 1;
        }
    }
    let offset = match b.get(i)? {
        b'Z' | b'z' => {
            i += 1;
            0
        }
        sign @ (b'+' | b'-') => {
            let (oh, om) = (num(i + 1, i + 3)?, num(i + 4, i + 6)?);
            if !at(i + 3, b':') || oh > 23 || om > 59 {
                return None;
            }
            i += 6;
            let secs = oh * 3600 + om * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    if i != b.len()
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    if second == 60 {
        nanos = 0;
    }
    let secs =
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset;
    let total_nanos = i128::from(secs)
        .checked_mul(ExactTimestamp::NANOS_PER_SEC)?
        .checked_add(i128::from(nanos))?;
    Some(ExactTimestamp::from_nanos(total_nanos))
}

/// Parses an RFC 3339 timestamp (`2026-10-01T08:30:00.123Z`, `...+09:00`) as a [`SystemTime`];
/// `None` for anything else. Rounds up to the platform's representable tick so a device is never
/// judged older than it is.
pub(crate) fn parse_rfc3339(text: &str) -> Option<SystemTime> {
    parse_rfc3339_exact(text).and_then(ExactTimestamp::to_system_time_ceil)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Newest file modification time and `*.lock` entries under an AVD folder. Symlinks are not
/// followed; any unreadable entry fails the inspection so the AVD is kept.
pub(crate) fn inspect_avd_folder(folder: &Path) -> Result<AvdFolderSnapshot, String> {
    let meta = std::fs::symlink_metadata(folder)
        .map_err(|err| format!("cannot read the AVD folder: {err}"))?;
    if !meta.is_dir() {
        return Err("the AVD path is not a folder".to_owned());
    }
    let mut snapshot = AvdFolderSnapshot::default();
    let mut pending = vec![folder.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = pending.pop() {
        let entries =
            std::fs::read_dir(&dir).map_err(|err| format!("cannot list a folder: {err}"))?;
        for entry in entries {
            let entry = entry.map_err(|err| format!("cannot read a folder entry: {err}"))?;
            seen += 1;
            if seen > MAX_AVD_FOLDER_ENTRIES {
                return Err("the AVD folder has too many entries".to_owned());
            }
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|err| format!("cannot read an entry: {err}"))?;
            let relative = path
                .strip_prefix(folder)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            if entry.file_name().to_string_lossy().ends_with(".lock") {
                snapshot.lock_entries.push(relative);
            }
            if meta.is_dir() {
                pending.push(path);
                continue;
            }
            let modified = meta
                .modified()
                .map_err(|err| format!("no modification time: {err}"))?;
            snapshot.newest_modified = Some(
                snapshot
                    .newest_modified
                    .map_or(modified, |newest| newest.max(modified)),
            );
        }
    }
    snapshot.lock_entries.sort();
    Ok(snapshot)
}

/// Runs `xcrun simctl`, `adb` and the SDK's `avdmanager` with the device tool environment.
pub struct SystemCleanupToolRunner;

#[async_trait::async_trait]
impl CleanupToolRunner for SystemCleanupToolRunner {
    async fn run(&self, tool: CleanupTool, args: &[&str]) -> Result<ToolOutput, String> {
        let (program, mut full) = match tool {
            CleanupTool::Simctl => ("xcrun".to_owned(), vec!["simctl"]),
            CleanupTool::Adb => ("adb".to_owned(), Vec::new()),
            CleanupTool::AvdManager => {
                let discovery = discover_android_sdk();
                let path = discovery
                    .sdk
                    .as_ref()
                    .and_then(|sdk| sdk.avdmanager.clone())
                    .ok_or_else(|| discovery.missing_tool_message(AndroidTool::AvdManager))?;
                (path.to_string_lossy().into_owned(), Vec::new())
            }
        };
        full.extend_from_slice(args);
        let out = run_direct_command(&program, &full, None, TOOL_TIMEOUT).await?;
        Ok(ToolOutput {
            success: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

/// Reads AVD folders on this machine ([inspect_avd_folder]).
pub struct SystemAvdFolderView;

impl AvdFolderView for SystemAvdFolderView {
    fn inspect(&self, folder: &Path) -> Result<AvdFolderSnapshot, String> {
        inspect_avd_folder(folder)
    }
}

#[cfg(test)]
pub(super) struct RefusingToolRunner;

#[cfg(test)]
#[async_trait::async_trait]
impl CleanupToolRunner for RefusingToolRunner {
    async fn run(&self, _tool: CleanupTool, _args: &[&str]) -> Result<ToolOutput, String> {
        Err("device tools are disabled in unit tests".to_owned())
    }
}

#[cfg(test)]
impl AvdFolderView for RefusingToolRunner {
    fn inspect(&self, _folder: &Path) -> Result<AvdFolderSnapshot, String> {
        Err("AVD folders are not read in unit tests".to_owned())
    }
}
