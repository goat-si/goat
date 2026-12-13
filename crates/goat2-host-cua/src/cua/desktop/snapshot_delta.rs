//! Host-side bounded `snapshot --since` delta store and diff engine.
//!
//! Security & correctness invariants:
//! - Scoped strictly by `(thread_id, pid, window_id, snapshot_id)` so cross-thread or cross-window
//!   lookups fail closed with `SNAPSHOT_NOT_FOUND (reason: unknown)`.
//! - Never caches or hashes secure fields (`AXSecureTextField` role or subrole, or `secure: true`):
//!   all secure values are stripped before hashing or storage.
//! - Rejects caching any baseline larger than `MAX_BASELINE_BYTES` (1 MiB).
//! - Tracks explicit `expired` (TTL) and `pruned` (LRU eviction) tombstones so callers get exact
//!   `SNAPSHOT_NOT_FOUND` reasons (`expired`, `pruned`, `unknown`).
//! - Partial / filtered / query reads omit `removed` and `unchanged` and never overwrite a full
//!   window baseline.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ax_text::is_secure_ax_role_or_subrole;
use super::observe_read::DesktopRow;

/// Maximum serialized baseline size accepted into the cache (1 MiB).
pub const MAX_BASELINE_BYTES: usize = 1024 * 1024;
/// Default maximum cached baselines across a host.
pub const DEFAULT_MAX_ENTRIES: usize = 64;
/// Default TTL for cached baselines (5 minutes).
pub const DEFAULT_TTL_MS: i64 = 5 * 60 * 1000;
/// Maximum tombstones retained for `expired` / `pruned` diagnostics.
const MAX_TOMBSTONES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SnapshotScopeKey {
    pub thread_id: String,
    pub pid: u64,
    pub window_id: u64,
    pub snapshot_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRowDigest {
    pub key: String,
    pub role: String,
    pub name: String,
    pub text: Option<String>,
    pub enabled: Option<bool>,
    pub selected: Option<bool>,
    pub focused: Option<bool>,
    pub secure: bool,
}

impl SnapshotRowDigest {
    /// Builds a scrubbed row digest from a `DesktopRow`, redacting any secure field value so
    /// secrets are never cached or hashed. Keys on stable identity (never snapshot-scoped
    /// `driver_token`, which rotates per snapshot).
    pub fn from_desktop_row(
        row: &DesktopRow,
        subrole: Option<&str>,
        explicit_secure: bool,
    ) -> Self {
        let secure = explicit_secure || is_secure_ax_role_or_subrole(&row.role, subrole);
        let parent = row
            .parent
            .map_or_else(|| "root".to_owned(), |p| p.to_string());
        let key = if let Some(id) = row.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            format!("id:{id}:{}", row.role)
        } else if !secure && !row.name.trim().is_empty() {
            format!("name:{}:{}:{}", row.role, row.name.trim(), parent)
        } else {
            format!("pos:{}:{}:{}", row.role, parent, row.index.unwrap_or(0))
        };
        Self {
            key,
            role: row.role.clone(),
            name: if secure {
                String::new()
            } else {
                row.name.clone()
            },
            text: if secure { None } else { row.text.clone() },
            enabled: row.enabled,
            selected: row.selected,
            focused: row.focused,
            secure,
        }
    }

    /// Builds deterministically keyed scrubbed digests from `rows`, disambiguating duplicate
    /// non-id keys with `#2`/`#3` suffixes without relying on rotating `driver_token`s.
    pub fn build_list<'a>(
        rows: &[DesktopRow],
        subrole_of: impl Fn(&str) -> Option<&'a str>,
        explicit_secure_of: impl Fn(&DesktopRow, Option<&str>) -> bool,
    ) -> Vec<Self> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        rows.iter()
            .map(|row| {
                let subrole = subrole_of(&row.driver_token);
                let explicit = explicit_secure_of(row, subrole);
                let mut digest = Self::from_desktop_row(row, subrole, explicit);
                let occ = counts.entry(digest.key.clone()).or_insert(0);
                *occ += 1;
                if *occ > 1 {
                    digest.key = format!("{}#{}", digest.key, *occ);
                }
                digest
            })
            .collect()
    }

    fn to_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("key".into(), json!(self.key));
        obj.insert("role".into(), json!(self.role));
        if !self.secure && !self.name.is_empty() {
            obj.insert("name".into(), json!(self.name));
        }
        if !self.secure
            && let Some(text) = &self.text
        {
            obj.insert("text".into(), json!(text));
        }
        if let Some(enabled) = self.enabled {
            obj.insert("enabled".into(), json!(enabled));
        }
        if let Some(selected) = self.selected {
            obj.insert("selected".into(), json!(selected));
        }
        if let Some(focused) = self.focused {
            obj.insert("focused".into(), json!(focused));
        }
        if self.secure {
            obj.insert("secure".into(), json!(true));
        }
        Value::Object(obj)
    }

    fn approx_bytes(&self) -> usize {
        self.key.len()
            + self.role.len()
            + self.name.len()
            + self.text.as_ref().map_or(0, String::len)
            + 64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotNotFoundReason {
    Expired,
    Pruned,
    Unknown,
}

impl SnapshotNotFoundReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Expired => "expired",
            Self::Pruned => "pruned",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotNotFound {
    pub code: &'static str,
    pub reason: SnapshotNotFoundReason,
    pub since_snapshot_id: String,
}

impl SnapshotNotFound {
    pub fn to_json(&self) -> Value {
        json!({
            "code": self.code,
            "reason": self.reason.as_str(),
            "sinceSnapshotId": self.since_snapshot_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotDelta {
    pub since_snapshot_id: String,
    pub snapshot_id: String,
    pub partial: bool,
    pub unchanged: Option<bool>,
    pub added: Vec<SnapshotRowDigest>,
    pub updated: Vec<SnapshotRowDigest>,
    pub removed: Option<Vec<String>>,
}

impl SnapshotDelta {
    pub fn to_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("sinceSnapshotId".into(), json!(self.since_snapshot_id));
        obj.insert("snapshotId".into(), json!(self.snapshot_id));
        obj.insert("partial".into(), json!(self.partial));
        if let Some(unchanged) = self.unchanged {
            obj.insert("unchanged".into(), json!(unchanged));
        }
        obj.insert(
            "added".into(),
            Value::Array(self.added.iter().map(SnapshotRowDigest::to_json).collect()),
        );
        obj.insert(
            "updated".into(),
            Value::Array(
                self.updated
                    .iter()
                    .map(SnapshotRowDigest::to_json)
                    .collect(),
            ),
        );
        if let Some(removed) = &self.removed {
            obj.insert("removed".into(), json!(removed));
        }
        Value::Object(obj)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredBaseline {
    stored_at_ms: i64,
    rows: Vec<SnapshotRowDigest>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedSnapshotStore {
    entries: Vec<(SnapshotScopeKey, StoredBaseline)>,
    tombstones: Vec<(SnapshotScopeKey, SnapshotNotFoundReason)>,
}

/// Bounded in-memory cache of full-window scrubbed baselines for `snapshot --since`.
#[derive(Debug)]
pub struct SnapshotDeltaStore {
    max_entries: usize,
    ttl_ms: i64,
    entries: HashMap<SnapshotScopeKey, StoredBaseline>,
    order: VecDeque<SnapshotScopeKey>,
    tombstones: HashMap<SnapshotScopeKey, SnapshotNotFoundReason>,
    tombstone_order: VecDeque<SnapshotScopeKey>,
}

impl Default for SnapshotDeltaStore {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_ENTRIES, DEFAULT_TTL_MS)
    }
}

impl SnapshotDeltaStore {
    pub fn new(max_entries: usize, ttl_ms: i64) -> Self {
        Self {
            max_entries: max_entries.max(1),
            ttl_ms: ttl_ms.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
            tombstones: HashMap::new(),
            tombstone_order: VecDeque::new(),
        }
    }

    fn record_tombstone(&mut self, key: SnapshotScopeKey, reason: SnapshotNotFoundReason) {
        if !self.tombstones.contains_key(&key) {
            if self.tombstone_order.len() >= MAX_TOMBSTONES
                && let Some(old) = self.tombstone_order.pop_front()
            {
                self.tombstones.remove(&old);
            }
            self.tombstone_order.push_back(key.clone());
        }
        self.tombstones.insert(key, reason);
    }

    /// Stores a scrubbed full-window baseline. Returns `false` if omitted (oversized > 1 MiB or
    /// empty snapshot_id). Partial reads must NEVER be recorded here.
    pub fn record_full_baseline(
        &mut self,
        key: SnapshotScopeKey,
        rows: Vec<SnapshotRowDigest>,
        now_ms: i64,
    ) -> bool {
        if key.snapshot_id.trim().is_empty() {
            return false;
        }
        let approx: usize = rows.iter().map(SnapshotRowDigest::approx_bytes).sum();
        if approx > MAX_BASELINE_BYTES {
            return false;
        }
        self.tombstones.remove(&key);
        if self.entries.contains_key(&key) {
            self.order.retain(|k| k != &key);
        }
        while self.entries.len() >= self.max_entries {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
                self.record_tombstone(evicted, SnapshotNotFoundReason::Pruned);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(
            key,
            StoredBaseline {
                stored_at_ms: now_ms,
                rows,
            },
        );
        true
    }

    /// Computes a delta against `since_key`.
    /// - Returns `Err(SnapshotNotFound)` with `expired`, `pruned`, or `unknown` if missing.
    /// - When `partial == true`, omits `removed` and `unchanged`.
    pub fn diff_since(
        &mut self,
        since_key: &SnapshotScopeKey,
        current_snapshot_id: &str,
        current_rows: &[SnapshotRowDigest],
        partial: bool,
        now_ms: i64,
    ) -> Result<SnapshotDelta, SnapshotNotFound> {
        let missing = |reason| SnapshotNotFound {
            code: "SNAPSHOT_NOT_FOUND",
            reason,
            since_snapshot_id: since_key.snapshot_id.clone(),
        };
        if let Some(entry) = self.entries.get(since_key) {
            if now_ms.saturating_sub(entry.stored_at_ms) > self.ttl_ms {
                self.entries.remove(since_key);
                self.order.retain(|k| k != since_key);
                self.record_tombstone(since_key.clone(), SnapshotNotFoundReason::Expired);
                return Err(missing(SnapshotNotFoundReason::Expired));
            }
            let base_map: HashMap<&str, &SnapshotRowDigest> =
                entry.rows.iter().map(|r| (r.key.as_str(), r)).collect();
            let curr_map: HashMap<&str, &SnapshotRowDigest> =
                current_rows.iter().map(|r| (r.key.as_str(), r)).collect();

            let mut added = Vec::new();
            let mut updated = Vec::new();
            for row in current_rows {
                match base_map.get(row.key.as_str()) {
                    None => added.push(row.clone()),
                    Some(prev) => {
                        // Never emit updates driven by redacted secure values.
                        if !row.secure && !prev.secure && *prev != row {
                            updated.push(row.clone());
                        }
                    }
                }
            }

            if partial {
                return Ok(SnapshotDelta {
                    since_snapshot_id: since_key.snapshot_id.clone(),
                    snapshot_id: current_snapshot_id.to_owned(),
                    partial: true,
                    unchanged: None,
                    added,
                    updated,
                    removed: None,
                });
            }

            let removed: Vec<String> = entry
                .rows
                .iter()
                .filter(|r| !curr_map.contains_key(r.key.as_str()))
                .map(|r| r.key.clone())
                .collect();
            let unchanged = added.is_empty() && updated.is_empty() && removed.is_empty();
            return Ok(SnapshotDelta {
                since_snapshot_id: since_key.snapshot_id.clone(),
                snapshot_id: current_snapshot_id.to_owned(),
                partial: false,
                unchanged: Some(unchanged),
                added,
                updated,
                removed: Some(removed),
            });
        }

        let reason = self
            .tombstones
            .get(since_key)
            .copied()
            .unwrap_or(SnapshotNotFoundReason::Unknown);
        Err(missing(reason))
    }

    /// Purges all baselines for a specific `(thread_id, pid, window_id)` (on window refusal/unbind).
    pub fn purge_window(&mut self, thread_id: &str, pid: u64, window_id: u64) {
        self.entries
            .retain(|k, _| !(k.thread_id == thread_id && k.pid == pid && k.window_id == window_id));
        self.order
            .retain(|k| !(k.thread_id == thread_id && k.pid == pid && k.window_id == window_id));
    }

    /// Purges all baselines and tombstones (on emergency stop, screen lock, disable, shutdown).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.tombstones.clear();
        self.tombstone_order.clear();
    }

    /// Loads a scrubbed CLI baseline cache from `path` (malformed/symlink/oversized files fall back empty).
    pub fn load_from_file(path: &Path) -> Self {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return Self::default();
        };
        if !meta.file_type().is_file() || meta.len() > (MAX_BASELINE_BYTES as u64 * 4) {
            return Self::default();
        }
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let Ok(persisted) = serde_json::from_slice::<PersistedSnapshotStore>(&bytes) else {
            return Self::default();
        };
        let mut store = Self::default();
        for (key, baseline) in persisted.entries {
            if store.entries.len() >= store.max_entries {
                break;
            }
            let rows: Vec<SnapshotRowDigest> = baseline
                .rows
                .into_iter()
                .map(|mut r| {
                    if r.secure {
                        r.name.clear();
                        r.text = None;
                    }
                    r
                })
                .collect();
            store.order.push_back(key.clone());
            store.entries.insert(
                key,
                StoredBaseline {
                    stored_at_ms: baseline.stored_at_ms,
                    rows,
                },
            );
        }
        for (key, reason) in persisted.tombstones.into_iter().take(MAX_TOMBSTONES) {
            store.record_tombstone(key, reason);
        }
        store
    }

    /// Persists the scrubbed baseline cache atomically (`0600` on Unix) for cross-invocation
    /// `goat2 computer-use snapshot --since <id>` CLI calls.
    pub fn save_to_file(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let persisted = PersistedSnapshotStore {
            entries: self
                .order
                .iter()
                .filter_map(|k| self.entries.get(k).map(|v| (k.clone(), v.clone())))
                .collect(),
            tombstones: self
                .tombstone_order
                .iter()
                .filter_map(|k| self.tombstones.get(k).map(|v| (k.clone(), *v)))
                .collect(),
        };
        let bytes = serde_json::to_vec(&persisted).map_err(std::io::Error::other)?;
        let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
        #[cfg(unix)]
        {
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt as _;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&tmp, &bytes)?;
        }
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(snap: &str) -> SnapshotScopeKey {
        SnapshotScopeKey {
            thread_id: "thr_1".into(),
            pid: 42,
            window_id: 7,
            snapshot_id: snap.into(),
        }
    }

    fn row(token: &str, role: &str, name: &str, text: Option<&str>) -> SnapshotRowDigest {
        let dr = DesktopRow {
            role: role.into(),
            name: name.into(),
            text: text.map(str::to_owned),
            driver_token: token.into(),
            ..Default::default()
        };
        SnapshotRowDigest::from_desktop_row(&dr, None, false)
    }

    #[test]
    fn computes_unchanged_added_updated_removed_and_partial_omission() {
        let mut store = SnapshotDeltaStore::new(4, 10_000);
        let base = vec![
            row("t1", "AXButton", "Save", None),
            row("t2", "AXTextField", "Title", Some("v1")),
        ];
        assert!(store.record_full_baseline(scope("s1"), base.clone(), 1_000));

        let same = store
            .diff_since(&scope("s1"), "s2", &base, false, 2_000)
            .unwrap();
        assert_eq!(same.unchanged, Some(true));
        assert!(same.added.is_empty());
        assert!(same.updated.is_empty());
        assert_eq!(same.removed.as_deref(), Some(&[][..]));

        let next = vec![
            row("t2", "AXTextField", "Title", Some("v2")),
            row("t3", "AXButton", "Publish", None),
        ];
        let diff = store
            .diff_since(&scope("s1"), "s3", &next, false, 3_000)
            .unwrap();
        assert_eq!(diff.unchanged, Some(false));
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.updated.len(), 1);
        assert_eq!(
            diff.removed.as_deref(),
            Some(&["name:AXButton:Save:root".to_owned()][..])
        );

        // Partial read omits `removed` and `unchanged`.
        let partial = store
            .diff_since(&scope("s1"), "s4", &next, true, 3_000)
            .unwrap();
        assert_eq!(partial.unchanged, None);
        assert_eq!(partial.removed, None);
        assert_eq!(partial.added.len(), 1);
    }

    #[test]
    fn enforces_ttl_pruned_unknown_oversized_and_secure_scrubbing() {
        let mut store = SnapshotDeltaStore::new(1, 1_000);
        let secure_dr = DesktopRow {
            role: "AXTextField".into(),
            name: "Password".into(),
            text: Some("super-secret-pw".into()),
            driver_token: "sec1".into(),
            ..Default::default()
        };
        let scrubbed =
            SnapshotRowDigest::from_desktop_row(&secure_dr, Some("AXSecureTextField"), false);
        assert!(scrubbed.secure);
        assert!(scrubbed.text.is_none());
        assert!(scrubbed.name.is_empty());
        assert!(!scrubbed.to_json().to_string().contains("super-secret-pw"));

        // Oversized (> 1 MiB) baseline is not cached.
        let huge = vec![row(
            "big",
            "AXTextArea",
            "Doc",
            Some(&"x".repeat(MAX_BASELINE_BYTES + 1)),
        )];
        assert!(!store.record_full_baseline(scope("huge"), huge, 100));

        // Pruned eviction produces `reason: pruned`.
        assert!(store.record_full_baseline(scope("s1"), vec![scrubbed.clone()], 100));
        assert!(store.record_full_baseline(scope("s2"), vec![scrubbed.clone()], 200));
        let err_pruned = store
            .diff_since(
                &scope("s1"),
                "s3",
                std::slice::from_ref(&scrubbed),
                false,
                300,
            )
            .unwrap_err();
        assert_eq!(err_pruned.code, "SNAPSHOT_NOT_FOUND");
        assert_eq!(err_pruned.reason, SnapshotNotFoundReason::Pruned);

        // TTL expiry produces `reason: expired`.
        let err_expired = store
            .diff_since(
                &scope("s2"),
                "s4",
                std::slice::from_ref(&scrubbed),
                false,
                2_000,
            )
            .unwrap_err();
        assert_eq!(err_expired.reason, SnapshotNotFoundReason::Expired);

        // Unknown snapshot produces `reason: unknown`.
        let err_unknown = store
            .diff_since(&scope("never"), "s5", &[scrubbed], false, 2_000)
            .unwrap_err();
        assert_eq!(err_unknown.reason, SnapshotNotFoundReason::Unknown);
    }
}
