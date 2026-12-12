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
/// Returns `Ok(())` when no WAL remains or recovery succeeded; returns `Err(())` (fail closed) if the
/// WAL is corrupt or restoring the previous secrets file failed.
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
    let wal: SecretsWal = serde_json::from_slice(&bytes).map_err(|_| {
        tracing::error!("provider secrets recovery journal is corrupt; blocking credential writes");
    })?;
    let committed = std::fs::read(instances_path)
        .map(|inst_bytes| sha256_hex(&inst_bytes) == wal.expected_providers_sha256)
        .unwrap_or(false);
    if !committed {
        if wal.previous_secrets_existed {
            settings::save_private(secrets_path, &wal.previous_secrets).map_err(|_| {
                tracing::error!(
                    "could not restore previous provider secrets during WAL recovery; keeping journal"
                );
            })?;
        } else {
            match std::fs::remove_file(secrets_path) {
                Ok(()) => sync_parent_dir(secrets_path),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    tracing::error!(
                        "could not remove uncommitted provider secrets during WAL recovery; keeping journal"
                    );
                    return Err(());
                }
            }
        }
    }
    std::fs::remove_file(wal_path).map_err(|_| {
        tracing::error!("could not remove completed provider secrets recovery journal");
    })?;
    sync_parent_dir(wal_path);
    Ok(())
}
