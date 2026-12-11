//! Persisted per-provider ON/OFF preferences (`<data_dir>/media-gen/provider-prefs.json`).
//!
//! Security & concurrency invariants:
//! - Only hardcoded allowlisted media provider ids are accepted.
//! - Read-modify-write updates are serialized per canonical `data_dir` via `PREFS_DIR_LOCKS` so
//!   concurrent toggles or key saves can never lose an OFF preference.
//! - Missing file (`NotFound`) defaults every provider to `enabled = true`.
//! - Any existing unreadable or corrupt file **fails closed** (all providers treated as disabled)
//!   so corruption can never silently re-enable an OFF paid BYOK provider.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use serde::{Deserialize, Serialize};

use crate::byos::antigravity_cli::ANTIGRAVITY_CLI_PROVIDER;
use crate::byos::codex_cli::CODEX_CLI_PROVIDER;
use crate::error::MediaGenError;
use crate::providers::opencodex::OPENCODEX_PROVIDER;

pub const ALLOWLISTED_PROVIDERS: &[&str] = &[
    CODEX_CLI_PROVIDER,
    ANTIGRAVITY_CLI_PROVIDER,
    OPENCODEX_PROVIDER,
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
    /// Fail-closed snapshot used when an existing preferences file is corrupt or unreadable.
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

/// Load persisted provider preferences (defaults all-enabled only on `NotFound`; fails closed
/// on any read error or corrupt JSON).
pub fn load_prefs(data_dir: &Path) -> MediaProviderPrefs {
    let lock = prefs_dir_lock(data_dir);
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    read_prefs_strict(data_dir).unwrap_or_else(|err| {
        tracing::warn!(error = %err, "failing closed on unreadable/corrupt media provider prefs");
        MediaProviderPrefs::all_disabled()
    })
}

/// Atomically serialize a read-modify-write update on provider preferences under the per-dir lock.
/// Refuses to overwrite an existing unreadable/corrupt preferences file.
pub fn update_prefs(
    data_dir: &Path,
    mutate: impl FnOnce(&mut MediaProviderPrefs) -> Result<(), MediaGenError>,
) -> Result<MediaProviderPrefs, MediaGenError> {
    update_prefs_before_vault(
        data_dir,
        |prefs| {
            mutate(prefs)?;
            Ok(true)
        },
        || Ok(()),
    )
}

/// Atomically serialize a provider preference enable + vault mutation under the per-dir lock.
///
/// Write-ordering guarantee (zero partial vault mutation on prefs failure):
/// 1. Acquires the per-`data_dir` mutex.
/// 2. Strictly validates existing `provider-prefs.json` BEFORE touching the vault (corrupt or
///    unreadable prefs fail closed immediately with zero vault mutation).
/// 3. If preferences actually change (`changed == true`), writes the updated `provider-prefs.json`
///    BEFORE invoking `apply_vault` so any prefs disk/permission failure aborts BEFORE mutating
///    vault credentials.
/// 4. Invokes `apply_vault`. If it fails and preferences were modified, restores `prior_prefs`
///    and reports any rollback failure explicitly (never swallowed).
pub fn update_prefs_before_vault(
    data_dir: &Path,
    mutate: impl FnOnce(&mut MediaProviderPrefs) -> Result<bool, MediaGenError>,
    apply_vault: impl FnOnce() -> Result<(), MediaGenError>,
) -> Result<MediaProviderPrefs, MediaGenError> {
    let lock = prefs_dir_lock(data_dir);
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    let prior_prefs = read_prefs_strict(data_dir)?;
    let mut next_prefs = prior_prefs.clone();
    let changed = mutate(&mut next_prefs)?;
    if changed {
        save_prefs_unlocked(data_dir, &next_prefs)?;
    }
    if let Err(vault_err) = apply_vault() {
        if changed && let Err(rollback_err) = save_prefs_unlocked(data_dir, &prior_prefs) {
            return Err(MediaGenError::Storage(format!(
                "{vault_err} Additionally failed to restore previous provider preferences ({rollback_err})."
            )));
        }
        return Err(vault_err);
    }
    Ok(next_prefs)
}

fn save_prefs_unlocked(data_dir: &Path, prefs: &MediaProviderPrefs) -> Result<(), MediaGenError> {
    let path = prefs_path(data_dir);
    let parent = path
        .parent()
        .ok_or_else(|| MediaGenError::Storage("Invalid media-gen preferences path.".into()))?;
    fs::create_dir_all(parent).map_err(|e| {
        MediaGenError::Storage(format!("Failed to create media-gen directory: {e}"))
    })?;
    let bytes = serde_json::to_vec_pretty(prefs).map_err(|e| {
        MediaGenError::Storage(format!("Failed to serialize provider preferences: {e}"))
    })?;
    let tmp = parent.join(format!(".provider-prefs.{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&tmp, &bytes).map_err(|e| {
        MediaGenError::Storage(format!("Failed to write provider preferences: {e}"))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(MediaGenError::Storage(format!(
            "Failed to save provider preferences: {e}"
        )));
    }
    Ok(())
}
