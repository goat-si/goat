//! Durable 7-day soft-delete recovery receipts, ledger I/O, and active-operation guards.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::{LogEvent, ProjectId, ThreadCard, ThreadCreated, ThreadId};
use serde::{Deserialize, Serialize};

use super::{parse_ms, remove_snapshot_checked, validate_snapshot_dir};

/// Number of days soft-deleted thread recovery receipts and snapshots are retained.
pub const THREAD_DELETE_RECEIPT_RETENTION_DAYS: i64 = 7;
/// File name storing soft-delete recovery receipts under `<data_dir>`.
pub const THREAD_DELETE_RECEIPTS_FILE: &str = "thread-delete-receipts.json";
pub const THREAD_DELETE_RECEIPTS_VERSION: u32 = 1;
pub const DELETED_THREADS_DIR: &str = "deleted-threads";
pub const RESTORE_BUNDLE_FILE: &str = "restore-bundle.json";
pub const RESTORE_BUNDLE_VERSION: u32 = 1;

pub static RECEIPTS_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

static ACTIVE_RECEIPT_OPS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

pub type DeletePauseBarriers = (Arc<tokio::sync::Barrier>, Arc<tokio::sync::Barrier>);

pub static DELETE_AFTER_RECEIPT_PAUSE: LazyLock<Mutex<HashMap<ThreadId, DeletePauseBarriers>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Test hook: pauses `delete_thread_with_receipt` for `thread_id` immediately after committing
/// the `delete_in_progress = true` receipt and releasing `RECEIPTS_LOCK`, before removing the
/// live thread from the store.
#[doc(hidden)]
pub fn set_delete_after_receipt_pause(thread_id: ThreadId, pause: Option<DeletePauseBarriers>) {
    let mut map = DELETE_AFTER_RECEIPT_PAUSE
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    match pause {
        Some(barriers) => {
            map.insert(thread_id, barriers);
        }
        None => {
            map.remove(&thread_id);
        }
    }
}

pub struct ActiveReceiptGuard(String);

impl ActiveReceiptGuard {
    pub fn enter(receipt_id: String) -> Self {
        ACTIVE_RECEIPT_OPS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(receipt_id.clone());
        Self(receipt_id)
    }
}

impl Drop for ActiveReceiptGuard {
    fn drop(&mut self) {
        ACTIVE_RECEIPT_OPS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.0);
    }
}

pub fn is_receipt_op_active(receipt_id: &str) -> bool {
    ACTIVE_RECEIPT_OPS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(receipt_id)
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Durable 7-day soft-delete recovery receipt recorded when a thread is deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeleteReceipt {
    pub receipt_id: String,
    pub thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub deleted_at: String,
    pub expires_at: String,
    pub snapshot_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_at: Option<String>,
    /// Durable delete-intent flag set when the receipt is committed BEFORE removing the live
    /// thread from the store, and cleared once the live thread is removed. Allows startup and
    /// reconciliation to roll back an interrupted delete whose thread is still live.
    #[serde(default, skip_serializing_if = "is_false")]
    pub delete_in_progress: bool,
    /// Durable restore-intent flag set before publishing the restored thread into the store and
    /// cleared once `restored_at` is persisted (or rolled back on failure).
    #[serde(default, skip_serializing_if = "is_false")]
    pub restore_in_progress: bool,
    /// Set once a restored receipt's on-disk snapshot directory has been confirmed removed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub snapshot_purged: bool,
}

impl ThreadDeleteReceipt {
    /// Converts an internal host receipt into the wire contract summary, omitting host-local paths.
    pub fn to_wire(&self) -> goat2_contracts::ThreadDeleteReceipt {
        goat2_contracts::ThreadDeleteReceipt {
            receipt_id: self.receipt_id.clone(),
            thread_id: self.thread_id.clone(),
            title: self.title.clone(),
            project_id: self.project_id.clone(),
            branch: self.branch.clone(),
            deleted_at: self.deleted_at.clone(),
            expires_at: self.expires_at.clone(),
            restored_at: self.restored_at.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteReceiptsFile {
    version: u32,
    receipts: Vec<ThreadDeleteReceipt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRestoreBundle {
    pub version: u32,
    pub card: ThreadCard,
    pub events: Vec<LogEvent>,
    /// True iff this thread was listed in its bot's `BotProfile.chat_tabs` when soft-deleted.
    /// Distinguishes genuine bot chat tabs from external channel conversations, unlinked channel
    /// threads, child/side-chat threads, and a bot's primary session thread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_bot_chat_tab: bool,
}

/// Whether `bundle` represents a bot chat tab (and not a channel, unlinked, child, side-chat,
/// or session thread) that must be validated against `BOT_CHAT_TABS_MAX` and re-attached to
/// `BotProfile.chat_tabs` upon restore.
pub fn is_bot_chat_tab_bundle(bundle: &ThreadRestoreBundle) -> bool {
    bundle.was_bot_chat_tab
        && bundle.card.kind == goat2_contracts::ThreadKind::Bot
        && bundle.card.parent.is_none()
        && bundle.card.side_chat_of.is_none()
        && !goat2_contracts::is_external_channel_thread_id(bundle.card.id.as_str())
        && !goat2_contracts::is_unlinked_external_channel_thread_id(bundle.card.id.as_str())
}

/// Reads a receipt's contained restore bundle and returns the owning `BotId` iff it represents
/// a genuine bot chat tab ([is_bot_chat_tab_bundle]).
pub fn bundle_restored_bot_tab(
    data_dir: &Path,
    snapshot_dir: &str,
) -> Option<goat2_contracts::BotId> {
    let dir = validate_snapshot_dir(data_dir, snapshot_dir).ok()?;
    let bundle_path = dir.join(RESTORE_BUNDLE_FILE);
    let real_bundle = std::fs::canonicalize(&bundle_path).ok()?;
    if !real_bundle.starts_with(&dir) {
        return None;
    }
    let bytes = std::fs::read(&real_bundle).ok()?;
    let bundle: ThreadRestoreBundle = serde_json::from_slice(&bytes).ok()?;
    is_bot_chat_tab_bundle(&bundle)
        .then_some(bundle.card.bot_id)
        .flatten()
}

/// Reads persisted soft-delete recovery receipts from `<data_dir>/thread-delete-receipts.json`.
pub fn read_delete_receipts(data_dir: &Path) -> std::io::Result<Vec<ThreadDeleteReceipt>> {
    let path = data_dir.join(THREAD_DELETE_RECEIPTS_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let parsed: DeleteReceiptsFile = serde_json::from_slice(&bytes)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    if parsed.version != THREAD_DELETE_RECEIPTS_VERSION {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("unsupported delete receipts version {}", parsed.version),
        ));
    }
    Ok(parsed.receipts)
}

/// Atomically writes `<data_dir>/thread-delete-receipts.json` via write-and-rename.
pub fn write_delete_receipts(
    data_dir: &Path,
    receipts: &[ThreadDeleteReceipt],
) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(THREAD_DELETE_RECEIPTS_FILE);
    let tmp = data_dir.join(format!(
        ".{THREAD_DELETE_RECEIPTS_FILE}.tmp-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let payload = DeleteReceiptsFile {
        version: THREAD_DELETE_RECEIPTS_VERSION,
        receipts: receipts.to_vec(),
    };
    let mut bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    bytes.push(b'\n');
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &path)?;
        #[cfg(unix)]
        std::fs::File::open(data_dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn is_receipt_expired(receipt: &ThreadDeleteReceipt, now_ms: i64) -> bool {
    parse_ms(&receipt.expires_at).is_none_or(|exp| now_ms > exp)
}

/// Sweep outcome for a single receipt during expired/restored ledger maintenance.
pub(super) enum ReceiptSweepOutcome {
    Keep(ThreadDeleteReceipt),
    RetainUnchanged(ThreadDeleteReceipt),
    Pruned,
}

/// Sweeps one receipt for expiry or pending retired-snapshot removal.
pub(super) fn sweep_receipt_snapshot(
    data_dir: &Path,
    mut receipt: ThreadDeleteReceipt,
    now_ms: i64,
    warn_on_expired_failure: bool,
) -> ReceiptSweepOutcome {
    if is_receipt_expired(&receipt, now_ms) {
        match remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id) {
            Ok(()) => ReceiptSweepOutcome::Pruned,
            Err(err) => {
                if warn_on_expired_failure {
                    tracing::warn!(
                        receipt_id = %receipt.receipt_id,
                        reason = %err.message,
                        "retaining expired delete receipt until snapshot removal succeeds"
                    );
                }
                ReceiptSweepOutcome::RetainUnchanged(receipt)
            }
        }
    } else if receipt.restored_at.is_some()
        && !receipt.snapshot_purged
        && remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id).is_ok()
    {
        receipt.snapshot_purged = true;
        ReceiptSweepOutcome::Keep(receipt)
    } else {
        ReceiptSweepOutcome::RetainUnchanged(receipt)
    }
}

pub fn fallback_thread_created_from_card(card: &ThreadCard) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: card.kind.clone(),
        title: card.title.clone(),
        project_id: card.project_id.clone(),
        bot_id: card.bot_id.clone(),
        parent: card.parent.clone(),
        launched_by: card.launched_by.clone(),
        bot_work_kind: card.bot_work_kind.clone(),
        engine: card.engine.clone(),
        follow_up_mode: card.follow_up_mode.clone(),
        side_chat_of: card.side_chat_of.clone(),
        forked_from: card.forked_from.clone(),
        engine_ref: None,
        workspace: card.workspace.clone(),
        client_request_id: None,
        request_hash: None,
        google_workspace_connectors: None,
    }
}

/// Environment flag controlling 7-day soft-delete recovery snapshots on [`Host::delete_thread`].
/// Defaults to enabled (`true`); set `GOAT2_SOFT_DELETE_RECEIPTS=0` or `false` to opt out to
/// immediate hard deletes. [`Host::delete_thread_with_receipt`] always creates a 7-day recovery
/// snapshot and receipt directly.
pub const SOFT_DELETE_RECEIPTS_ENV: &str = "GOAT2_SOFT_DELETE_RECEIPTS";

/// Returns `true` unless `GOAT2_SOFT_DELETE_RECEIPTS` is explicitly disabled (`"0"` or `"false"`).
pub fn is_soft_delete_receipts_enabled() -> bool {
    match std::env::var(SOFT_DELETE_RECEIPTS_ENV) {
        Ok(v) => {
            let trimmed = v.trim();
            !(trimmed == "0" || trimmed.eq_ignore_ascii_case("false"))
        }
        Err(_) => true,
    }
}
