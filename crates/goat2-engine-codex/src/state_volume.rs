//! Fast, non-blocking preflight and stderr classification for Codex state folders
//! (`sqlite_home` / `CODEX_SQLITE_HOME` / `CODEX_HOME`), especially external macOS volumes
//! (`/Volumes/...`) that are locked, unmounted, or blocked by macOS TCC permissions
//! (Removable Volumes / Full Disk Access).

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use tokio::sync::watch;

use crate::engine::CodexEngineOptions;
use crate::home_layout::{HomeLayout, Redactor};

/// Maximum bytes read from `config.toml` when inspecting `sqlite_home`.
const MAX_CONFIG_READ_BYTES: u64 = 256 * 1024;
/// Bound on blocking filesystem probes so a wedged external mount never hangs a provider probe.
const FS_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Maximum UTF-8 characters kept from a single fallback stderr line in error reasons.
const BRIEF_STDERR_MAX_CHARS: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateVolumeKind {
    /// External volume mount point missing or locked/unmounted (e.g. `/Volumes/<vol>` absent).
    VolumeUnavailable,
    /// OS permission denied (on macOS, TCC Removable Volumes or Full Disk Access).
    PermissionDenied,
    /// State folder exists as a non-directory, timed out, or failed with another I/O error.
    PathInaccessible,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateVolumeIssue {
    pub kind: StateVolumeKind,
    pub path: String,
    pub message: String,
    pub likely_macos_permission: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedVolumeIssue {
    pub path: String,
    pub since: SystemTime,
    pub likely_macos_permission: bool,
    pub hint: String,
}

struct IssueRegistry {
    entries: Mutex<BTreeMap<String, RecordedVolumeIssue>>,
    changes: watch::Sender<u64>,
}

fn registry() -> &'static IssueRegistry {
    static REG: OnceLock<IssueRegistry> = OnceLock::new();
    REG.get_or_init(|| {
        let (changes, _) = watch::channel(0u64);
        IssueRegistry {
            entries: Mutex::new(BTreeMap::new()),
            changes,
        }
    })
}

/// Watch for changes to active provider volume/permission issues.
pub fn watch_changes() -> watch::Receiver<u64> {
    registry().changes.subscribe()
}

/// Record an active volume/permission issue for a provider key (e.g. instance id `"codex"`).
pub fn record_volume_issue(key: &str, issue: &StateVolumeIssue) {
    let reg = registry();
    let changed = {
        let mut map = reg.entries.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(key) {
            Some(existing)
                if existing.path == issue.path
                    && existing.hint == issue.message
                    && existing.likely_macos_permission == issue.likely_macos_permission =>
            {
                false
            }
            _ => {
                map.insert(
                    key.to_owned(),
                    RecordedVolumeIssue {
                        path: issue.path.clone(),
                        since: SystemTime::now(),
                        likely_macos_permission: issue.likely_macos_permission,
                        hint: issue.message.clone(),
                    },
                );
                true
            }
        }
    };
    if changed {
        reg.changes.send_modify(|v| *v = v.wrapping_add(1));
    }
}

/// Clear any active volume/permission issue for `key` (called when a probe or start succeeds).
pub fn clear_volume_issue(key: &str) {
    let reg = registry();
    let removed = reg
        .entries
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(key)
        .is_some();
    if removed {
        reg.changes.send_modify(|v| *v = v.wrapping_add(1));
    }
}

/// Active provider state volume issues, sorted oldest first.
pub fn active_volume_issues() -> Vec<RecordedVolumeIssue> {
    let mut items: Vec<RecordedVolumeIssue> = registry()
        .entries
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .cloned()
        .collect();
    items.sort_by_key(|item| item.since);
    items
}

/// Clear all recorded issues (tests).
#[cfg(test)]
pub(crate) fn clear_all_volume_issues_for_tests() {
    let reg = registry();
    reg.entries
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    reg.changes.send_modify(|v| *v = v.wrapping_add(1));
}

/// Returns `/Volumes/<name>` when `path` sits on a macOS external volume mount.
pub fn macos_volume_root(path: &Path) -> Option<PathBuf> {
    let mut comps = path.components();
    let root = comps.next()?;
    let volumes = comps.next()?;
    let volume_name = comps.next()?;
    if matches!(root, std::path::Component::RootDir) && volumes.as_os_str() == "Volumes" {
        let mut out = PathBuf::from("/");
        out.push(volumes.as_os_str());
        out.push(volume_name.as_os_str());
        Some(out)
    } else {
        None
    }
}

/// Re-probe currently recorded volume issues off the async executor (bounded to 2 s per check)
/// and clear any entry whose absolute path has become accessible again (e.g. after remounting an SSD).
/// At most one recheck runs at a time so a wedged mount cannot pile up blocking pool tasks.
pub async fn recheck_active_volume_issues() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    if IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    struct Reset(&'static AtomicBool);
    impl Drop for Reset {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let _guard = Reset(&IN_FLIGHT);

    let entries: Vec<(String, PathBuf)> = {
        let reg = registry();
        reg.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|(k, v)| {
                let p = PathBuf::from(&v.path);
                p.is_absolute().then(|| (k.clone(), p))
            })
            .collect()
    };
    if entries.is_empty() {
        return;
    }
    let is_macos = cfg!(target_os = "macos");
    let check = tokio::task::spawn_blocking(move || {
        entries
            .into_iter()
            .filter_map(|(key, path)| {
                (!recorded_path_still_blocked(&path, is_macos)).then_some(key)
            })
            .collect::<Vec<String>>()
    });
    if let Ok(Ok(cleared_keys)) = tokio::time::timeout(FS_PROBE_TIMEOUT, check).await {
        for key in cleared_keys {
            clear_volume_issue(&key);
        }
    }
}

/// Whether a recorded issue's path is still blocked. Codex can name the sqlite file it failed to open, and
/// [inspect_state_path] expects a folder: an existing file counts as open again once its folder passes that check
/// and the file itself opens (a denial on the file alone stays).
fn recorded_path_still_blocked(path: &Path, is_macos: bool) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {
            path.parent()
                .is_some_and(|folder| inspect_state_path(folder, is_macos).is_some())
                || std::fs::File::open(path).is_err()
        }
        _ => inspect_state_path(path, is_macos).is_some(),
    }
}

fn host_binary_label() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "goat2-host".to_owned())
}

fn permission_denied_message(path: &str, is_macos: bool) -> String {
    if is_macos {
        let exe = host_binary_label();
        format!(
            "Codex state folder {path} is blocked by macOS permissions. Allow {exe} (and Codex) in System Settings > Privacy & Security > Files & Folders (Removable Volumes) or Full Disk Access, then try again."
        )
    } else {
        format!(
            "Codex state folder {path} is not accessible (permission denied). Check folder ownership and permissions, then try again."
        )
    }
}

fn volume_unavailable_message(path: &str) -> String {
    format!(
        "Codex state folder {path} is unavailable (external volume locked or unmounted?). Unlock or mount the volume, then try again."
    )
}

fn volume_or_permission_message(path: &str, is_macos: bool) -> String {
    if is_macos {
        let exe = host_binary_label();
        format!(
            "Codex state folder {path} is unavailable (external volume locked/unmounted, or macOS Removable Volumes / Full Disk Access permission required for {exe} in System Settings > Privacy & Security)."
        )
    } else {
        volume_unavailable_message(path)
    }
}

/// Extract a top-level `sqlite_home = "..."` value from Codex's `config.toml`.
pub fn parse_sqlite_home_from_toml(contents: &str) -> Option<String> {
    let mut in_table = false;
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_table = true;
            continue;
        }
        if in_table {
            continue;
        }
        let Some((key, rest)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "sqlite_home" {
            continue;
        }
        let val = rest.trim();
        if let Some(after_quote) = val.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = after_quote.chars();
            let mut closed = false;
            while let Some(c) = chars.next() {
                match c {
                    '"' => {
                        closed = true;
                        break;
                    }
                    '\\' => match chars.next() {
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        Some('r') => out.push('\r'),
                        Some('"') => out.push('"'),
                        Some('\\') => out.push('\\'),
                        Some(other) => {
                            out.push('\\');
                            out.push(other);
                        }
                        None => break,
                    },
                    other => out.push(other),
                }
            }
            if closed {
                let trimmed = out.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
        } else if let Some(after_quote) = val.strip_prefix('\'')
            && let Some(end) = after_quote.find('\'')
        {
            let trimmed = after_quote[..end].trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn expand_tilde(raw: &str, home: Option<&Path>) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = home
    {
        return home.join(rest);
    }
    if raw == "~"
        && let Some(home) = home
    {
        return home.to_path_buf();
    }
    PathBuf::from(raw)
}

fn env_set_value(options: &CodexEngineOptions, key: &str) -> Option<String> {
    options
        .env_set
        .iter()
        .rev()
        .find(|(k, _)| k.to_string_lossy() == key)
        .map(|(_, v)| v.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
}

pub(crate) fn home_dir(options: &CodexEngineOptions) -> Option<PathBuf> {
    env_set_value(options, "HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
}

/// Resolve the Codex home and configured `sqlite_home` paths to preflight.
pub fn resolve_codex_state_paths(
    options: &CodexEngineOptions,
    layout: Option<&HomeLayout>,
) -> Vec<PathBuf> {
    let home = home_dir(options);
    let codex_home = match layout {
        Some(HomeLayout::Direct { shared, .. }) | Some(HomeLayout::AuthOverlay { shared, .. }) => {
            Some(shared.clone())
        }
        None => env_set_value(options, "CODEX_HOME")
            .map(|s| expand_tilde(s.trim(), home.as_deref()))
            .or_else(|| {
                std::env::var_os("CODEX_HOME")
                    .filter(|s| !s.is_empty())
                    .map(|s| expand_tilde(&s.to_string_lossy(), home.as_deref()))
            })
            .or_else(|| home.as_ref().map(|h| h.join(".codex"))),
    };

    let env_sqlite_home = env_set_value(options, "CODEX_SQLITE_HOME")
        .map(|s| expand_tilde(s.trim(), home.as_deref()))
        .or_else(|| {
            std::env::var_os("CODEX_SQLITE_HOME")
                .filter(|s| !s.is_empty())
                .map(|s| expand_tilde(&s.to_string_lossy(), home.as_deref()))
        });

    let config_sqlite_home = if env_sqlite_home.is_none() {
        codex_home.as_ref().and_then(|dir| {
            let cfg = dir.join("config.toml");
            let meta = std::fs::metadata(&cfg).ok()?;
            if meta.len() > MAX_CONFIG_READ_BYTES {
                return None;
            }
            let content = std::fs::read_to_string(&cfg).ok()?;
            parse_sqlite_home_from_toml(&content).map(|raw| expand_tilde(&raw, home.as_deref()))
        })
    } else {
        None
    };

    let mut paths = Vec::new();
    if let Some(sqlite_home) = env_sqlite_home.or(config_sqlite_home) {
        paths.push(sqlite_home);
    }
    if let Some(codex_home) = codex_home
        && !paths.contains(&codex_home)
    {
        paths.push(codex_home);
    }
    // An account on Windows can have databases of its own beside the shared ones.
    if let Some(own) = layout.and_then(HomeLayout::database_home)
        && !paths.iter().any(|path| path == own)
    {
        paths.push(own.to_path_buf());
    }
    paths
}

/// Synchronously inspect one candidate state path for missing external volumes or OS permission
/// denials. Never flags a normal uncreated `$HOME/.codex` directory.
pub fn inspect_state_path(path: &Path, is_macos: bool) -> Option<StateVolumeIssue> {
    let display = path.display().to_string();
    if let Some(vol_root) = macos_volume_root(path) {
        match std::fs::metadata(&vol_root) {
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Some(StateVolumeIssue {
                    kind: StateVolumeKind::VolumeUnavailable,
                    path: display.clone(),
                    message: volume_unavailable_message(&display),
                    likely_macos_permission: false,
                });
            }
            Err(err) if err.kind() == ErrorKind::PermissionDenied => {
                return Some(StateVolumeIssue {
                    kind: StateVolumeKind::PermissionDenied,
                    path: display.clone(),
                    message: permission_denied_message(&display, is_macos),
                    likely_macos_permission: is_macos,
                });
            }
            Err(err) => {
                return Some(StateVolumeIssue {
                    kind: StateVolumeKind::PathInaccessible,
                    path: display.clone(),
                    message: format!("Codex state folder {display} is unavailable ({err})."),
                    likely_macos_permission: false,
                });
            }
            Ok(_) => {
                // On macOS, stat("/Volumes/<vol>") can succeed while listing/opening fails with
                // EPERM when Removable Volumes TCC permission is missing.
                if let Err(err) = std::fs::read_dir(&vol_root)
                    && err.kind() == ErrorKind::PermissionDenied
                {
                    return Some(StateVolumeIssue {
                        kind: StateVolumeKind::PermissionDenied,
                        path: display.clone(),
                        message: permission_denied_message(&display, is_macos),
                        likely_macos_permission: is_macos,
                    });
                }
            }
        }
    }

    // Check the target path itself or its nearest existing ancestor for permission/type failures.
    match std::fs::metadata(path) {
        Ok(meta) => {
            if !meta.is_dir() {
                return Some(StateVolumeIssue {
                    kind: StateVolumeKind::PathInaccessible,
                    path: display.clone(),
                    message: format!(
                        "Codex state path {display} is not a directory. Update sqlite_home or CODEX_HOME."
                    ),
                    likely_macos_permission: false,
                });
            }
            if let Err(err) = std::fs::read_dir(path)
                && err.kind() == ErrorKind::PermissionDenied
            {
                return Some(StateVolumeIssue {
                    kind: StateVolumeKind::PermissionDenied,
                    path: display.clone(),
                    message: permission_denied_message(&display, is_macos),
                    likely_macos_permission: is_macos,
                });
            }
            None
        }
        Err(err) if err.kind() == ErrorKind::PermissionDenied => Some(StateVolumeIssue {
            kind: StateVolumeKind::PermissionDenied,
            path: display.clone(),
            message: permission_denied_message(&display, is_macos),
            likely_macos_permission: is_macos,
        }),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            // Walk up to the nearest existing ancestor; if that ancestor denies permission, report
            // it immediately instead of letting Codex exit opaquely.
            let mut cursor = path.parent();
            while let Some(ancestor) = cursor {
                match std::fs::metadata(ancestor) {
                    Ok(_) => {
                        if let Err(dir_err) = std::fs::read_dir(ancestor)
                            && dir_err.kind() == ErrorKind::PermissionDenied
                        {
                            return Some(StateVolumeIssue {
                                kind: StateVolumeKind::PermissionDenied,
                                path: display.clone(),
                                message: permission_denied_message(&display, is_macos),
                                likely_macos_permission: is_macos,
                            });
                        }
                        break;
                    }
                    Err(anc_err) if anc_err.kind() == ErrorKind::PermissionDenied => {
                        return Some(StateVolumeIssue {
                            kind: StateVolumeKind::PermissionDenied,
                            path: display.clone(),
                            message: permission_denied_message(&display, is_macos),
                            likely_macos_permission: is_macos,
                        });
                    }
                    Err(anc_err) if anc_err.kind() == ErrorKind::NotFound => {
                        cursor = ancestor.parent();
                    }
                    Err(_) => break,
                }
            }
            None
        }
        Err(err) => Some(StateVolumeIssue {
            kind: StateVolumeKind::PathInaccessible,
            path: display.clone(),
            message: format!("Codex state folder {display} is unavailable ({err})."),
            likely_macos_permission: false,
        }),
    }
}

/// Bounded async preflight of Codex's configured state folders (`sqlite_home`, `CODEX_HOME`).
/// Runs on a blocking thread with a short timeout so a wedged external mount never hangs a probe.
pub async fn preflight_codex_state_volume(
    options: &CodexEngineOptions,
    layout: Option<&HomeLayout>,
) -> Option<StateVolumeIssue> {
    let options = options.clone();
    let layout = layout.cloned();
    let is_macos = cfg!(target_os = "macos");
    let handle = tokio::task::spawn_blocking(move || {
        for path in resolve_codex_state_paths(&options, layout.as_ref()) {
            if let Some(issue) = inspect_state_path(&path, is_macos) {
                return Some(issue);
            }
        }
        None
    });
    match tokio::time::timeout(FS_PROBE_TIMEOUT, handle).await {
        Ok(Ok(issue)) => issue,
        Ok(Err(_)) => None,
        Err(_) => Some(StateVolumeIssue {
            kind: StateVolumeKind::PathInaccessible,
            path: "Codex state folder".to_owned(),
            message: if is_macos {
                format!(
                    "Checking Codex state folder timed out (external volume stalled or macOS permission prompt waiting for {} in System Settings > Privacy & Security).",
                    host_binary_label()
                )
            } else {
                "Checking Codex state folder timed out (disk or mount not responding).".to_owned()
            },
            likely_macos_permission: is_macos,
        }),
    }
}

fn extract_path_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let idx = text.find(marker)?;
    let rest = text[idx + marker.len()..].trim_start();
    let end = rest
        .find(['\n', '\r', ':', ';', '"', '\'', ')', ','])
        .unwrap_or(rest.len());
    let candidate = rest[..end].trim();
    (!candidate.is_empty()).then_some(candidate)
}

fn extract_volumes_path(text: &str) -> Option<&str> {
    let idx = text.find("/Volumes/")?;
    let rest = &text[idx..];
    // Volume names have spaces ("/Volumes/Samsung T7"): a quoted path runs to its closing quote, any other to the
    // delimiters extract_path_after stops at, never to the first space.
    const DELIMITERS: [char; 8] = ['\n', '\r', ':', ';', '"', '\'', ')', ','];
    let quote = text[..idx]
        .chars()
        .next_back()
        .filter(|c| matches!(c, '"' | '\''));
    let end = match quote {
        Some(quote) => rest.find(quote).or_else(|| rest.find(DELIMITERS)),
        None => rest.find(DELIMITERS),
    }
    .unwrap_or(rest.len());
    let mut candidate = rest[..end].trim();
    // An io::Error written right after the path: "<path> (os error 1)".
    if let Some(at) = candidate.find(" (os error") {
        candidate = candidate[..at].trim_end();
    }
    (candidate.len() > "/Volumes/".len()).then_some(candidate)
}

/// Classify a scrubbed Codex stderr string into a structured volume/permission issue when it
/// matches a known sqlite state runtime or external-volume permission failure.
pub fn classify_stderr_issue(scrubbed_stderr: &str) -> Option<StateVolumeIssue> {
    classify_stderr_issue_for_os(scrubbed_stderr, cfg!(target_os = "macos"))
}

pub(crate) fn classify_stderr_issue_for_os(
    scrubbed_stderr: &str,
    is_macos: bool,
) -> Option<StateVolumeIssue> {
    let lower = scrubbed_stderr.to_ascii_lowercase();
    let mentions_perm = lower.contains("operation not permitted")
        || lower.contains("permission denied")
        || lower.contains("eperm")
        || lower.contains("eacces");

    let sqlite_path = extract_path_after(
        scrubbed_stderr,
        "failed to initialize sqlite state runtime under ",
    )
    .or_else(|| extract_path_after(scrubbed_stderr, "failed to initialize state runtime under "))
    .or_else(|| extract_path_after(scrubbed_stderr, "failed to initialize state runtime at "));

    if let Some(path_str) = sqlite_path {
        let path = Path::new(path_str);
        if mentions_perm {
            return Some(StateVolumeIssue {
                kind: StateVolumeKind::PermissionDenied,
                path: path_str.to_owned(),
                message: permission_denied_message(path_str, is_macos),
                likely_macos_permission: is_macos,
            });
        }
        if macos_volume_root(path).is_some() {
            return Some(StateVolumeIssue {
                kind: StateVolumeKind::VolumeUnavailable,
                path: path_str.to_owned(),
                message: volume_or_permission_message(path_str, is_macos),
                likely_macos_permission: is_macos,
            });
        }
        return Some(StateVolumeIssue {
            kind: StateVolumeKind::PathInaccessible,
            path: path_str.to_owned(),
            message: format!(
                "Codex could not initialize its sqlite state folder at {path_str}. Check that the folder exists and is writable."
            ),
            likely_macos_permission: false,
        });
    }

    if mentions_perm && let Some(vol_path) = extract_volumes_path(scrubbed_stderr) {
        return Some(StateVolumeIssue {
            kind: StateVolumeKind::PermissionDenied,
            path: vol_path.to_owned(),
            message: permission_denied_message(vol_path, is_macos),
            likely_macos_permission: is_macos,
        });
    }

    None
}

/// Return a bounded, single-line, redacted cause from Codex's stderr (classifying volume/TCC
/// failures first, otherwise returning the last meaningful scrubbed line).
/// Lines referencing a private per-instance overlay home or auth credential file stay strictly in
/// the local diagnostics log rather than the public error reason.
pub fn brief_stderr_cause(
    redact: &Redactor,
    stderr: &str,
) -> Option<(String, Option<StateVolumeIssue>)> {
    let scrubbed = redact.diagnostic(stderr);
    if scrubbed.trim().is_empty() {
        return None;
    }
    if let Some(issue) = classify_stderr_issue(&scrubbed) {
        let path_lower = issue.path.to_ascii_lowercase();
        let msg_lower = issue.message.to_ascii_lowercase();
        if issue.path.contains(crate::home_layout::REDACTED)
            || issue.message.contains(crate::home_layout::REDACTED)
            || path_lower.contains("auth.json")
            || msg_lower.contains("auth.json")
        {
            return None;
        }
        return Some((issue.message.clone(), Some(issue)));
    }
    let meaningful = || {
        scrubbed
            .lines()
            .rev()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("stack backtrace:"))
    };
    // Prefer the actual error in a Node report. Never promote unrelated earlier
    // stderr (which might contain input) just because the final line is a footer.
    let last_line = meaningful().next()?;
    let last_line = if last_line
        .strip_prefix("Node.js v")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    {
        if let Some(cause) = meaningful().find_map(crate::program_fallback::dependency_error) {
            cause
        } else if let Some(cause) = goat2_engine_api::cli::node_startup_cause(&scrubbed)
            .filter(|s| s != "Error: Missing optional dependency")
        {
            return Some((cause, None));
        } else {
            last_line
        }
    } else {
        last_line
    };
    let lower = last_line.to_ascii_lowercase();
    if last_line.contains(crate::home_layout::REDACTED) || lower.contains("auth.json") {
        return None;
    }
    let collapsed: String = last_line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = collapsed.trim();
    if collapsed.is_empty() {
        return None;
    }
    let bounded = if collapsed.chars().count() > BRIEF_STDERR_MAX_CHARS {
        let truncated: String = collapsed.chars().take(BRIEF_STDERR_MAX_CHARS - 1).collect();
        format!("{truncated}…")
    } else {
        collapsed.to_owned()
    };
    Some((bounded, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_top_level_sqlite_home_from_config_toml() {
        let cfg = r#"
# comment
model = "gpt-6-luna"
sqlite_home = "/Volumes/External_SSD/codex-sqlite"

[profiles.other]
sqlite_home = "/tmp/ignored"
"#;
        assert_eq!(
            parse_sqlite_home_from_toml(cfg).as_deref(),
            Some("/Volumes/External_SSD/codex-sqlite")
        );
    }

    #[test]
    fn classifies_sqlite_state_runtime_on_volumes_with_actionable_hint() {
        let stderr = "Error: failed to initialize sqlite state runtime under /Volumes/MissingVol_9f8a7b6c/codex-sqlite: failed to initialize state runtime at /Volumes/MissingVol_9f8a7b6c/codex-sqlite\n";
        let issue = classify_stderr_issue_for_os(stderr, true).expect("classified");
        assert_eq!(issue.kind, StateVolumeKind::VolumeUnavailable);
        assert_eq!(issue.path, "/Volumes/MissingVol_9f8a7b6c/codex-sqlite");
        assert!(
            issue.message.contains("external volume locked/unmounted")
                && issue
                    .message
                    .contains("Removable Volumes / Full Disk Access"),
            "{}",
            issue.message
        );
    }

    #[test]
    fn classifies_permission_denied_on_volumes_with_macos_tcc_remediation() {
        let stderr = "Error: failed to initialize sqlite state runtime under /Volumes/WorkSSD/codex-sqlite: Operation not permitted (os error 1)\n";
        let issue = classify_stderr_issue_for_os(stderr, true).expect("classified");
        assert_eq!(issue.kind, StateVolumeKind::PermissionDenied);
        assert!(issue.likely_macos_permission);
        assert!(
            issue.message.contains("Removable Volumes"),
            "{}",
            issue.message
        );
        assert!(
            issue.message.contains("Full Disk Access"),
            "{}",
            issue.message
        );
    }

    #[test]
    fn brief_stderr_cause_redacts_secrets_and_bounds_length() {
        let redact = Redactor::default();
        let long = format!(
            "warn: earlier noise\nError: token sk-proj-1234567890abcdefghijklmnop failed {}",
            "x".repeat(400)
        );
        let (brief, issue) = brief_stderr_cause(&redact, &long).expect("brief");
        assert!(issue.is_none());
        assert!(!brief.contains("sk-proj-1234567890"), "{brief}");
        assert!(brief.chars().count() <= BRIEF_STDERR_MAX_CHARS, "{brief}");
    }

    #[test]
    fn brief_stderr_cause_names_a_node_wrappers_error_not_its_version_footer() {
        // @openai/codex 0.178.0 auto-update on 3 machines (2026-12-16): Node's uncaught-error
        // report ends with stack frames and a `Node.js v…` footer after the real cause.
        let redact = Redactor::default();
        let node = "file:///opt/vp/node/26.12.1/lib/node_modules/@openai/codex/bin/codex.js:100\n    throw new Error(\n    ^\n\nError: Missing optional dependency @openai/codex-darwin-arm64. Reinstall Codex: npm install -g @openai/codex@latest\n    at file:///opt/vp/node/26.12.1/lib/node_modules/@openai/codex/bin/codex.js:100:11\n    at ModuleJob.run (node:internal/modules/esm/module_job:271:25)\n\nNode.js v26.12.1\n";
        let (brief, _) = brief_stderr_cause(&redact, node).expect("brief");
        assert_eq!(
            brief,
            "Error: Missing optional dependency @openai/codex-darwin-arm64. Reinstall Codex: npm install -g @openai/codex@latest"
        );
        let (only_footer, _) = brief_stderr_cause(&redact, "Node.js v26.15.0\n").expect("brief");
        assert_eq!(only_footer, "Node.js v26.15.0");
        let (no_error, _) =
            brief_stderr_cause(&redact, "unrelated input\nNode.js v26.12.1").unwrap();
        assert_eq!(no_error, "Node.js v26.12.1");
        for private in [
            "Error: arbitrary private input",
            "Error: auth.json is missing",
            "Error: Missing optional dependency @openai/codex-private",
        ] {
            let text = format!("{private}\nNode.js v26.12.1");
            assert_eq!(
                brief_stderr_cause(&redact, &text).unwrap().0,
                "Node.js v26.12.1"
            );
        }
    }

    #[test]
    fn brief_stderr_cause_excludes_redacted_instance_home_and_auth_json_even_when_classified() {
        let redact = Redactor::default();
        let home_err = format!(
            "Error: failed to initialize sqlite state runtime under {}/codex-sqlite: Permission denied\n",
            crate::home_layout::REDACTED
        );
        assert!(
            brief_stderr_cause(&redact, &home_err).is_none(),
            "redacted private instance home must never leak into StartFailed or host status"
        );
        let auth_err = "Error: failed to initialize sqlite state runtime under /Volumes/SSD/auth.json: Permission denied\n";
        assert!(
            brief_stderr_cause(&redact, auth_err).is_none(),
            "auth.json path must never leak into StartFailed or host status"
        );
    }

    #[cfg(unix)]
    #[test]
    fn inspect_state_path_detects_missing_external_volume() {
        let path = Path::new("/Volumes/NonExistentTestVolume_goat2_5526/codex-sqlite");
        let issue = inspect_state_path(path, true).expect("missing volume");
        assert_eq!(issue.kind, StateVolumeKind::VolumeUnavailable);
        assert!(issue.message.contains("locked or unmounted"));
    }

    #[test]
    fn record_and_clear_volume_issue_notifies_watchers() {
        let _registry = REGISTRY_TESTS.blocking_lock();
        clear_all_volume_issues_for_tests();
        let rx = watch_changes();
        let issue = StateVolumeIssue {
            kind: StateVolumeKind::VolumeUnavailable,
            path: "/Volumes/TestSSD/codex-sqlite".to_owned(),
            message: "locked".to_owned(),
            likely_macos_permission: false,
        };
        record_volume_issue("codex-test-5526", &issue);
        assert!(rx.has_changed().unwrap_or(false));
        let active = active_volume_issues();
        assert!(
            active
                .iter()
                .any(|e| e.path == "/Volumes/TestSSD/codex-sqlite")
        );
        clear_volume_issue("codex-test-5526");
        let active_after = active_volume_issues();
        assert!(
            !active_after
                .iter()
                .any(|e| e.path == "/Volumes/TestSSD/codex-sqlite")
        );
    }

    /// The issue registry is one per process: tests that record into it or recheck it run one at a time.
    static REGISTRY_TESTS: std::sync::LazyLock<tokio::sync::Mutex<()>> =
        std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

    #[test]
    fn keeps_a_volume_name_with_spaces_whole() {
        // #5635: the path ran to the first space, "/Volumes/Samsung", a volume that does not exist.
        let stderr = "Error: failed to open /Volumes/Samsung T7/codex/state.sqlite: Operation not permitted\n";
        let issue = classify_stderr_issue_for_os(stderr, true).expect("classified");
        assert_eq!(issue.kind, StateVolumeKind::PermissionDenied);
        assert_eq!(issue.path, "/Volumes/Samsung T7/codex/state.sqlite");
        assert!(
            issue
                .message
                .contains("/Volumes/Samsung T7/codex/state.sqlite"),
            "{}",
            issue.message
        );
        assert_eq!(
            macos_volume_root(Path::new(&issue.path)),
            Some(PathBuf::from("/Volumes/Samsung T7"))
        );
        // A path at the end of its line keeps every word of the volume name too.
        let at_end =
            "Operation not permitted (os error 1) while opening /Volumes/External SSD/codex\n";
        let issue = classify_stderr_issue_for_os(at_end, true).expect("classified");
        assert_eq!(issue.path, "/Volumes/External SSD/codex");
        // A quoted path runs to its closing quote, colons and all.
        let quoted = "Error: open \"/Volumes/My Drive/codex/state.sqlite\" failed: Operation not permitted\n";
        let issue = classify_stderr_issue_for_os(quoted, true).expect("classified");
        assert_eq!(issue.path, "/Volumes/My Drive/codex/state.sqlite");
        // A quote that never closes falls back to the delimiters; an os error right after the path is not part of it.
        let unclosed = "Error: open \"/Volumes/My Drive/codex: Operation not permitted\n";
        let issue = classify_stderr_issue_for_os(unclosed, true).expect("classified");
        assert_eq!(issue.path, "/Volumes/My Drive/codex");
        let os_error =
            "Operation not permitted, opening /Volumes/My Drive/codex/state.sqlite (os error 1)\n";
        let issue = classify_stderr_issue_for_os(os_error, true).expect("classified");
        assert_eq!(issue.path, "/Volumes/My Drive/codex/state.sqlite");
    }

    #[tokio::test]
    async fn recheck_clears_an_issue_recorded_on_a_state_file_once_its_folder_opens() {
        let _registry = REGISTRY_TESTS.lock().await;
        // Codex names the sqlite file it failed to open; once its folder opens again the issue goes.
        let dir = std::env::temp_dir().join(format!("goat2-5635-recheck-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("state folder");
        let file = dir.join("state.sqlite");
        std::fs::write(&file, b"").expect("state file");
        let key = "codex-test-5635-recheck";
        let path = file.display().to_string();
        record_volume_issue(
            key,
            &StateVolumeIssue {
                kind: StateVolumeKind::PermissionDenied,
                path: path.clone(),
                message: "blocked".to_owned(),
                likely_macos_permission: true,
            },
        );
        assert!(active_volume_issues().iter().any(|e| e.path == path));
        recheck_active_volume_issues().await;
        let still = active_volume_issues().iter().any(|e| e.path == path);
        clear_volume_issue(key);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !still,
            "a readable state file's issue must clear on recheck"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn recheck_keeps_an_issue_on_a_state_file_that_still_refuses_to_open() {
        use std::os::unix::fs::PermissionsExt;
        let _registry = REGISTRY_TESTS.lock().await;
        // The folder opens but the file itself does not: the issue stays.
        let dir = std::env::temp_dir().join(format!("goat2-5635-denied-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("state folder");
        let file = dir.join("state.sqlite");
        std::fs::write(&file, b"").expect("state file");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        // Root opens anything: the case only exists for a normal user.
        let denied = std::fs::File::open(&file).is_err();
        let key = "codex-test-5635-denied";
        let path = file.display().to_string();
        record_volume_issue(
            key,
            &StateVolumeIssue {
                kind: StateVolumeKind::PermissionDenied,
                path: path.clone(),
                message: "blocked".to_owned(),
                likely_macos_permission: true,
            },
        );
        recheck_active_volume_issues().await;
        let still = active_volume_issues().iter().any(|e| e.path == path);
        clear_volume_issue(key);
        let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            still, denied,
            "a file that still refuses to open keeps its issue"
        );
    }
}
