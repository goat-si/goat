//! Persistent cursor and incremental parser state for the host-internal Usage Ledger.
//!
//! Each discovered JSONL log file has a [`FileCursor`] tracking the last committed byte
//! offset, file identity (size, mtime, inode/device on Unix, and a SHA-256 prefix digest),
//! parser watermarks, and the normalized [`UsageEvent`]s extracted up to that offset.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::types::{UsageEvent, UsageProvider};

/// On-disk schema version for [`CursorStore`].
pub const CURSOR_SCHEMA_VERSION: u32 = 3;

/// Maximum number of leading bytes hashed to detect in-place log rotation or rewrite.
pub const HEAD_HASH_MAX_BYTES: usize = 4096;

/// Last observed cumulative token totals from a Codex `token_count` event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexCumulativeTotals {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub total_tokens: u64,
}

/// Per-file parser state carried across incremental scans.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileParserState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_codex_totals: Option<CodexCumulativeTotals>,
    /// True once the first `session_meta` line in a Codex rollout has been observed so
    /// copied ancestor `session_meta` lines in forked rollouts do not overwrite `session_id`.
    #[serde(default)]
    pub saw_session_meta: bool,
    /// True while suppressing the initial copied `token_count` burst of a forked or
    /// subagent Codex rollout.
    #[serde(default)]
    pub suppress_fork_copies: bool,
    /// Anchor timestamp (UTC epoch milliseconds) for detecting the end of a forked
    /// Codex rollout's copied history burst.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_copy_anchor_ms: Option<i64>,
}

/// Incremental scan state and cached normalized events for a single JSONL log file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCursor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<UsageProvider>,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub file_len: u64,
    #[serde(default)]
    pub head_len: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inode: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dev: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_secs: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_nanos: Option<u32>,
    #[serde(default)]
    pub parser: FileParserState,
    #[serde(default)]
    pub events: Vec<UsageEvent>,
}

impl FileCursor {
    /// Insert a new event or merge it in-place into an existing event sharing the same
    /// `dedup_key` (keeping component-wise token maximums), using an optional per-scan
    /// index map for O(1) lookups.
    ///
    /// Returns `true` when a new logical event was added, or `false` when an existing
    /// event was updated in-place.
    pub fn upsert_event_indexed(
        &mut self,
        event: UsageEvent,
        dedup_index: &mut HashMap<String, usize>,
    ) -> bool {
        if let Some(key) = event.dedup_key.as_deref() {
            if let Some(&idx) = dedup_index.get(key)
                && let Some(existing) = self.events.get_mut(idx)
            {
                existing.merge_duplicate(&event);
                return false;
            }
            let idx = self.events.len();
            dedup_index.insert(key.to_owned(), idx);
            self.events.push(event);
            return true;
        }
        self.events.push(event);
        true
    }

    /// Build a `dedup_key -> index` lookup table for events already stored in this cursor.
    pub fn build_dedup_index(&self) -> HashMap<String, usize> {
        let mut index = HashMap::new();
        for (idx, event) in self.events.iter().enumerate() {
            if let Some(key) = event.dedup_key.as_deref() {
                index.insert(key.to_owned(), idx);
            }
        }
        index
    }

    /// Insert a new event or merge it in-place into an existing event sharing the same
    /// `dedup_key` (keeping component-wise token maximums).
    ///
    /// Returns `true` when a new logical event was added, or `false` when an existing
    /// event was updated in-place.
    pub fn upsert_event(&mut self, event: UsageEvent) -> bool {
        if let Some(key) = event.dedup_key.as_deref()
            && let Some(existing) = self
                .events
                .iter_mut()
                .rev()
                .find(|existing| existing.dedup_key.as_deref() == Some(key))
        {
            existing.merge_duplicate(&event);
            return false;
        }
        self.events.push(event);
        true
    }
}

/// Serialized collection of per-file cursors keyed by normalized file path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorStore {
    pub version: u32,
    #[serde(default)]
    pub files: BTreeMap<String, FileCursor>,
    /// Historical cursors preserved when source log files are rotated away or deleted so
    /// already-recorded usage totals survive log rotation while retaining file identity
    /// (`dev`/`inode` and `head_hash`) to avoid double-counting if a file later reappears.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archived_files: Vec<FileCursor>,
}

impl Default for CursorStore {
    fn default() -> Self {
        Self {
            version: CURSOR_SCHEMA_VERSION,
            files: BTreeMap::new(),
            archived_files: Vec::new(),
        }
    }
}

impl CursorStore {
    /// Load a cursor store from `path`, gracefully falling back to an empty store when
    /// the file is missing, unreadable, malformed, or uses a different schema version.
    pub fn load(path: &Path) -> Self {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "failed to read usage ledger cursor file; starting fresh"
                );
                return Self::default();
            }
        };

        let store: Self = match serde_json::from_slice(&bytes) {
            Ok(store) => store,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "invalid usage ledger cursor JSON; starting fresh"
                );
                return Self::default();
            }
        };

        if store.version != CURSOR_SCHEMA_VERSION {
            tracing::warn!(
                found_version = store.version,
                expected_version = CURSOR_SCHEMA_VERSION,
                "usage ledger cursor schema version mismatch; starting fresh"
            );
            return Self::default();
        }

        store
    }

    /// Atomically persist the cursor store to `path` with `0o600` permissions on Unix.
    pub fn save_atomic(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }

        let body = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("usage-ledger-cursor.json");
        let tmp_name = format!("{file_name}.tmp.{}", Uuid::new_v4());
        let tmp_path = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
            _ => PathBuf::from(tmp_name),
        };

        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let write_result = (|| -> std::io::Result<()> {
            let mut file = options.open(&tmp_path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(&body)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp_path, path)?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && let Ok(dir) = File::open(parent)
        {
            let _ = dir.sync_all();
        }

        Ok(())
    }
}

/// Seek `file` to byte 0 and return the lowercase hex SHA-256 digest of its first `len` bytes.
pub fn compute_head_hash(file: &mut File, len: u64) -> std::io::Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut remaining = len;
    let mut buf = [0u8; 4096];

    while remaining > 0 {
        let to_read = usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
        file.read_exact(&mut buf[..to_read])?;
        hasher.update(&buf[..to_read]);
        remaining -= to_read as u64;
    }

    Ok(bytes_to_lower_hex(&hasher.finalize()))
}

fn bytes_to_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
