use std::fs::{OpenOptions, rename};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{ActivationProof, PortableWebhookBundle, TransferError};

const DIRECTORY: &str = "auto_hub";
const PREFIX: &str = "webhook-transfer-";
const SUFFIX: &str = ".json";
const MAX_JOURNAL_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferJournalState {
    Staged,
    TasksImported,
    GatewayQuarantined,
    Activating,
    Activated,
    RolledBack,
}

/// Durable recovery metadata. The bundle and its sealed secret are deliberately absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransferJournal {
    pub version: u32,
    pub transfer_id: String,
    pub webhook_id: String,
    pub old_hub_node_id: String,
    pub target_hub_node_id: String,
    pub old_hub_epoch: u64,
    pub task_created_at_ms: i64,
    pub expired_epoch_fence: bool,
    pub state: TransferJournalState,
}

impl TransferJournal {
    pub(super) fn new(bundle: &PortableWebhookBundle) -> Self {
        Self {
            version: 1,
            transfer_id: bundle.transfer_id.clone(),
            webhook_id: bundle.task.task.id.clone(),
            old_hub_node_id: bundle.old_hub_node_id.clone(),
            target_hub_node_id: bundle.target_hub_node_id.clone(),
            old_hub_epoch: bundle.old_hub_epoch,
            task_created_at_ms: bundle.task.task.created_at_ms,
            expired_epoch_fence: matches!(bundle.proof, ActivationProof::ExpiredEpochFence { .. }),
            state: TransferJournalState::Staged,
        }
    }

    pub fn path(data_dir: &Path, transfer_id: &str) -> Result<PathBuf, TransferError> {
        validate_transfer_id(transfer_id)?;
        Ok(data_dir
            .join(DIRECTORY)
            .join(format!("{PREFIX}{transfer_id}{SUFFIX}")))
    }

    /// Temp file + file fsync + atomic rename + directory fsync. Both the temp and final file are owner-only.
    pub fn save(&self, data_dir: &Path) -> Result<(), TransferError> {
        self.validate()?;
        let path = Self::path(data_dir, &self.transfer_id)?;
        write_journal_file(&path, self)
    }

    pub fn load(data_dir: &Path, transfer_id: &str) -> Result<Self, TransferError> {
        let path = Self::path(data_dir, transfer_id)?;
        let metadata = std::fs::metadata(&path).map_err(|_| TransferError::Journal)?;
        if metadata.len() > MAX_JOURNAL_BYTES || !metadata.is_file() {
            return Err(TransferError::Journal);
        }
        let bytes = std::fs::read(path).map_err(|_| TransferError::Io)?;
        let journal: Self = serde_json::from_slice(&bytes).map_err(|_| TransferError::Journal)?;
        journal.validate()?;
        if journal.transfer_id != transfer_id {
            return Err(TransferError::Journal);
        }
        Ok(journal)
    }

    pub(super) fn list(data_dir: &Path) -> Result<Vec<Self>, TransferError> {
        let directory = data_dir.join(DIRECTORY);
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(TransferError::Io),
        };
        let mut ids = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|_| TransferError::Io)?;
            let name = entry.file_name();
            let name = name.to_str().ok_or(TransferError::Journal)?;
            if let Some(id) = name
                .strip_prefix(PREFIX)
                .and_then(|rest| rest.strip_suffix(SUFFIX))
            {
                validate_transfer_id(id)?;
                ids.push(id.to_owned());
            }
        }
        ids.sort();
        ids.dedup();
        ids.into_iter()
            .map(|id| Self::load(data_dir, &id))
            .collect()
    }

    fn validate(&self) -> Result<(), TransferError> {
        validate_transfer_id(&self.transfer_id)?;
        if self.version != 1
            || self.webhook_id.is_empty()
            || self.old_hub_node_id.is_empty()
            || self.target_hub_node_id.is_empty()
            || self.old_hub_node_id == self.target_hub_node_id
            || self.old_hub_epoch == 0
            || self.old_hub_epoch == u64::MAX
        {
            return Err(TransferError::Journal);
        }
        Ok(())
    }
}

/// Temp file + file fsync + atomic rename + directory fsync; the directory is 0o700 and both files 0o600.
pub(super) fn write_journal_file<T: Serialize>(
    path: &Path,
    value: &T,
) -> Result<(), TransferError> {
    let directory = path.parent().ok_or(TransferError::Journal)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(TransferError::Journal)?;
    std::fs::create_dir_all(directory).map_err(|_| TransferError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| TransferError::Io)?;
    }
    let temp = directory.join(format!("{name}.tmp"));
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).map_err(|_| TransferError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|_| TransferError::Io)?;
    }
    serde_json::to_writer(&mut file, value).map_err(|_| TransferError::Journal)?;
    file.write_all(b"\n").map_err(|_| TransferError::Io)?;
    file.sync_all().map_err(|_| TransferError::Io)?;
    drop(file);
    rename(&temp, path).map_err(|_| TransferError::Io)?;
    #[cfg(unix)]
    std::fs::File::open(directory)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| TransferError::Io)?;
    Ok(())
}

/// Bounded read of one journal file.
pub(super) fn read_journal_file<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<T, TransferError> {
    let metadata = std::fs::metadata(path).map_err(|_| TransferError::Journal)?;
    if metadata.len() > MAX_JOURNAL_BYTES || !metadata.is_file() {
        return Err(TransferError::Journal);
    }
    let bytes = std::fs::read(path).map_err(|_| TransferError::Io)?;
    serde_json::from_slice(&bytes).map_err(|_| TransferError::Journal)
}

/// Transfer ids of the journal files named `<prefix><id>.json` in `<dataDir>/auto_hub`.
pub(super) fn list_journal_ids(
    data_dir: &Path,
    prefix: &str,
) -> Result<Vec<String>, TransferError> {
    let entries = match std::fs::read_dir(data_dir.join(DIRECTORY)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(TransferError::Io),
    };
    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| TransferError::Io)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or(TransferError::Journal)?;
        if let Some(id) = name
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(SUFFIX))
        {
            validate_transfer_id(id)?;
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// The journal directory under a data dir.
pub(super) fn journal_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DIRECTORY)
}

/// A safe single file name, bounded to 128 ASCII bytes. Path separators, dot names and control characters fail.
pub fn validate_transfer_id(id: &str) -> Result<(), TransferError> {
    if id.is_empty()
        || id.len() > 128
        || matches!(id, "." | "..")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        Err(TransferError::InvalidTransferId)
    } else {
        Ok(())
    }
}
