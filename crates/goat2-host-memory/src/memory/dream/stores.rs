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
}

impl Default for DreamCursor {
    fn default() -> Self {
        Self {
            version: CURSOR_SCHEMA_VERSION,
            dream_epoch: 0,
            last_dream_at: None,
            completed_sessions_since_dream: 0,
            consumed_entry_ids: BTreeSet::new(),
        }
    }
}

impl DreamCursor {
    /// Returns `true` when the automatic dreaming gate (`enabled && >= interval && >= min_sessions`)
    /// is satisfied.
    pub fn should_auto_dream(
        &self,
        now: DateTime<Utc>,
        dream_enabled: bool,
        interval_secs: u64,
        min_sessions: u32,
    ) -> bool {
        if !dream_enabled || self.completed_sessions_since_dream < min_sessions {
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
}

/// Symlink-safe atomic store for `<memory_root>/.dream/cursor.json`.
#[derive(Debug, Clone)]
pub struct DreamCursorStore {
    memory_root: PathBuf,
}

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
        let mut cursor = self.load()?;
        cursor.completed_sessions_since_dream =
            cursor.completed_sessions_since_dream.saturating_add(1);
        self.save(&cursor)?;
        Ok(cursor.completed_sessions_since_dream)
    }
}
