//! Crash-safe two-phase write-ahead journal for paired `provider-secrets.json` +
//! `provider-instances.json` updates (P1-4).

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::settings;

/// Crash-recovery write-ahead journal for paired `provider-secrets.json` + `provider-instances.json`
/// updates (0600). Removed as soon as both files commit or rollback succeeds.
pub(super) const SECRETS_WAL_FILE: &str = "provider-secrets.json.wal";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SecretsWal {
    #[serde(default)]
    pub(super) previous_providers_sha256: Option<String>,
    pub(super) expected_providers_sha256: String,
    pub(super) previous_secrets: BTreeMap<String, BTreeMap<String, String>>,
    pub(super) previous_secrets_existed: bool,
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(bytes);
    format!("{digest:x}")
}

fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Ok(file) = std::fs::File::open(dir)
    {
        let _ = file.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Reconcile any leftover two-phase WAL between `provider-secrets.json` and `provider-instances.json`.
///
/// Strict 3-way check:
/// - `current == expected_providers_sha256`: commit succeeded; remove the WAL.
/// - `current == previous_providers_sha256`: commit never happened; restore `previous_secrets` and
///   remove the WAL.
/// - Anything else (diverged `providers.json`, unreadable/corrupt WAL, failed restore, or failed
///   WAL unlink): fail closed (`Err(())`) without modifying `provider-secrets.json`.
pub(super) fn recover_secrets_wal(
    instances_path: &Path,
    secrets_path: &Path,
    wal_path: &Path,
) -> Result<(), ()> {
    if std::fs::symlink_metadata(wal_path).is_err() {
        return Ok(());
    }
    let bytes = std::fs::read(wal_path).map_err(|_| {
        tracing::error!(
            "provider secrets recovery journal is unreadable; blocking credential writes"
        );
    })?;
    let instances = match std::fs::read(instances_path) {
        Ok(inst_bytes) => Some(inst_bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => {
            tracing::error!(
                "provider instances file is unreadable during WAL recovery; blocking writes"
            );
            return Err(());
        }
    };
    let unfinished = judge_wal(&bytes, instances.as_deref()).map_err(|why| {
        tracing::error!("{why}");
    })?;
    match unfinished {
        // Only remove the WAL below.
        Unfinished::Committed => {}
        Unfinished::RolledBack(wal) if wal.previous_secrets_existed => {
            settings::save_private(secrets_path, &wal.previous_secrets).map_err(|_| {
                tracing::error!(
                    "could not restore previous provider secrets during WAL recovery; keeping journal"
                );
            })?;
        }
        Unfinished::RolledBack(_) => match std::fs::remove_file(secrets_path) {
            Ok(()) => sync_parent_dir(secrets_path),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                tracing::error!(
                    "could not remove uncommitted provider secrets during WAL recovery; keeping journal"
                );
                return Err(());
            }
        },
    }
    std::fs::remove_file(wal_path).map_err(|_| {
        tracing::error!("could not remove completed provider secrets recovery journal");
    })?;
    sync_parent_dir(wal_path);
    Ok(())
}

/// What a leftover WAL means for the two files. No Debug: it holds secrets.
pub(super) enum Unfinished {
    /// Both files were saved.
    Committed,
    /// The instances were not, so the secrets from before count.
    RolledBack(SecretsWal),
}

/// Compare a WAL with the instances file, None when there is none. Changes nothing. The error is fixed text for the log.
pub(super) fn judge_wal(wal: &[u8], instances: Option<&[u8]>) -> Result<Unfinished, &'static str> {
    let wal: SecretsWal = serde_json::from_slice(wal)
        .map_err(|_| "provider secrets recovery journal is corrupt; blocking credential writes")?;
    let current = instances.map(sha256_hex);
    if current.as_deref() == Some(wal.expected_providers_sha256.as_str()) {
        Ok(Unfinished::Committed)
    } else if current == wal.previous_providers_sha256 {
        Ok(Unfinished::RolledBack(wal))
    } else {
        Err(
            "provider instances hash matches neither pre-commit nor expected WAL digest; refusing rollback and blocking writes",
        )
    }
}
