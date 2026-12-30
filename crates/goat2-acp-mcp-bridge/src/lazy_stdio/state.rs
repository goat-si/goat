//! Schema cache and fail-closed crash-quarantine persistence for `lazy-stdio`.

use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Larger cache records are not written (the server is then started eagerly each session).
pub const MAX_CACHE_BYTES: usize = 4 * 1024 * 1024;
const CACHE_VERSION: u64 = 2;

/// The schema cache record: the client's `initialize` params, the server's answer and its single-page tool list.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Cache {
    pub(super) params: Option<Value>,
    pub(super) init: Option<Value>,
    pub(super) tools: Option<Value>,
}

impl Cache {
    pub(super) fn load(path: Option<&PathBuf>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let Ok(meta) = std::fs::metadata(path) else {
            return Self::default();
        };
        if meta.len() as usize > MAX_CACHE_BYTES {
            return Self::default();
        }
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            return Self::default();
        };
        if value.get("version").and_then(Value::as_u64) != Some(CACHE_VERSION) {
            return Self::default();
        }
        let params = value
            .get("initializeParams")
            .filter(|v| v.is_object())
            .cloned();
        let init = value
            .get("initializeResult")
            .filter(|v| v.is_object())
            .cloned();
        if params.is_none() || init.is_none() {
            return Self::default();
        }
        let tools = value.get("toolsList").filter(|v| v.is_object()).cloned();
        Self {
            params,
            init,
            tools,
        }
    }

    /// Writes the record atomically with owner-only permissions; a failure only costs the next session a lazy start.
    pub(super) fn save(&self, path: Option<&PathBuf>) {
        let (Some(path), Some(params), Some(init)) = (path, &self.params, &self.init) else {
            return;
        };
        let record = json!({
            "version": CACHE_VERSION,
            "initializeParams": params,
            "initializeResult": init,
            "toolsList": self.tools,
        });
        let Ok(bytes) = serde_json::to_vec(&record) else {
            return;
        };
        if bytes.len() > MAX_CACHE_BYTES {
            let _ = std::fs::remove_file(path);
            return;
        }
        let Some(dir) = path.parent() else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        let tmp = dir.join(format!(
            ".{}.{}.tmp",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("cache"),
            std::process::id()
        ));
        let written = (|| -> io::Result<()> {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            std::fs::rename(&tmp, path)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    pub(super) fn remove(path: Option<&PathBuf>) {
        if let Some(path) = path {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(super) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn quarantine_state_path(cache_path: Option<&PathBuf>) -> Option<PathBuf> {
    let p = cache_path?;
    let mut os = p.as_os_str().to_os_string();
    os.push(".quarantine.json");
    Some(PathBuf::from(os))
}

pub(super) fn load_quarantine_state(
    cache_path: Option<&PathBuf>,
    window: Duration,
    reset: bool,
) -> (VecDeque<u64>, Option<String>) {
    let Some(path) = quarantine_state_path(cache_path) else {
        return (VecDeque::new(), None);
    };
    if reset {
        let _ = std::fs::remove_file(&path);
        return (VecDeque::new(), None);
    }
    if !path.exists() {
        return (VecDeque::new(), None);
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return (
            VecDeque::new(),
            Some(
                "McpServerQuarantined: unreadable quarantine state file; manual restart (--reset-quarantine) required."
                    .to_owned(),
            ),
        );
    };
    let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
        return (
            VecDeque::new(),
            Some(
                "McpServerQuarantined: corrupt quarantine state file; manual restart (--reset-quarantine) required."
                    .to_owned(),
            ),
        );
    };
    let now = now_epoch_ms();
    let window_ms = u64::try_from(window.as_millis()).unwrap_or(u64::MAX);
    let mut crashes = VecDeque::new();
    if let Some(arr) = v.get("crashTimestampsMs").and_then(Value::as_array) {
        for ts in arr.iter().filter_map(Value::as_u64) {
            if now.saturating_sub(ts) < window_ms {
                crashes.push_back(ts);
            }
        }
    }
    let quarantined = v
        .get("quarantinedReason")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    (crashes, quarantined)
}

pub(super) fn save_quarantine_state(
    cache_path: Option<&PathBuf>,
    window: Duration,
    max_crashes: usize,
    crashes: &mut VecDeque<u64>,
    quarantined: &mut Option<String>,
) {
    let Some(path) = quarantine_state_path(cache_path) else {
        return;
    };
    // Merge with any existing on-disk state so a non-quarantined proxy can NEVER erase
    // another concurrent proxy's crashes or established quarantine.
    let (disk_crashes, disk_quarantined) = load_quarantine_state(cache_path, window, false);
    if quarantined.is_none()
        && let Some(reason) = disk_quarantined
    {
        *quarantined = Some(reason);
    }
    let now_ms = now_epoch_ms();
    let window_ms = u64::try_from(window.as_millis()).unwrap_or(u64::MAX);
    let mut merged: Vec<u64> = disk_crashes
        .into_iter()
        .chain(crashes.iter().copied())
        .filter(|&ts| now_ms.saturating_sub(ts) < window_ms)
        .collect();
    merged.sort_unstable();
    merged.dedup();
    *crashes = merged.into_iter().collect();
    if quarantined.is_none() && max_crashes > 0 && crashes.len() >= max_crashes {
        *quarantined = Some(format!(
            "McpServerQuarantined: MCP server quarantined after {}/{} crashes within {}s; automatic restarts are disabled until manual restart.",
            crashes.len(),
            max_crashes,
            window.as_secs(),
        ));
    }

    let payload = json!({
        "crashTimestampsMs": crashes.iter().copied().collect::<Vec<u64>>(),
        "quarantinedReason": quarantined.as_deref(),
    });
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    static TMP_SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{seq}", std::process::id()));
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}
