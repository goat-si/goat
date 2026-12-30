//! Serialize updates per canonical data directory so key saves cannot undo a provider
//! opt-out. Accept only allowlisted IDs. A missing file enables all providers, while
//! an unreadable or corrupt file disables them all.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use serde::{Deserialize, Serialize};

use crate::byos::antigravity_cli::ANTIGRAVITY_CLI_PROVIDER;
use crate::byos::codex_cli::CODEX_CLI_PROVIDER;
use crate::byos::grok_cli::GROK_CLI_PROVIDER;
use crate::error::MediaGenError;

pub const ALLOWLISTED_PROVIDERS: &[&str] = &[
    CODEX_CLI_PROVIDER,
    ANTIGRAVITY_CLI_PROVIDER,
    GROK_CLI_PROVIDER,
    "openai",
    "google",
    "xai",
];

static PREFS_DIR_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn prefs_dir_lock(data_dir: &Path) -> Arc<Mutex<()>> {
    let key = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut map = PREFS_DIR_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
    map.entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaProviderPrefs {
    /// Explicit per-provider enabled flags; absent entries default to `true` unless `fail_closed`.
    #[serde(default)]
    pub enabled: BTreeMap<String, bool>,
    #[serde(skip)]
    fail_closed: bool,
}

impl MediaProviderPrefs {
    pub fn all_disabled() -> Self {
        let mut enabled = BTreeMap::new();
        for p in ALLOWLISTED_PROVIDERS {
            enabled.insert((*p).to_owned(), false);
        }
        Self {
            enabled,
            fail_closed: true,
        }
    }

    pub fn is_enabled(&self, provider: &str) -> bool {
        if self.fail_closed {
            return false;
        }
        let key = provider.trim().to_ascii_lowercase();
        self.enabled.get(&key).copied().unwrap_or(true)
    }

    pub fn set_enabled(&mut self, provider: &str, enabled: bool) -> Result<(), MediaGenError> {
        let normalized = normalize_provider_id(provider)?;
        self.fail_closed = false;
        self.enabled.insert(normalized.to_owned(), enabled);
        Ok(())
    }
}

pub fn normalize_provider_id(raw: &str) -> Result<&'static str, MediaGenError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    ALLOWLISTED_PROVIDERS
        .iter()
        .copied()
        .find(|allowed| *allowed == trimmed)
        .ok_or_else(|| MediaGenError::InvalidRequest(format!("Unknown media provider '{raw}'.")))
}

fn prefs_path(data_dir: &Path) -> PathBuf {
    data_dir.join("media-gen").join("provider-prefs.json")
}

fn read_prefs_strict(data_dir: &Path) -> Result<MediaProviderPrefs, MediaGenError> {
    let path = prefs_path(data_dir);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
            MediaGenError::Storage(
                "Media provider preferences file is corrupt; failing closed until repaired.".into(),
            )
        }),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(MediaProviderPrefs::default()),
        Err(_) => Err(MediaGenError::Storage(
            "Media provider preferences file could not be read; failing closed.".into(),
        )),
    }
}

/// Default to enabled only on `NotFound`. Other read or parse failures disable all providers.
pub fn load_prefs(data_dir: &Path) -> MediaProviderPrefs {
    let lock = prefs_dir_lock(data_dir);
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    read_prefs_strict(data_dir).unwrap_or_else(|err| {
        tracing::warn!(error = %err, "failing closed on unreadable/corrupt media provider prefs");
        MediaProviderPrefs::all_disabled()
    })
}

/// Update under the directory lock without overwriting corrupt or unreadable preferences.
pub fn update_prefs(
    data_dir: &Path,
    mutate: impl FnOnce(&mut MediaProviderPrefs) -> Result<(), MediaGenError>,
) -> Result<MediaProviderPrefs, MediaGenError> {
    let lock = prefs_dir_lock(data_dir);
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    let mut prefs = read_prefs_strict(data_dir)?;
    mutate(&mut prefs)?;
    save_prefs_unlocked(data_dir, &prefs)?;
    Ok(prefs)
}

fn save_prefs_unlocked(data_dir: &Path, prefs: &MediaProviderPrefs) -> Result<(), MediaGenError> {
    let path = prefs_path(data_dir);
    goat2_host_kit::durable_fs::write_json_atomic_private(&path, prefs, true)
        .map_err(|e| MediaGenError::Storage(format!("Failed to save provider preferences: {e}")))
}
