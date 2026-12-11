//! Persisted per-provider ON/OFF preferences (`<data_dir>/media-gen/provider-prefs.json`).
//!
//! Only hardcoded allowlisted media provider ids are accepted. All providers default to `enabled = true`
//! so existing installations work out-of-the-box; toggling a provider OFF hides its models across
//! Web Media Studio, Mobile Media Studio, `GET /api/media-gen/capabilities`, and MCP `media.*`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaProviderPrefs {
    /// Explicit per-provider enabled flags; absent entries default to `true`.
    #[serde(default)]
    pub enabled: BTreeMap<String, bool>,
}

impl MediaProviderPrefs {
    pub fn is_enabled(&self, provider: &str) -> bool {
        let key = provider.trim().to_ascii_lowercase();
        self.enabled.get(&key).copied().unwrap_or(true)
    }

    pub fn set_enabled(&mut self, provider: &str, enabled: bool) -> Result<(), MediaGenError> {
        let normalized = normalize_provider_id(provider)?;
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

/// Load persisted provider preferences (returns defaults when file does not exist).
pub fn load_prefs(data_dir: &Path) -> MediaProviderPrefs {
    let path = prefs_path(data_dir);
    let Ok(bytes) = fs::read(&path) else {
        return MediaProviderPrefs::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Persist provider preferences atomically with owner-only permissions on Unix.
pub fn save_prefs(data_dir: &Path, prefs: &MediaProviderPrefs) -> Result<(), MediaGenError> {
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
