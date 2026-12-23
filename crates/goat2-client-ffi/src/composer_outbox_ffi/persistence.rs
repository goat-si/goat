//! Crash-safe atomic file-backed persistence for [`super::ComposerOutboxHandle`].
//!
//! Design properties:
//! - Zero open file descriptors at rest (100% iOS `0xdead10cc` safe without SQLite pool quiescing).
//! - Same-directory temp file (`0600` on Unix) -> `write_all` -> `sync_all` -> atomic `rename`
//!   -> best-effort parent directory `sync_all`, cleaning up temp files on any failure.
//! - Refuses symlinks, directories, non-normal filenames, and oversized payloads (> 16 MiB).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_client_core::composer::{ComposerDraftState, ComposerModelSelection};
use goat2_client_core::outbox_delivery::{
    OUTBOX_SNAPSHOT_SCHEMA_VERSION, OutboxAckedLedgerEntry, OutboxEntry, OutboxPersistentSnapshot,
};
use serde::{Deserialize, Serialize};

use crate::composer_outbox_ffi::outbox_types::FfiOutboxError;

/// Sibling filename stored next to `conversations.sqlite` by `NativeClientHandle`.
pub const COMPOSER_OUTBOX_STORE_FILENAME: &str = "composer-outbox.json";

/// Legacy outbox-only schema version accepted for backwards-compatible upgrade reads.
pub const COMPOSER_OUTBOX_SCHEMA_VERSION_V1: u32 = OUTBOX_SNAPSHOT_SCHEMA_VERSION;
/// Current schema version adding durable composer drafts and sticky model selection.
pub const COMPOSER_OUTBOX_SCHEMA_VERSION_V2: u32 = 2;

/// Upper bound on persisted outbox JSON size to protect mobile memory from corrupted files.
pub const MAX_PERSISTED_OUTBOX_BYTES: u64 = 16 * 1024 * 1024;

/// Backwards-compatible persisted document stored in `composer-outbox.json`.
///
/// Schema v1 files contain only the outbox fields (`drafts` defaults to empty and
/// `sticky_model_selection` defaults to `None`). Saves always write schema v2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComposerOutboxPersistentSnapshot {
    pub schema_version: u32,
    pub migration_cleanup_complete: bool,
    pub tombstone_floors: BTreeMap<String, u64>,
    pub entries: Vec<OutboxEntry>,
    pub acked_ledger: Vec<OutboxAckedLedgerEntry>,
    pub retired_attempted_request_ids: Vec<String>,
    pub next_sequence: u64,
    #[serde(default)]
    pub drafts: Vec<ComposerDraftState>,
    #[serde(default)]
    pub sticky_model_selection: Option<ComposerModelSelection>,
}

impl ComposerOutboxPersistentSnapshot {
    pub(crate) fn from_parts(
        outbox: OutboxPersistentSnapshot,
        drafts: Vec<ComposerDraftState>,
        sticky_model_selection: Option<ComposerModelSelection>,
    ) -> Self {
        Self {
            schema_version: COMPOSER_OUTBOX_SCHEMA_VERSION_V2,
            migration_cleanup_complete: outbox.migration_cleanup_complete,
            tombstone_floors: outbox.tombstone_floors,
            entries: outbox.entries,
            acked_ledger: outbox.acked_ledger,
            retired_attempted_request_ids: outbox.retired_attempted_request_ids,
            next_sequence: outbox.next_sequence,
            drafts,
            sticky_model_selection,
        }
    }

    pub(crate) fn into_parts(
        self,
    ) -> Result<
        (
            OutboxPersistentSnapshot,
            Vec<ComposerDraftState>,
            Option<ComposerModelSelection>,
        ),
        OutboxLoadError,
    > {
        if self.schema_version != COMPOSER_OUTBOX_SCHEMA_VERSION_V1
            && self.schema_version != COMPOSER_OUTBOX_SCHEMA_VERSION_V2
        {
            return Err(OutboxLoadError::Corrupt(format!(
                "unsupported composer-outbox snapshot schema version {} (expected {} or {})",
                self.schema_version,
                COMPOSER_OUTBOX_SCHEMA_VERSION_V1,
                COMPOSER_OUTBOX_SCHEMA_VERSION_V2
            )));
        }
        let outbox = OutboxPersistentSnapshot {
            schema_version: OUTBOX_SNAPSHOT_SCHEMA_VERSION,
            migration_cleanup_complete: self.migration_cleanup_complete,
            tombstone_floors: self.tombstone_floors,
            entries: self.entries,
            acked_ledger: self.acked_ledger,
            retired_attempted_request_ids: self.retired_attempted_request_ids,
            next_sequence: self.next_sequence,
        };
        Ok((outbox, self.drafts, self.sticky_model_selection))
    }
}

static NEXT_TEMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// Classification of snapshot load errors so startup callers can quarantine corrupt files while
/// still failing closed on structural/security violations (symlinks, directories, I/O errors).
#[derive(Debug)]
pub(crate) enum OutboxLoadError {
    Corrupt(String),
    Fatal(FfiOutboxError),
}

impl OutboxLoadError {
    pub(crate) fn into_ffi(self) -> FfiOutboxError {
        match self {
            Self::Corrupt(reason) => FfiOutboxError::Persistence { reason },
            Self::Fatal(err) => err,
        }
    }
}

/// Atomic file store backing [`super::ComposerOutboxHandle`] across process restarts.
#[derive(Debug, Clone)]
pub(crate) struct OutboxFileStore {
    path: PathBuf,
}

impl OutboxFileStore {
    pub(crate) fn new(store_path: &str) -> Result<Self, FfiOutboxError> {
        let path = validate_store_path(store_path)?;
        Ok(Self { path })
    }

    pub(crate) fn from_conversations_path(
        conversations_path: &str,
    ) -> Result<Self, FfiOutboxError> {
        let path = outbox_store_path_from_conversations_path(conversations_path)?;
        Ok(Self { path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Load an existing snapshot if present, or return `Ok(None)` when the file does not yet exist.
    pub(crate) fn load_snapshot(
        &self,
    ) -> Result<Option<ComposerOutboxPersistentSnapshot>, OutboxLoadError> {
        let Some(bytes) = atomic_read_regular_file(&self.path, MAX_PERSISTED_OUTBOX_BYTES)? else {
            return Ok(None);
        };
        let snapshot: ComposerOutboxPersistentSnapshot =
            serde_json::from_slice(&bytes).map_err(|err| {
                OutboxLoadError::Corrupt(format!(
                    "failed to decode persisted outbox snapshot: {err}"
                ))
            })?;
        Ok(Some(snapshot))
    }

    /// Best-effort quarantine of a corrupt or unsupported-schema regular file to `<name>.corrupt`
    /// so `NativeClientHandle::new` recovers cleanly while preserving forensic evidence.
    pub(crate) fn quarantine_corrupt(&self) {
        let Ok(meta) = fs::symlink_metadata(&self.path) else {
            return;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return;
        }
        let Some(file_name) = self.path.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let quarantine_path = parent.join(format!("{file_name}.corrupt"));
        if fs::rename(&self.path, &quarantine_path).is_ok() {
            sync_parent_dir(parent);
        }
    }

    /// Atomically persist `snapshot` using a same-directory temp file, `sync_all()`, and `rename`.
    pub(crate) fn save_snapshot(
        &self,
        snapshot: &ComposerOutboxPersistentSnapshot,
    ) -> Result<(), FfiOutboxError> {
        let payload = serde_json::to_vec(snapshot).map_err(|err| FfiOutboxError::Persistence {
            reason: format!("failed to serialize outbox snapshot: {err}"),
        })?;
        atomic_write_regular_file(
            &self.path,
            ".composer-outbox",
            &payload,
            MAX_PERSISTED_OUTBOX_BYTES,
        )
    }
}

/// Read a bounded regular file while refusing symlinks, non-files, and inode races.
pub(crate) fn atomic_read_regular_file(
    path: &Path,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, OutboxLoadError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(OutboxLoadError::Fatal(FfiOutboxError::Persistence {
                reason: format!("failed to inspect store metadata: {err}"),
            }));
        }
    };
    if meta.file_type().is_symlink() {
        return Err(OutboxLoadError::Fatal(FfiOutboxError::Persistence {
            reason: "store path must not be a symlink".into(),
        }));
    }
    if !meta.is_file() {
        return Err(OutboxLoadError::Fatal(FfiOutboxError::Persistence {
            reason: "store path must be a regular file".into(),
        }));
    }
    if meta.len() > max_bytes {
        return Err(OutboxLoadError::Corrupt(format!(
            "store exceeds maximum size of {max_bytes} bytes"
        )));
    }
    let file = File::open(path).map_err(|err| {
        OutboxLoadError::Fatal(FfiOutboxError::Persistence {
            reason: format!("failed to open store: {err}"),
        })
    })?;
    let opened_meta = file.metadata().map_err(|err| {
        OutboxLoadError::Fatal(FfiOutboxError::Persistence {
            reason: format!("failed to fstat opened store: {err}"),
        })
    })?;
    if !opened_meta.is_file() || !same_regular_inode(&meta, &opened_meta) {
        return Err(OutboxLoadError::Fatal(FfiOutboxError::Persistence {
            reason: "store path changed or is not a regular file during open".into(),
        }));
    }
    let mut bytes = Vec::with_capacity(opened_meta.len().min(64 * 1024) as usize);
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| {
            OutboxLoadError::Fatal(FfiOutboxError::Persistence {
                reason: format!("failed to read store: {err}"),
            })
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(OutboxLoadError::Corrupt(format!(
            "store exceeds maximum size of {max_bytes} bytes"
        )));
    }
    Ok(Some(bytes))
}

/// Atomically persist `payload` to `path` via a private `0600` temp file, `sync_all`, and `rename`.
pub(crate) fn atomic_write_regular_file(
    path: &Path,
    temp_prefix: &str,
    payload: &[u8],
    max_bytes: u64,
) -> Result<(), FfiOutboxError> {
    if payload.len() as u64 > max_bytes {
        return Err(FfiOutboxError::Persistence {
            reason: format!("serialized payload exceeds maximum size of {max_bytes} bytes"),
        });
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|err| FfiOutboxError::Persistence {
        reason: format!("failed to create store directory: {err}"),
    })?;
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FfiOutboxError::Persistence {
                    reason: "store path must not be a symlink".into(),
                });
            }
            if !meta.is_file() {
                return Err(FfiOutboxError::Persistence {
                    reason: "store path must be a regular file".into(),
                });
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Err(FfiOutboxError::Persistence {
                reason: format!("failed to inspect store path: {err}"),
            });
        }
    }

    let pid = std::process::id();
    let mut tmp_path = None;
    let mut tmp_file = None;
    for _ in 0..16 {
        let nonce = NEXT_TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!("{temp_prefix}.{pid}.{nonce}.tmp"));
        match open_private_new_file(&candidate) {
            Ok(file) => {
                tmp_path = Some(candidate);
                tmp_file = Some(file);
                break;
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(FfiOutboxError::Persistence {
                    reason: format!("failed to create temporary store file: {err}"),
                });
            }
        }
    }
    let (Some(tmp_path), Some(mut file)) = (tmp_path, tmp_file) else {
        return Err(FfiOutboxError::Persistence {
            reason: "failed to allocate unique temporary store file".into(),
        });
    };

    let write_result = (|| -> std::io::Result<()> {
        file.write_all(payload)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(FfiOutboxError::Persistence {
            reason: format!("failed to write temporary store file: {err}"),
        });
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(FfiOutboxError::Persistence {
            reason: format!("failed to atomically replace store file: {err}"),
        });
    }
    sync_parent_dir(parent);
    Ok(())
}

pub(crate) fn validate_store_path(raw: &str) -> Result<PathBuf, FfiOutboxError> {
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path must not be empty or contain NUL bytes".into(),
        });
    }
    if raw == "."
        || raw.ends_with('/')
        || raw.ends_with('\\')
        || raw.ends_with("/.")
        || raw.ends_with("\\.")
    {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path must name a file, not a directory".into(),
        });
    }
    let path = PathBuf::from(raw);
    let Some(Component::Normal(file_os)) = path.components().next_back() else {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path must end in a normal filename".into(),
        });
    };
    let Some(file_name) = file_os.to_str() else {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path filename must be valid UTF-8".into(),
        });
    };
    if file_name.is_empty() {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path filename cannot be empty".into(),
        });
    }
    Ok(path)
}

/// Derive sibling `composer-outbox.json` beside `conversations_path` (matching `SiblingStoreLayout`).
pub(crate) fn outbox_store_path_from_conversations_path(
    conversations_path: &str,
) -> Result<PathBuf, FfiOutboxError> {
    let validated =
        validate_store_path(conversations_path).map_err(|_| FfiOutboxError::InvalidInput {
            field: "conversations_db_path".into(),
            reason: "conversations_db_path must name a file, not a directory".into(),
        })?;
    let file_name = validated
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or_default();
    if file_name.eq_ignore_ascii_case(COMPOSER_OUTBOX_STORE_FILENAME) {
        return Err(FfiOutboxError::InvalidInput {
            field: "conversations_db_path".into(),
            reason: format!(
                "conversations_db_path must not alias {COMPOSER_OUTBOX_STORE_FILENAME}"
            ),
        });
    }
    let sibling = match validated.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            parent.join(COMPOSER_OUTBOX_STORE_FILENAME)
        }
        _ => PathBuf::from(COMPOSER_OUTBOX_STORE_FILENAME),
    };
    Ok(sibling)
}

fn open_private_new_file(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

#[cfg(unix)]
fn same_regular_inode(lstat_meta: &fs::Metadata, fstat_meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    lstat_meta.dev() == fstat_meta.dev() && lstat_meta.ino() == fstat_meta.ino()
}

#[cfg(not(unix))]
fn same_regular_inode(_lstat_meta: &fs::Metadata, _fstat_meta: &fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn sync_parent_dir(parent: &Path) {
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent_dir(_parent: &Path) {}

#[cfg(test)]
mod draft_persistence_tests {
    use crate::composer_outbox_ffi::handle::ComposerOutboxHandle;
    use crate::composer_outbox_ffi::outbox_types::{FfiOutboxEntryKind, FfiOutboxError};
    use crate::composer_outbox_ffi::types::{
        FfiComposerAttachment, FfiComposerDraftKey, FfiComposerInteractionMode,
        FfiComposerModelSelection, FfiReasoningEffort,
    };

    #[test]
    fn persisted_draft_text_attachments_and_sticky_selection_survive_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir
            .path()
            .join("composer-outbox.json")
            .to_string_lossy()
            .into_owned();
        let key = FfiComposerDraftKey {
            environment_id: "env-1".into(),
            scope_id: "thr-1".into(),
        };
        let sticky = FfiComposerModelSelection {
            provider_instance_id: "antigravity".into(),
            model_id: "gemini-4-neon".into(),
            reasoning_effort: Some(FfiReasoningEffort::Max),
            interaction_mode: FfiComposerInteractionMode::Review,
        };

        {
            let handle = ComposerOutboxHandle::open_persistent(store_path.clone()).expect("open");
            handle
                .set_draft_text(key.clone(), "persist me".into(), 1_000)
                .expect("set text");
            handle
                .add_attachment(
                    key.clone(),
                    FfiComposerAttachment {
                        attachment_id: "att-1".into(),
                        file_path: "file:///documents/t3-composer-attachments/a.png".into(),
                        file_name: "a.png".into(),
                        mime_type: "image/png".into(),
                        byte_size: 512,
                        sha256_hex: "a".repeat(64),
                        staged_at_ms: 1_000,
                    },
                    1_010,
                )
                .expect("add attachment");
            handle
                .set_model_selection(
                    key.clone(),
                    FfiComposerModelSelection {
                        provider_instance_id: "codex".into(),
                        model_id: "gpt-6.3-astra".into(),
                        reasoning_effort: Some(FfiReasoningEffort::High),
                        interaction_mode: FfiComposerInteractionMode::Plan,
                    },
                    1_020,
                )
                .expect("set model");
            handle
                .set_draft_context(key.clone(), Some("msg-42".into()), None, 1_025)
                .expect("set context");
            handle
                .set_sticky_model_selection(Some(sticky.clone()))
                .expect("set sticky");
            handle.flush_drafts().expect("flush");
        }

        let raw = std::fs::read_to_string(&store_path).expect("read json");
        let doc: serde_json::Value = serde_json::from_str(&raw).expect("parse json");
        assert_eq!(doc["schemaVersion"], 2);

        let reopened = ComposerOutboxHandle::open_persistent(store_path).expect("reopen");
        assert_eq!(reopened.handle_stats().expect("stats").draft_count, 1);
        assert_eq!(
            reopened
                .handle_stats()
                .expect("stats")
                .composer_pending_changes,
            0
        );
        assert_eq!(reopened.list_drafts().expect("list drafts").len(), 1);
        let draft = reopened
            .get_draft(key)
            .expect("get draft")
            .expect("draft must survive restart");
        assert_eq!(draft.text, "persist me");
        assert_eq!(draft.attachments.len(), 1);
        assert_eq!(draft.attachments[0].file_name, "a.png");
        assert_eq!(
            draft.model_selection.expect("model").model_id,
            "gpt-6.3-astra"
        );
        assert_eq!(draft.reply_to_message_id.as_deref(), Some("msg-42"));
        assert_eq!(
            reopened.get_sticky_model_selection().expect("sticky"),
            Some(sticky)
        );
    }

    #[test]
    fn legacy_schema_v1_file_loads_cleanly_and_upgrades_to_v2() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("composer-outbox.json");
        let v1 = serde_json::json!({
            "schemaVersion": 1,
            "migrationCleanupComplete": true,
            "tombstoneFloors": { "env-1": 3 },
            "entries": [],
            "ackedLedger": [],
            "retiredAttemptedRequestIds": [],
            "nextSequence": 7
        });
        std::fs::write(&store_path, v1.to_string()).expect("write v1");

        let path_str = store_path.to_string_lossy().into_owned();
        {
            let handle = ComposerOutboxHandle::open_persistent(path_str.clone()).expect("open v1");
            assert!(handle.list_drafts().expect("drafts").is_empty());
            assert_eq!(handle.get_sticky_model_selection().expect("sticky"), None);
            handle
                .set_draft_text(
                    FfiComposerDraftKey {
                        environment_id: "env-1".into(),
                        scope_id: "thr-new".into(),
                    },
                    "upgraded draft".into(),
                    2_000,
                )
                .expect("set draft");
        }

        let raw = std::fs::read_to_string(&store_path).expect("read upgraded");
        let doc: serde_json::Value = serde_json::from_str(&raw).expect("parse json");
        assert_eq!(doc["schemaVersion"], 2);

        let reopened = ComposerOutboxHandle::open_persistent(path_str).expect("reopen v2");
        let draft = reopened
            .get_draft(FfiComposerDraftKey {
                environment_id: "env-1".into(),
                scope_id: "thr-new".into(),
            })
            .expect("get")
            .expect("upgraded draft");
        assert_eq!(draft.text, "upgraded draft");
    }

    #[test]
    fn submit_clears_persisted_draft_and_edit_crash_preserves_stashed_private_draft() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir
            .path()
            .join("composer-outbox.json")
            .to_string_lossy()
            .into_owned();
        let key = FfiComposerDraftKey {
            environment_id: "env-1".into(),
            scope_id: "thr-1".into(),
        };

        {
            let handle = ComposerOutboxHandle::open_persistent(store_path.clone()).expect("open");
            handle
                .set_draft_text(key.clone(), "queued msg".into(), 1_000)
                .expect("set text");
            handle.flush_drafts().expect("flush");
            handle
                .submit_draft_to_outbox(
                    key.clone(),
                    "entry-1".into(),
                    "req-1".into(),
                    FfiOutboxEntryKind::ThreadMessage,
                    false,
                    1_010,
                )
                .expect("submit");
        }
        {
            let reopened = ComposerOutboxHandle::open_persistent(store_path.clone()).expect("open");
            assert!(reopened.get_draft(key.clone()).expect("get").is_none());
            assert_eq!(
                reopened
                    .list_outbox_entries(None, None)
                    .expect("list")
                    .len(),
                1
            );
            reopened
                .set_draft_text(key.clone(), "private unsent draft".into(), 2_000)
                .expect("private draft");
            reopened
                .begin_editing_outbox_entry(
                    key.clone(),
                    "entry-1".into(),
                    "temporary edit buffer".into(),
                    2_010,
                )
                .expect("begin edit");
            reopened.flush_drafts().expect("flush during edit");
        }

        let after_crash = ComposerOutboxHandle::open_persistent(store_path).expect("reopen");
        let draft = after_crash
            .get_draft(key)
            .expect("get")
            .expect("private draft preserved");
        assert_eq!(draft.text, "private unsent draft");
        assert_eq!(draft.editing_outbox_entry_id, None);
        let entries = after_crash.list_outbox_entries(None, None).expect("list");
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].is_editing);
    }

    #[test]
    fn sticky_model_selection_validates_input_and_rolls_back_on_write_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("composer-outbox.json");
        let handle =
            ComposerOutboxHandle::open_persistent(store_path.to_string_lossy().into_owned())
                .expect("open");

        assert!(matches!(
            handle.set_sticky_model_selection(Some(FfiComposerModelSelection {
                provider_instance_id: "   ".into(),
                model_id: "gpt-6.3-astra".into(),
                reasoning_effort: None,
                interaction_mode: FfiComposerInteractionMode::Default,
            })),
            Err(FfiOutboxError::InvalidInput { .. })
        ));

        std::fs::create_dir(&store_path).expect("blocking dir");
        assert!(matches!(
            handle.set_sticky_model_selection(Some(FfiComposerModelSelection {
                provider_instance_id: "codex".into(),
                model_id: "gpt-6.3-astra".into(),
                reasoning_effort: Some(FfiReasoningEffort::High),
                interaction_mode: FfiComposerInteractionMode::Default,
            })),
            Err(FfiOutboxError::Persistence { .. })
        ));
        assert_eq!(handle.get_sticky_model_selection().expect("sticky"), None);
    }

    #[test]
    fn thread_baseline_canonical_legacy_and_lru() {
        use crate::cache::{
            CacheReadClass, CacheWriteClass, CacheWriteOp, ConversationCache,
            default_conversation_cache_config, legacy_thread_baseline_scope_key,
            thread_baseline_scope_key,
        };
        let dir = tempfile::tempdir().expect("td");
        let p = dir.path().join("c.sqlite").to_string_lossy().into_owned();
        let c = ConversationCache::new(p, default_conversation_cache_config()).expect("new");
        let g = c.generation();
        let (r, w) = (CacheReadClass::Required, CacheWriteClass::Essential);
        let ld = |e: &str, t: &str| c.load_thread_baseline(g, r, e.into(), t.into()).expect("l");
        let sv = |e: &str, t: &str, s, b: &[u8]| {
            c.save_thread_baseline(g, w, e.into(), t.into(), s, b.to_vec())
        };
        assert_eq!(thread_baseline_scope_key("e".into(), "t".into()), "e:t");
        let leg = legacy_thread_baseline_scope_key("e\"1".into(), "t:1".into());
        assert!(c.load_thread_baseline(g, r, "".into(), "t".into()).is_err());
        c.write(
            g,
            w,
            CacheWriteOp::ReplaceBaseline {
                scope: leg.clone(),
                seq: 12,
                payload: b"l".into(),
            },
        )
        .expect("w");
        assert_eq!(ld("e\"1", "t:1").expect("h1").scope, leg);
        sv("e\"1", "t:1", 15, b"c").expect("can");
        assert_eq!(ld("e\"1", "t:1").expect("h2").scope, "e\"1:t:1");
        c.write(
            g,
            w,
            CacheWriteOp::RemoveScope {
                scope: "e\"1:t:1".into(),
            },
        )
        .expect("rm");
        assert!(ld("e\"1", "t:1").is_none());
        sv("e", "channel-bot:m", 1, b"b").expect("bot");
        for i in 0..goat2_client_cache::MAX_THREAD_BASELINE_ORDINARY_SCOPES as u64 + 2 {
            sv("e", &format!("thr-{i:02}"), i + 1, b"x").expect("o");
        }
        assert!(ld("e", "thr-00").is_none() && ld("e", "thr-01").is_none());
        assert!(ld("e", "thr-02").is_some() && ld("e", "channel-bot:m").is_some());
        assert!(c.verify_consistency(g).expect("v").is_empty());
    }
}
