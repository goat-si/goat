//! Dream watermark and cursor stores under `.dream/`.

use super::*;

/// On-disk JSON envelope for `<memory_root>/.dream/watermarks.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WatermarkFile {
    version: u32,
    #[serde(default)]
    watermarks: BTreeMap<String, MemoryDreamWatermark>,
}

/// Symlink-safe atomic store for per-thread consolidation watermarks.
#[derive(Debug, Clone)]
pub struct DreamWatermarkStore {
    memory_root: PathBuf,
}

impl DreamWatermarkStore {
    /// Creates a watermark store rooted at `<memory_root>/.dream/watermarks.json`.
    pub fn new(memory_root: PathBuf) -> Self {
        Self { memory_root }
    }

    /// Returns the expected absolute path of `watermarks.json`.
    pub fn path(&self) -> PathBuf {
        self.memory_root.join(WATERMARK_REL_PATH)
    }

    /// Loads persisted per-thread watermarks (empty map if not yet initialized).
    pub fn load(&self) -> Result<BTreeMap<String, MemoryDreamWatermark>, MemoryError> {
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(WATERMARK_REL_PATH))?;
        let raw = match fs::read_to_string(&abs) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(MemoryError::Io(e)),
        };
        if raw.trim().is_empty() {
            return Ok(BTreeMap::new());
        }
        let parsed: WatermarkFile = serde_json::from_str(&raw)?;
        if parsed.version > WATERMARK_SCHEMA_VERSION {
            return Err(MemoryError::InvalidRequest(format!(
                "unsupported dream watermark schema version {}",
                parsed.version
            )));
        }
        Ok(parsed.watermarks)
    }

    /// Atomically persists per-thread watermarks via temp-file write + `sync_all` + rename,
    /// refusing any symlink along the path.
    pub fn save(
        &self,
        watermarks: &BTreeMap<String, MemoryDreamWatermark>,
    ) -> Result<(), MemoryError> {
        ensure_dir_no_symlinks(&self.memory_root, Path::new(WATERMARK_DIR))?;
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(WATERMARK_REL_PATH))?;
        let parent_dir = abs.parent().ok_or_else(|| MemoryError::InvalidPath {
            path: WATERMARK_REL_PATH.to_owned(),
            reason: "missing parent directory".to_owned(),
        })?;

        let payload = WatermarkFile {
            version: WATERMARK_SCHEMA_VERSION,
            watermarks: watermarks.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&payload)?;

        let tmp_path = parent_dir.join(format!(".tmp.{}", Uuid::new_v4().simple()));
        let write_res = (|| -> std::io::Result<()> {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            f.write_all(&bytes)?;
            f.write_all(b"\n")?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp_path, &abs)?;
            if let Ok(dir_handle) = File::open(parent_dir) {
                let _ = dir_handle.sync_all();
            }
            Ok(())
        })();

        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(MemoryError::Io(err));
        }
        Ok(())
    }
}

pub(super) fn ensure_dir_no_symlinks(root: &Path, rel_dir: &Path) -> Result<PathBuf, MemoryError> {
    let target = resolve_no_symlinks(root, rel_dir)?;
    if !root.exists() {
        fs::create_dir_all(root)?;
    }
    let mut cur = root.to_path_buf();
    for comp in rel_dir.components() {
        if let Component::Normal(part) = comp {
            cur.push(part);
            match fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(MemoryError::SymlinkRefused {
                            path: cur.display().to_string(),
                        });
                    }
                    if !meta.is_dir() {
                        return Err(MemoryError::InvalidPath {
                            path: cur.display().to_string(),
                            reason: "expected directory component".to_owned(),
                        });
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fs::create_dir(&cur)?;
                }
                Err(e) => return Err(MemoryError::Io(e)),
            }
        }
    }
    Ok(target)
}

// ---------------------------------------------------------------------------
// Memory v2 Home-Leader Transactional Dreaming
// ---------------------------------------------------------------------------

/// Pause after this many full sweeps without progress, until new input or a manual run.
pub const DREAM_MAX_CONSECUTIVE_STALLED_RUNS: u32 = 3;
/// Short cooldown (5 minutes) between automatic backlog-drain batches when forward progress is made.
pub const DREAM_BACKLOG_DRAIN_COOLDOWN_SECS: i64 = 5 * 60;
/// Base exponential backoff (1 hour) when a bounded/deferred run consumes zero new entries.
pub const DREAM_STALL_BACKOFF_BASE_SECS: i64 = 3_600;
/// Maximum exponential backoff cap (24 hours) for stalled runs.
pub const DREAM_STALL_BACKOFF_MAX_SECS: i64 = 24 * 3_600;

/// Sidecar cursor persisted at `<memory_root>/.dream/cursor.json`.
/// Tracks consumed episodic entry IDs without ever mutating append-only episodic shards.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DreamCursor {
    pub version: u32,
    #[serde(default)]
    pub dream_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_dream_at: Option<String>,
    #[serde(default)]
    pub completed_sessions_since_dream: u32,
    #[serde(default)]
    pub consumed_entry_ids: BTreeSet<String>,
    /// True when the last run left unconsumed episodic entries (bounded batch or deferred failures)
    /// and automatic backlog drain is still active.
    #[serde(default)]
    pub backlog_remaining: bool,
    /// Consecutive runs that consumed zero new unique entry IDs while backlog remained.
    #[serde(default)]
    pub consecutive_stalled_runs: u32,
    /// Consecutive complete sweeps over the sorted unconsumed backlog that consumed zero new
    /// unique entry IDs. Automatic draining halts only once full sweeps stall (`>= 3`), so a
    /// prefix of >1,500 failing entries never starves healthy entries later in the queue.
    #[serde(default)]
    pub consecutive_stalled_sweeps: u32,
    /// Earliest RFC3339 timestamp when the next automatic backlog-drain or retry run may execute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_eligible_at: Option<String>,
    /// Legacy rolling fair-traversal watermark (entry ID only). Kept for cursor backwards
    /// compatibility; superseded by `last_attempted_sort_key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_attempted_after_id: Option<String>,
    /// Sortable rolling fair-traversal watermark (`<priority>|<observed_date>|<entry_id>`).
    /// Persists the exact scan position independently of whether the last attempted entry was
    /// consumed and removed from the unconsumed set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_attempted_sort_key: Option<String>,
    /// RFC3339 stamp of the last admitted Pressure Dream (persisted before the run starts, so a
    /// crash or restart cannot admit another one inside the spacing window).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pressure_dream_at: Option<String>,
    /// One-time existing-user store cleanup migration version (`0` for pre-20261212.2 stores,
    /// `1` once the idempotent cleanup audit has completed).
    #[serde(default)]
    pub cleanup_migration_version: u32,
    /// One-time bounded recovery version for recently 0-edit-consumed episodic entries (`0` on
    /// upgraded legacy cursors, `1` on new cursors and once recovery has completed).
    #[serde(default)]
    pub zero_edit_recovery_version: u32,
}

impl Default for DreamCursor {
    fn default() -> Self {
        Self {
            version: CURSOR_SCHEMA_VERSION,
            dream_epoch: 0,
            last_dream_at: None,
            completed_sessions_since_dream: 0,
            consumed_entry_ids: BTreeSet::new(),
            backlog_remaining: false,
            consecutive_stalled_runs: 0,
            consecutive_stalled_sweeps: 0,
            next_eligible_at: None,
            last_attempted_after_id: None,
            last_attempted_sort_key: None,
            last_pressure_dream_at: None,
            cleanup_migration_version: DREAM_CLEANUP_MIGRATION_VERSION,
            zero_edit_recovery_version: DREAM_ZERO_EDIT_RECOVERY_VERSION,
        }
    }
}

impl DreamCursor {
    fn resume_after_append(&mut self) {
        if self.consecutive_stalled_sweeps >= DREAM_MAX_CONSECUTIVE_STALLED_RUNS {
            self.consecutive_stalled_sweeps = 0;
            self.backlog_remaining = true;
        }
    }

    /// Returns `true` when the automatic dreaming gate is satisfied:
    /// - Either active backlog drain (`backlog_remaining && consecutive_stalled_runs < 3`) has
    ///   passed its durable `next_eligible_at` cooldown/backoff, OR
    /// - The normal cadence (`enabled && >= interval && >= min_sessions`) is satisfied and not in
    ///   backoff.
    pub fn should_auto_dream(
        &self,
        now: DateTime<Utc>,
        dream_enabled: bool,
        interval_secs: u64,
        min_sessions: u32,
    ) -> bool {
        if !dream_enabled || self.consecutive_stalled_sweeps >= DREAM_MAX_CONSECUTIVE_STALLED_RUNS {
            return false;
        }
        if let Some(ref eligible_str) = self.next_eligible_at
            && let Ok(eligible_dt) = DateTime::parse_from_rfc3339(eligible_str)
            && now < eligible_dt.with_timezone(&Utc)
        {
            return false;
        }
        if self.backlog_remaining {
            return true;
        }
        if self.completed_sessions_since_dream < min_sessions {
            return false;
        }
        let Some(ref last_str) = self.last_dream_at else {
            return true;
        };
        let Ok(last_dt) = DateTime::parse_from_rfc3339(last_str) else {
            return true;
        };
        let elapsed = now.signed_duration_since(last_dt.with_timezone(&Utc));
        elapsed.num_seconds() >= interval_secs as i64
    }

    /// Updates durable backlog-drain, progress, exponential backoff, and fair-traversal cursor
    /// state after a transactional dream run completes.
    ///
    /// Progress is defined strictly as `unique_consumed_count > 0` (never transient file edits).
    pub fn record_run_progress(
        &mut self,
        now: DateTime<Utc>,
        unique_consumed_count: usize,
        has_more_unconsumed: bool,
        reached_tail: bool,
        last_scanned_sort_key: Option<String>,
        last_scanned_entry_id: Option<String>,
    ) {
        let made_progress = unique_consumed_count > 0;
        if !has_more_unconsumed {
            self.backlog_remaining = false;
            self.consecutive_stalled_runs = 0;
            self.consecutive_stalled_sweeps = 0;
            self.next_eligible_at = None;
            self.last_attempted_after_id = None;
            self.last_attempted_sort_key = None;
            self.completed_sessions_since_dream = 0;
            return;
        }
        // Advance rolling watermark so next run starts strictly after the batch we just attempted,
        // even if the last entry in that batch succeeded and is no longer in the unconsumed set.
        self.last_attempted_sort_key = last_scanned_sort_key;
        self.last_attempted_after_id = last_scanned_entry_id;
        if made_progress {
            self.backlog_remaining = true;
            self.consecutive_stalled_runs = 0;
            self.consecutive_stalled_sweeps = 0;
            let next_dt = now + chrono::Duration::seconds(DREAM_BACKLOG_DRAIN_COOLDOWN_SECS);
            self.next_eligible_at = Some(format_rfc3339(next_dt));
            self.completed_sessions_since_dream = 0;
        } else {
            self.consecutive_stalled_runs = self.consecutive_stalled_runs.saturating_add(1);
            if reached_tail {
                self.consecutive_stalled_sweeps = self.consecutive_stalled_sweeps.saturating_add(1);
            }
            let shift = self.consecutive_stalled_runs.saturating_sub(1).min(5);
            let backoff_secs = (DREAM_STALL_BACKOFF_BASE_SECS.saturating_mul(1i64 << shift))
                .min(DREAM_STALL_BACKOFF_MAX_SECS);
            let next_dt = now + chrono::Duration::seconds(backoff_secs);
            self.next_eligible_at = Some(format_rfc3339(next_dt));
            if self.consecutive_stalled_sweeps >= DREAM_MAX_CONSECUTIVE_STALLED_RUNS {
                // Halt automatic retry loops only after 3 full sweeps across the entire backlog
                // produced zero progress (so a long prefix of failing entries cannot starve tail
                // entries); new input re-arms draining after backoff.
                self.backlog_remaining = false;
            } else {
                self.backlog_remaining = true;
            }
        }
    }
}

/// Symlink-safe atomic store for `<memory_root>/.dream/cursor.json`.
///
/// Every load-modify-save goes through [`DreamCursorStore::update`], which holds a process-wide
/// lock, so turn settlement, Pressure Dream stamps and dream commits never overwrite each other.
#[derive(Debug, Clone)]
pub struct DreamCursorStore {
    memory_root: PathBuf,
}

static CURSOR_UPDATE_LOCK: Mutex<()> = Mutex::new(());

impl DreamCursorStore {
    pub fn new(memory_root: PathBuf) -> Self {
        Self { memory_root }
    }

    pub fn path(&self) -> PathBuf {
        self.memory_root.join(DREAM_CURSOR_REL_PATH)
    }

    pub fn load(&self) -> Result<DreamCursor, MemoryError> {
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_CURSOR_REL_PATH))?;
        let raw = match fs::read_to_string(&abs) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DreamCursor::default()),
            Err(e) => return Err(MemoryError::Io(e)),
        };
        if raw.trim().is_empty() {
            return Ok(DreamCursor::default());
        }
        let parsed: DreamCursor = serde_json::from_str(&raw)?;
        if parsed.version > CURSOR_SCHEMA_VERSION {
            return Err(MemoryError::InvalidRequest(format!(
                "unsupported dream cursor schema version {}",
                parsed.version
            )));
        }
        Ok(parsed)
    }

    pub fn save(&self, cursor: &DreamCursor) -> Result<(), MemoryError> {
        ensure_dir_no_symlinks(&self.memory_root, Path::new(WATERMARK_DIR))?;
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_CURSOR_REL_PATH))?;
        let bytes = serde_json::to_vec_pretty(cursor)?;
        atomic_write_bytes_no_symlinks(&abs, &bytes)
    }

    /// Increments the non-incognito completed session counter persisted in `.dream/cursor.json`.
    pub fn record_completed_session(&self) -> Result<u32, MemoryError> {
        self.record_completed_sessions(1)
    }

    /// Atomically adds `count` completed sessions in a single cursor update (one fsync).
    pub fn record_completed_sessions(&self, count: u32) -> Result<u32, MemoryError> {
        if count == 0 {
            return Ok(self.load()?.completed_sessions_since_dream);
        }
        let cursor = self.update(|c| {
            c.resume_after_append();
            c.completed_sessions_since_dream =
                c.completed_sessions_since_dream.saturating_add(count);
        })?;
        Ok(cursor.completed_sessions_since_dream)
    }

    /// Loads the cursor, applies `f` and saves it under the process-wide cursor lock; returns the
    /// saved cursor.
    pub fn update(&self, f: impl FnOnce(&mut DreamCursor)) -> Result<DreamCursor, MemoryError> {
        self.try_update(|c| {
            f(c);
            Ok(true)
        })
    }

    /// Like [`Self::update`], but `f` decides whether to save (`Ok(false)` leaves the file alone).
    pub fn try_update(
        &self,
        f: impl FnOnce(&mut DreamCursor) -> Result<bool, MemoryError>,
    ) -> Result<DreamCursor, MemoryError> {
        let _guard = CURSOR_UPDATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut cursor = self.load()?;
        if f(&mut cursor)? {
            self.save(&cursor)?;
        }
        Ok(cursor)
    }
}

/// Commits a dream run's cursor into the latest cursor on disk. The run's own result wins for
/// every field it owns, except that sessions settled while it ran (`fresh - sessions_at_load`) are
/// added on top of the run's count (reset to 0 or preserved by `record_run_progress`), and a
/// Pressure Dream stamp written meanwhile is kept.
pub(super) fn commit_cursor_snapshot(
    store: &DreamCursorStore,
    run_cursor: &DreamCursor,
    sessions_at_load: u32,
) -> Result<DreamCursor, MemoryError> {
    store.update(|fresh| {
        let settled_during_run = fresh
            .completed_sessions_since_dream
            .saturating_sub(sessions_at_load);
        let pressure_stamp = fresh
            .last_pressure_dream_at
            .clone()
            .or_else(|| run_cursor.last_pressure_dream_at.clone());
        let epoch = fresh.dream_epoch.max(run_cursor.dream_epoch);
        let cleanup_ver = fresh
            .cleanup_migration_version
            .max(run_cursor.cleanup_migration_version);
        let zero_edit_ver = fresh
            .zero_edit_recovery_version
            .max(run_cursor.zero_edit_recovery_version);
        *fresh = run_cursor.clone();
        fresh.cleanup_migration_version = cleanup_ver;
        fresh.zero_edit_recovery_version = zero_edit_ver;
        fresh.completed_sessions_since_dream = run_cursor
            .completed_sessions_since_dream
            .saturating_add(settled_during_run);
        if settled_during_run > 0 {
            fresh.resume_after_append();
        }
        fresh.last_pressure_dream_at = pressure_stamp;
        fresh.dream_epoch = epoch;
    })
}
