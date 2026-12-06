//! Helpers for durable bot waits.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot-waits.json");
        fs::write(&path, b"invalid").unwrap();
        let state = load(&path).unwrap();
        assert!(state.entries.is_empty());
        assert!(!path.exists());
        assert!(fs::read_dir(dir.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("bot-waits.json.corrupt-")
        }));
    }

    #[test]
    fn empty_state_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot-waits.json");
        save(&path, &WaitsState::default()).unwrap();
        let state = load(&path).unwrap();
        assert!(state.loaded);
        assert!(state.entries.is_empty());
        assert!(state.pending.is_empty());
    }

    #[test]
    fn wrong_version_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot-waits.json");
        fs::write(&path, br#"{"version":2,"waits":[],"pendingWakes":[]}"#).unwrap();
        let state = load(&path).unwrap();
        assert!(state.entries.is_empty());
        assert!(!path.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn proc_stat_name_can_contain_parentheses_and_spaces() {
        let stat = "123 (a ) strange name) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 987 20";
        assert_eq!(parse_proc_start_id(stat), Some(987));
        assert_eq!(parse_proc_start_id("123 (broken"), None);
    }

    #[test]
    fn reused_pid_is_gone() {
        assert!(process_is_gone(Some(123), Some(456)));
        assert!(process_is_gone(Some(123), None));
        assert!(!process_is_gone(Some(123), Some(123)));
    }

    #[test]
    fn validates_ttl_and_text() {
        assert!(validate_ttl(Some(59)).is_err());
        assert!(validate_ttl(Some(168 * 3600 + 1)).is_err());
        assert_eq!(validate_ttl(None).unwrap(), 24 * 3600);
        assert!(validate_text("").is_err());
        assert!(validate_text(&"x".repeat(1025)).is_err());
        assert!(validate_text("ok").is_ok());
    }

    #[test]
    fn file_validation_denies_secrets_and_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("secrets")).unwrap();
        assert!(validate_file_path(Path::new("relative"), dir.path()).is_err());
        assert!(validate_file_path(&dir.path().join("secrets/key"), dir.path()).is_err());
        assert!(validate_file_path(&dir.path().join("normal"), dir.path()).is_ok());
        if let Some(home) = std::env::var_os("HOME") {
            assert!(validate_file_path(&Path::new(&home).join(".ssh/id_rsa"), dir.path()).is_err());
        }
    }
}
use std::{fs, io::Write, path::Path};

use goat2_contracts::{BotId, ThreadId};
use serde::{Deserialize, Serialize};

use crate::{api::WaitCondition, core::Host};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Fingerprint {
    exists: bool,
    len: u64,
    mtime_ns: Option<u128>,
    sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaitEntry {
    wait_id: String,
    bot_id: BotId,
    thread: ThreadId,
    worker: Option<ThreadId>,
    idem_key: Option<String>,
    condition: WaitCondition,
    label: Option<String>,
    created_at: String,
    expires_at: String,
    saw_text: bool,
    baseline: Option<Fingerprint>,
    process_start_id: Option<u64>,
    backoff_ms: u64,
    next_poll_at: String,
    last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingWake {
    wait_id: String,
    bot_id: BotId,
    thread: ThreadId,
    reason: String,
    kind: String,
    label: Option<String>,
    attempts: u32,
    next_attempt_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WaitsFile {
    version: u32,
    waits: Vec<WaitEntry>,
    pending_wakes: Vec<PendingWake>,
}

#[derive(Debug, Default)]
pub(crate) struct WaitsState {
    entries: Vec<WaitEntry>,
    pending: Vec<PendingWake>,
    loaded: bool,
}

fn load(path: &Path) -> std::io::Result<WaitsState> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(WaitsState {
                loaded: true,
                ..Default::default()
            });
        }
        Err(e) => return Err(e),
    };
    let file = serde_json::from_slice::<WaitsFile>(&data);
    match file {
        Ok(file) if file.version == 1 => Ok(WaitsState {
            entries: file.waits,
            pending: file.pending_wakes,
            loaded: true,
        }),
        _ => {
            let suffix = chrono::Utc::now().timestamp_millis();
            fs::rename(
                path,
                path.with_file_name(format!("bot-waits.json.corrupt-{suffix}")),
            )?;
            tracing::warn!("invalid bot-waits.json moved aside");
            Ok(WaitsState {
                loaded: true,
                ..Default::default()
            })
        }
    }
}

fn save(path: &Path, state: &WaitsState) -> std::io::Result<()> {
    let file = WaitsFile {
        version: 1,
        waits: state.entries.clone(),
        pending_wakes: state.pending.clone(),
    };
    let bytes = serde_json::to_vec(&file)?;
    let tmp = path.with_file_name("bot-waits.json.tmp");
    let mut out = fs::File::create(&tmp)?;
    out.write_all(&bytes)?;
    out.sync_all()?;
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    fs::File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()?;
    Ok(())
}

pub(crate) fn start(host: &Host) {
    let mut state = host.inner.bot.waits.lock().expect("waits lock");
    if !state.loaded {
        match load(&host.options().data_dir.join("bot-waits.json")) {
            Ok(loaded) => *state = loaded,
            Err(err) => tracing::warn!(%err, "bot waits could not be loaded"),
        }
    }
}

pub(crate) fn flush(host: &Host) {
    let state = host.inner.bot.waits.lock().expect("waits lock");
    if state.loaded
        && let Err(err) = save(&host.options().data_dir.join("bot-waits.json"), &state)
    {
        tracing::warn!(%err, "bot waits could not be saved");
    }
}

pub(crate) fn active_wait_count(host: &Host, bot: &BotId) -> usize {
    host.inner
        .bot
        .waits
        .lock()
        .expect("waits lock")
        .entries
        .iter()
        .filter(|entry| &entry.bot_id == bot)
        .count()
}

// A Linux process name is parenthesized and may itself contain `)` and spaces. Fields after the
// final closing parenthesis begin with field 3 (state); starttime is field 22.
#[cfg(any(target_os = "linux", test))]
#[allow(dead_code)]
fn parse_proc_start_id(stat: &str) -> Option<u64> {
    let (_, fields) = stat.rsplit_once(')')?;
    fields.split_whitespace().nth(19)?.parse().ok()
}

#[allow(dead_code)]
fn process_is_gone(recorded: Option<u64>, current: Option<u64>) -> bool {
    recorded != current || current.is_none()
}

#[allow(dead_code)] // Used when wait registration is wired.
fn validate_ttl(ttl: Option<u64>) -> Result<u64, &'static str> {
    let ttl = ttl.unwrap_or(24 * 3600);
    if (60..=168 * 3600).contains(&ttl) {
        Ok(ttl)
    } else {
        Err("ttlSeconds must be between 60 and 604800")
    }
}

#[allow(dead_code)] // Used when wait registration is wired.
fn validate_text(text: &str) -> Result<(), &'static str> {
    if text.is_empty() || text.len() > 1024 {
        Err("text must contain 1 to 1024 bytes")
    } else {
        Ok(())
    }
}

// Resolve symlinks in the nearest existing ancestor and normalize the remaining path.
#[allow(dead_code)] // Used when wait registration is wired.
fn resolve_path(path: &Path) -> std::io::Result<std::path::PathBuf> {
    use std::path::Component;
    let mut ancestor = path;
    let mut tail = Vec::new();
    let mut resolved = loop {
        match fs::canonicalize(ancestor) {
            Ok(path) => break path,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let name = ancestor.file_name().ok_or(err)?;
                tail.push(name.to_os_string());
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| std::io::Error::other("no existing ancestor"))?;
            }
            Err(err) => return Err(err),
        }
    };
    for part in tail.iter().rev() {
        for component in Path::new(part).components() {
            match component {
                Component::Normal(name) => resolved.push(name),
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::CurDir => {}
                _ => return Err(std::io::Error::other("invalid path component")),
            }
        }
    }
    Ok(resolved)
}

#[allow(dead_code)] // Used when wait registration is wired.
fn validate_file_path(path: &Path, data_dir: &Path) -> Result<(), &'static str> {
    if !path.is_absolute() {
        return Err("path must be absolute");
    }
    let resolved = resolve_path(path).map_err(|_| "path cannot be resolved")?;
    let mut denied = vec![data_dir.join("secrets")];
    let home = std::env::var_os("HOME").ok_or("home directory unavailable")?;
    let home = Path::new(&home);
    denied.extend([
        home.join(".ssh"),
        home.join(".aws"),
        home.join(".gnupg"),
        home.join("Library/Keychains"),
    ]);
    for root in denied {
        let root = resolve_path(&root).map_err(|_| "protected path cannot be resolved")?;
        if resolved.starts_with(root) {
            return Err("protected path");
        }
    }
    Ok(())
}
