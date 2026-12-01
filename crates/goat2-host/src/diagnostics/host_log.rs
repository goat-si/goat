//! Structured `host.jsonl` diagnostic ring buffer and rotating file writer.
//!
//! All messages and structured field values are scrubbed through `goat2_secret_redaction`
//! before they enter the in-memory ring buffer or reach disk.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::util::{make_log_room, now_rfc3339, older_log};

/// Maximum size of the active `host.jsonl` file before rotation to `host.jsonl.1`.
pub const HOST_LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Default number of structured entries retained in memory for diagnostic snapshots.
pub const DEFAULT_RING_CAPACITY: usize = 512;

/// Severity level for structured host diagnostic log entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostLogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl HostLogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

/// One redacted structured diagnostic log entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLogEntry {
    pub at: String,
    pub level: HostLogLevel,
    pub category: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Value>,
}

/// Runtime statistics for `host.jsonl` and its in-memory ring buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLogStats {
    pub path: String,
    pub ring_len: usize,
    pub ring_capacity: usize,
    pub total_written: u64,
    pub dropped_on_error: u64,
    pub current_file_bytes: u64,
    pub rotated_file_bytes: u64,
}

struct FileState {
    handle: Option<(File, u64)>,
    total_written: u64,
    dropped_on_error: u64,
}

struct Inner {
    path: PathBuf,
    max_bytes: u64,
    ring_capacity: usize,
    ring: Mutex<VecDeque<HostLogEntry>>,
    file: Mutex<FileState>,
}

/// Thread-safe, clonable writer for `<data_dir>/logs/host.jsonl` and its recent-entry ring.
#[derive(Clone)]
pub struct HostLogWriter {
    inner: Arc<Inner>,
}

impl HostLogWriter {
    /// Open `<data_dir>/logs/host.jsonl` with default rotation size and ring capacity.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        Self::open_capped(data_dir, HOST_LOG_MAX_BYTES, DEFAULT_RING_CAPACITY)
    }

    /// Open `<data_dir>/logs/host.jsonl` with explicit file byte cap and in-memory ring capacity.
    pub fn open_capped(data_dir: &Path, max_bytes: u64, ring_capacity: usize) -> io::Result<Self> {
        let dir = data_dir.join("logs");
        fs::create_dir_all(&dir)?;
        let path = dir.join("host.jsonl");
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let len = file.metadata()?.len();
        Ok(Self {
            inner: Arc::new(Inner {
                path,
                max_bytes,
                ring_capacity,
                ring: Mutex::new(VecDeque::with_capacity(ring_capacity.min(1024))),
                file: Mutex::new(FileState {
                    handle: Some((file, len)),
                    total_written: 0,
                    dropped_on_error: 0,
                }),
            }),
        })
    }

    /// Path to the active `host.jsonl` file.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Record a diagnostic entry after redacting secrets in `category`, `message`, and `fields`.
    pub fn record(
        &self,
        level: HostLogLevel,
        category: impl AsRef<str>,
        message: impl AsRef<str>,
        fields: Option<Value>,
    ) {
        let redacted_category = goat2_secret_redaction::redact_text(category.as_ref());
        let redacted_message = goat2_secret_redaction::redact_text(message.as_ref());
        let redacted_fields = fields.map(|mut value| {
            goat2_secret_redaction::redact_json_credentials(&mut value);
            value
        });

        let entry = HostLogEntry {
            at: now_rfc3339(),
            level,
            category: redacted_category,
            message: redacted_message,
            fields: redacted_fields,
        };

        if self.inner.ring_capacity > 0 {
            let mut ring = self.inner.ring.lock().unwrap_or_else(|e| e.into_inner());
            ring.push_back(entry.clone());
            while ring.len() > self.inner.ring_capacity {
                ring.pop_front();
            }
        }

        let mut line = match serde_json::to_string(&entry) {
            Ok(serialized) => serialized,
            Err(_) => {
                let mut state = self.inner.file.lock().unwrap_or_else(|e| e.into_inner());
                state.dropped_on_error = state.dropped_on_error.saturating_add(1);
                return;
            }
        };
        line.push('\n');
        let add = line.len() as u64;

        let mut state = self.inner.file.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_, current_len)) = state.handle.as_ref() else {
            state.dropped_on_error = state.dropped_on_error.saturating_add(1);
            return;
        };

        if add > self.inner.max_bytes {
            state.dropped_on_error = state.dropped_on_error.saturating_add(1);
            return;
        }

        match make_log_room(&self.inner.path, *current_len, add, self.inner.max_bytes) {
            Err(_) => {
                state.handle = None;
                state.dropped_on_error = state.dropped_on_error.saturating_add(1);
                return;
            }
            Ok(true) => {
                match OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.inner.path)
                {
                    Ok(fresh) => {
                        state.handle = Some((fresh, 0));
                    }
                    Err(_) => {
                        state.handle = None;
                        state.dropped_on_error = state.dropped_on_error.saturating_add(1);
                        return;
                    }
                }
            }
            Ok(false) => {}
        }

        let write_ok = if let Some((file, len)) = state.handle.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                *len = len.saturating_add(add);
                true
            } else {
                false
            }
        } else {
            false
        };

        if write_ok {
            state.total_written = state.total_written.saturating_add(1);
        } else {
            state.dropped_on_error = state.dropped_on_error.saturating_add(1);
        }
    }

    /// Return the matching tail of in-memory log entries in chronological order (oldest to newest),
    /// capped at `limit`.
    pub fn recent(
        &self,
        limit: usize,
        min_level: Option<HostLogLevel>,
        category: Option<&str>,
    ) -> Vec<HostLogEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let ring = self.inner.ring.lock().unwrap_or_else(|e| e.into_inner());
        let mut matched: Vec<HostLogEntry> = ring
            .iter()
            .rev()
            .filter(|entry| min_level.is_none_or(|min| entry.level >= min))
            .filter(|entry| category.is_none_or(|cat| entry.category == cat))
            .take(limit)
            .cloned()
            .collect();
        matched.reverse();
        matched
    }

    /// Snapshot current ring and file statistics.
    pub fn stats(&self) -> HostLogStats {
        let ring_len = self
            .inner
            .ring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        let (total_written, dropped_on_error, tracked_len) = {
            let state = self.inner.file.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.total_written,
                state.dropped_on_error,
                state.handle.as_ref().map_or(0, |(_, len)| *len),
            )
        };
        let current_file_bytes = fs::metadata(&self.inner.path)
            .map(|m| m.len())
            .unwrap_or(tracked_len);
        let rotated_file_bytes = fs::metadata(older_log(&self.inner.path))
            .map(|m| m.len())
            .unwrap_or(0);
        HostLogStats {
            path: self.inner.path.display().to_string(),
            ring_len,
            ring_capacity: self.inner.ring_capacity,
            total_written,
            dropped_on_error,
            current_file_bytes,
            rotated_file_bytes,
        }
    }
}
