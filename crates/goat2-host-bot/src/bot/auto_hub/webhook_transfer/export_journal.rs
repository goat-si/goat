//! The source side's durable record of one portable export (`<dataDir>/auto_hub/webhook-export-<transfer_id>.json`).
//!
//! `Fenced` is written before the gateway fence is taken, so a crash at any later point leaves a journal that boot
//! recovery reconciles against the relay: the target active at `old + 1` -> retire both databases; the binding back
//! at the old epoch and out of the hold -> abort (release the fence); anything else -> keep the fence and retry.
//! `Retiring` makes retirement idempotent across `gateway.sqlite` and `scheduled-tasks.sqlite`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::TransferError;
use super::journal::{
    journal_dir, list_journal_ids, read_journal_file, validate_transfer_id, write_journal_file,
};

const PREFIX: &str = "webhook-export-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportJournalState {
    /// The export fence is (being) taken; nothing has left the machine.
    Fenced,
    /// A bundle was built under the fence; the target may stage and activate it.
    Exported,
    /// The target activated; the source copy is being removed from both databases.
    Retiring,
    Retired,
    Aborted,
}

/// Source export metadata. No bundle, secret or delivery data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportJournal {
    pub version: u32,
    pub transfer_id: String,
    pub webhook_id: String,
    /// This (the source) node: an abort needs the relay to show the binding back on exactly this node.
    pub source_hub_node_id: String,
    pub target_hub_node_id: String,
    pub old_hub_epoch: u64,
    pub task_created_at_ms: i64,
    pub state: ExportJournalState,
    /// The relay may hold ingress for this export: giving it up must release the hold first.
    #[serde(default)]
    pub hold_requested: bool,
}

impl ExportJournal {
    pub fn path(data_dir: &Path, transfer_id: &str) -> Result<PathBuf, TransferError> {
        validate_transfer_id(transfer_id)?;
        Ok(journal_dir(data_dir).join(format!("{PREFIX}{transfer_id}.json")))
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), TransferError> {
        self.validate()?;
        write_journal_file(&Self::path(data_dir, &self.transfer_id)?, self)
    }

    pub fn load(data_dir: &Path, transfer_id: &str) -> Result<Self, TransferError> {
        let journal: Self = read_journal_file(&Self::path(data_dir, transfer_id)?)?;
        journal.validate()?;
        if journal.transfer_id != transfer_id {
            return Err(TransferError::Journal);
        }
        Ok(journal)
    }

    /// The journal of `transfer_id`, if one exists.
    pub fn find(data_dir: &Path, transfer_id: &str) -> Result<Option<Self>, TransferError> {
        if Self::path(data_dir, transfer_id)?.exists() {
            Self::load(data_dir, transfer_id).map(Some)
        } else {
            Ok(None)
        }
    }

    pub(super) fn list(data_dir: &Path) -> Result<Vec<Self>, TransferError> {
        list_journal_ids(data_dir, PREFIX)?
            .into_iter()
            .map(|id| Self::load(data_dir, &id))
            .collect()
    }

    fn validate(&self) -> Result<(), TransferError> {
        validate_transfer_id(&self.transfer_id)?;
        if self.version != 1
            || self.webhook_id.is_empty()
            || self.source_hub_node_id.is_empty()
            || self.target_hub_node_id.is_empty()
            || self.source_hub_node_id == self.target_hub_node_id
            || self.old_hub_epoch == 0
            || self.old_hub_epoch == u64::MAX
        {
            return Err(TransferError::Journal);
        }
        Ok(())
    }
}
