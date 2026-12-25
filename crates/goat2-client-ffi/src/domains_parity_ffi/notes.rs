//! Thin UniFFI handle for `goat2_client_core::domains::notes::NotesStore`, backed by durable
//! `note_outbox` persistence and `revoked_envs` tombstones in `shell-store.sqlite`.

use std::path::{Component, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_client_core::domains::notes::{
    NoteConflict, NoteConflictOutcome, NoteConflictResolution, NoteDraft, NoteFilter, NoteItemKind,
    NoteOutbox, NoteOutboxEdit, NoteOutboxError, NoteOutboxKv, NoteOutboxRow, NoteOutboxState,
    NoteRecord, NoteWriteReply, NotesChange, NotesChangeBatch, NotesHubRequest, NotesStore,
    NotesWireError, RevokedEnvReason, RevokedEnvTombstone, build_notes_hub_request,
    canonical_note_path, check_outbox_id, classify_note_write_reply, resolve_note_file_path,
};

use super::wake::{FfiParityDomain, FfiParityStoreError, ParityChangeListener, ParityStoreCell};
use crate::cache::{CacheReadClass, CacheWriteClass};
use crate::cache_shell_ffi::{
    CacheShellHandle,
    types::{CacheShellError, FfiKvDurability, FfiKvWrite, default_cache_shell_config},
};
use crate::rpc_ffi::FfiRpcRequestSpec;

const SHELL_KV_SCAN_LIMIT: u32 = 1_000;

macro_rules! bi {
    ($a:ident <=> $b:ident { $($v:ident),+ }) => {
        impl From<$a> for $b { fn from(x: $a) -> Self { match x { $($a::$v => $b::$v),+ } } }
        impl From<$b> for $a { fn from(x: $b) -> Self { match x { $($b::$v => $a::$v),+ } } }
    };
}

macro_rules! map_struct {
    ($s:ident => $d:ident { $($f:ident : $e:expr),+ }) => {
        impl From<$s> for $d { fn from(v: $s) -> Self { Self { $($f: $e(v.$f)),+ } } }
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiNoteConflictResolution {
    KeepLocal,
    KeepRemote,
    SaveAsCopy,
}
bi!(FfiNoteConflictResolution <=> NoteConflictResolution { KeepLocal, KeepRemote, SaveAsCopy });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiNoteItemKind {
    Note,
    Artifact,
}
bi!(FfiNoteItemKind <=> NoteItemKind { Note, Artifact });

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteRecord {
    pub note_id: String,
    pub environment_id: String,
    pub kind: FfiNoteItemKind,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub version: u64,
    pub updated_at_ms: u64,
    pub content_hash: Option<String>,
}
map_struct!(FfiNoteRecord => NoteRecord { note_id: |x| x, environment_id: |x| x, kind: Into::into, title: |x| x, body: |x| x, tags: |x| x, pinned: |x| x, version: |x| x, updated_at_ms: |x| x, content_hash: |x| x });
map_struct!(NoteRecord => FfiNoteRecord { note_id: |x| x, environment_id: |x| x, kind: Into::into, title: |x| x, body: |x| x, tags: |x| x, pinned: |x| x, version: |x| x, updated_at_ms: |x| x, content_hash: |x| x });

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteDraft {
    pub note_id: String,
    pub base_version: u64,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub updated_at_ms: u64,
    pub dirty: bool,
}
map_struct!(NoteDraft => FfiNoteDraft { note_id: |x| x, base_version: |x| x, title: |x| x, body: |x| x, tags: |x| x, updated_at_ms: |x| x, dirty: |x| x });

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteConflict {
    pub note_id: String,
    pub base_version: u64,
    pub remote_version: u64,
    pub local_title: String,
    pub local_body: String,
    pub local_tags: Vec<String>,
    pub remote_title: String,
    pub remote_body: String,
    pub remote_tags: Vec<String>,
}
map_struct!(NoteConflict => FfiNoteConflict { note_id: |x| x, base_version: |x| x, remote_version: |x| x, local_title: |x| x, local_body: |x| x, local_tags: |x| x, remote_title: |x| x, remote_body: |x| x, remote_tags: |x| x });

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteFilter {
    pub query: String,
    pub required_tags: Vec<String>,
    pub kind: Option<FfiNoteItemKind>,
    pub pinned_only: bool,
}
map_struct!(FfiNoteFilter => NoteFilter { query: |x| x, required_tags: |x| x, kind: |x: Option<FfiNoteItemKind>| x.map(Into::into), pinned_only: |x| x });

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteConflictOutcome {
    pub note_id: String,
    pub resolution: FfiNoteConflictResolution,
    pub request: Option<FfiRpcRequestSpec>,
    pub copy_title: Option<String>,
}
map_struct!(NoteConflictOutcome => FfiNoteConflictOutcome { note_id: |x| x, resolution: Into::into, request: |x: Option<_>| x.map(Into::into), copy_title: |x| x });

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNotesChange {
    CatalogHydrated {
        note_count: u64,
        conflict_count: u64,
    },
    NoteUpserted {
        note_id: String,
        version: u64,
    },
    NoteDeleted {
        note_id: String,
    },
    DraftUpdated {
        note_id: String,
        base_version: u64,
        dirty: bool,
    },
    ConflictDetected {
        note_id: String,
        base_version: u64,
        remote_version: u64,
    },
    ConflictResolved {
        note_id: String,
        resolution: FfiNoteConflictResolution,
    },
    FilterUpdated {
        matched_count: u64,
    },
}

macro_rules! map_change {
    ($v:expr; $($var:ident { $($f:ident $(=> $conv:ident)?),+ }),+ $(,)?) => {
        match $v {
            $(NotesChange::$var { $($f),+ } => Self::$var { $($f $(: $f.$conv())?),+ }),+
        }
    };
}

impl From<NotesChange> for FfiNotesChange {
    fn from(v: NotesChange) -> Self {
        map_change!(v;
            CatalogHydrated { note_count, conflict_count },
            NoteUpserted { note_id, version },
            NoteDeleted { note_id },
            DraftUpdated { note_id, base_version, dirty },
            ConflictDetected { note_id, base_version, remote_version },
            ConflictResolved { note_id, resolution => into },
            FilterUpdated { matched_count },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNotesChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiNotesChange>,
    pub has_more: bool,
}
map_struct!(NotesChangeBatch => FfiNotesChangeBatch { from_revision: |x| x, revision: |x| x, changes: |x: Vec<_>| x.into_iter().map(Into::into).collect(), has_more: |x| x });

/// Delivery state of a queued offline note edit (`note_outbox`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiNoteOutboxState {
    Pending,
    Conflict,
}
bi!(FfiNoteOutboxState <=> NoteOutboxState { Pending, Conflict });

/// Durable queued offline note edit persisted in `note_outbox` (native & legacy RN compatible).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteOutboxEntry {
    pub environment_id: String,
    pub path: String,
    pub title: Option<String>,
    pub body: String,
    pub status: Option<String>,
    pub tags: Vec<String>,
    pub base_revision: Option<String>,
    pub local_updated_at_ms: u64,
    pub state: FfiNoteOutboxState,
    pub conflict_remote_json: Option<String>,
    pub in_flight: bool,
}
map_struct!(NoteOutboxRow => FfiNoteOutboxEntry { environment_id: |x| x, path: |x| x, title: |x| x, body: |x| x, status: |x| x, tags: |x| x, base_revision: |x| x, local_updated_at_ms: |x| x, state: Into::into, conflict_remote_json: |x| x, in_flight: |x| x });

/// Input payload for enqueueing an offline note edit into `note_outbox`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteOutboxWrite {
    pub environment_id: String,
    pub path: String,
    pub title: Option<String>,
    pub body: String,
    pub status: Option<String>,
    pub tags: Vec<String>,
    pub base_revision: Option<String>,
    pub now_ms: u64,
}
map_struct!(FfiNoteOutboxWrite => NoteOutboxEdit { environment_id: |x| x, path: |x| x, title: |x| x, body: |x| x, status: |x| x, tags: |x| x, base_revision: |x| x, now_ms: |x| x });

/// What to do with the reply to `notes.write`. Only `Saved` may acknowledge the queued edit.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNoteWriteReply {
    Saved {
        revision: String,
    },
    Conflict {
        current_json: String,
        current_revision: String,
    },
    /// Read the note, then mark the edit as conflicting with it.
    Exists,
    Retry {
        message: String,
    },
}
impl From<NoteWriteReply> for FfiNoteWriteReply {
    fn from(v: NoteWriteReply) -> Self {
        match v {
            NoteWriteReply::Saved { revision } => Self::Saved { revision },
            NoteWriteReply::Conflict {
                current_json,
                current_revision,
            } => Self::Conflict {
                current_json,
                current_revision,
            },
            NoteWriteReply::Exists => Self::Exists,
            NoteWriteReply::Retry { message } => Self::Retry { message },
        }
    }
}

/// The one spelling of a note path: NFC, without outer whitespace, checked against the Notes contract.
#[uniffi::export]
pub fn note_canonical_path(path: String) -> Result<String, FfiParityStoreError> {
    canonical_note_path(&path).map_err(wire)
}

/// Path from the notes root of the attachment that `src` names inside the note at `note_path`, if it is one.
#[uniffi::export]
pub fn note_file_path(note_path: String, src: String) -> Option<String> {
    resolve_note_file_path(&note_path, &src)
}

/// Reads the reply or error of a `notes.write` for the note at `path`.
#[uniffi::export]
pub fn note_classify_write_reply(
    path: String,
    reply_json: String,
) -> Result<FfiNoteWriteReply, FfiParityStoreError> {
    classify_note_write_reply(&path, &reply_json)
        .map(Into::into)
        .map_err(wire)
}

/// Reason an environment's offline data was revoked or wiped (Part 9 P9-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiRevokedEnvReason {
    Ws4401,
    RoomRevoked,
    SealedKeyLost,
    EnvironmentRemoved,
}
bi!(FfiRevokedEnvReason <=> RevokedEnvReason { Ws4401, RoomRevoked, SealedKeyLost, EnvironmentRemoved });

/// Durable revocation tombstone persisted in `revoked_envs`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRevokedEnvTombstone {
    pub environment_id: String,
    pub reason: FfiRevokedEnvReason,
    pub revoked_at_ms: u64,
    pub active: bool,
    pub generation: u64,
}
map_struct!(RevokedEnvTombstone => FfiRevokedEnvTombstone { environment_id: |x| x, reason: Into::into, revoked_at_ms: |x| x, active: |x| x, generation: |x| x });

type Res<T> = Result<T, FfiParityStoreError>;
type Row = Option<FfiNoteOutboxEntry>;
use FfiParityStoreError as E;
macro_rules! errs {
    ($($f:ident => $v:ident),+ $(,)?) => {
        $(fn $f(m: impl std::fmt::Display) -> E { E::$v { reason: m.to_string() } })+
    };
}
errs!(inv => InvalidInput, int => Internal, cap => CapacityExceeded, conf => Conflict, perm => PermissionDenied);
fn wire(err: NotesWireError) -> E {
    match err {
        NotesWireError::BodyTooLarge { .. } => cap(err),
        NotesWireError::InvalidTransition { .. } => conf(err),
        _ => inv(err),
    }
}
fn outbox_err(err: NoteOutboxError) -> E {
    match err {
        NoteOutboxError::Rule(rule) => wire(rule),
        NoteOutboxError::Invalid { reason } => E::InvalidInput { reason },
        NoteOutboxError::NotFound { .. } => E::NotFound {
            reason: err.to_string(),
        },
        NoteOutboxError::Capacity { reason } => E::CapacityExceeded { reason },
        NoteOutboxError::Revoked { .. } => perm(err),
        NoteOutboxError::Storage { reason } => E::Internal { reason },
    }
}
fn map_sh(err: CacheShellError) -> NoteOutboxError {
    match err {
        CacheShellError::InvalidInput { reason } => NoteOutboxError::Invalid { reason },
        other => NoteOutboxError::Storage {
            reason: format!("shell-store persistence failed: {other}"),
        },
    }
}
fn check_db_path(raw: &str) -> Res<()> {
    check_outbox_id("store_path", raw).map_err(outbox_err)?;
    let p = PathBuf::from(raw);
    let ok = matches!(p.components().next_back(), Some(Component::Normal(n)) if n.to_str().is_some_and(|s| !s.is_empty()));
    let bad = raw == "."
        || raw.ends_with(['/', '\\'])
        || ["/.", "\\."].iter().any(|s| raw.ends_with(s))
        || !ok;
    if bad {
        return Err(inv("store_path must name a file"));
    }
    match std::fs::symlink_metadata(&p) {
        Ok(m) if m.file_type().is_symlink() || !m.is_file() => Err(inv("invalid store_path")),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(int(format!("inspect store_path: {e}"))),
    }
}

/// The outbox rows in `shell-store.sqlite`.
struct ShellKv(Arc<CacheShellHandle>);

impl NoteOutboxKv for ShellKv {
    fn scan(&self, ns: &str, prefix: &str) -> Result<Vec<(String, String)>, NoteOutboxError> {
        let (g, rc) = (self.0.generation(), CacheReadClass::Required);
        let lim = Some(SHELL_KV_SCAN_LIMIT);
        let rows = self
            .0
            .kv_prefix_scan(g, rc, ns.into(), prefix.into(), lim, 0);
        let rows = rows.map_err(map_sh)?.into_iter();
        Ok(rows.map(|r| (r.key, r.value)).collect())
    }
    fn put(&self, ns: &str, key: String, value: String, ts: u64) -> Result<(), NoteOutboxError> {
        let w = FfiKvWrite {
            namespace: ns.into(),
            key,
            value,
            durability: FfiKvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: i64::try_from(ts).unwrap_or(i64::MAX),
        };
        let (g, wc) = (self.0.generation(), CacheWriteClass::Essential);
        self.0.kv_set(g, wc, w).map_err(map_sh)
    }
    fn delete(&self, ns: &str, key: String) -> Result<(), NoteOutboxError> {
        let (g, wc) = (self.0.generation(), CacheWriteClass::Essential);
        self.0.kv_delete(g, wc, ns.into(), key).map_err(map_sh)?;
        Ok(())
    }
}

/// Thread-safe UniFFI facade over [`NotesStore`] with durable `note_outbox` and `revoked_envs`.
#[derive(uniffi::Object)]
pub struct NotesStoreHandle {
    cell: ParityStoreCell<NotesStore>,
    outbox: Mutex<NoteOutbox<ShellKv>>,
}

impl NotesStoreHandle {
    fn build(environment_id: String, outbox: NoteOutbox<ShellKv>) -> Arc<Self> {
        Arc::new(Self {
            cell: ParityStoreCell::new(FfiParityDomain::Notes, NotesStore::new(environment_id)),
            outbox: Mutex::new(outbox),
        })
    }
    fn lock_outbox(&self) -> Res<MutexGuard<'_, NoteOutbox<ShellKv>>> {
        self.outbox.lock().map_err(|_| E::Poisoned)
    }
    /// Runs one outbox operation under its lock.
    fn ob<T>(
        &self,
        f: impl FnOnce(&mut NoteOutbox<ShellKv>) -> Result<T, NoteOutboxError>,
    ) -> Res<T> {
        f(&mut *self.lock_outbox()?).map_err(outbox_err)
    }
    fn ob_row(
        &self,
        f: impl FnOnce(&mut NoteOutbox<ShellKv>) -> Result<Option<NoteOutboxRow>, NoteOutboxError>,
    ) -> Res<Row> {
        Ok(self.ob(f)?.map(Into::into))
    }
    fn c_mut<T, O: From<T>, R: Into<E>>(
        &self,
        f: impl FnOnce(&mut NotesStore) -> Result<T, R>,
    ) -> Res<O> {
        self.cell
            .mutate(f, meta)?
            .map(Into::into)
            .map_err(Into::into)
    }
    fn c_rd<T, O: From<T>, R: Into<E>>(
        &self,
        f: impl FnOnce(&NotesStore) -> Result<T, R>,
    ) -> Res<O> {
        self.cell.read(f)?.map(Into::into).map_err(Into::into)
    }
}

fn meta(store: &NotesStore) -> (u64, u64) {
    (store.revision(), store.pending_changes())
}

#[uniffi::export]
impl NotesStoreHandle {
    #[uniffi::constructor]
    pub fn new(environment_id: String) -> Arc<Self> {
        Self::build(environment_id, NoteOutbox::default())
    }
    /// Construct a `NotesStoreHandle` backed by a standalone `shell-store.sqlite` at `store_path`.
    /// Mobile/iOS callers MUST prefer [`Self::open_with_shell_cache`] for `0xdead10cc` quiescing.
    #[uniffi::constructor]
    pub fn open_persistent(
        environment_id: String,
        store_path: String,
    ) -> Result<Arc<Self>, FfiParityStoreError> {
        check_db_path(&store_path)?;
        let sh = CacheShellHandle::new(store_path, default_cache_shell_config())
            .map_err(|e| outbox_err(map_sh(e)))?;
        Self::open_with_shell_cache(environment_id, sh)
    }
    /// Construct a `NotesStoreHandle` sharing an existing `0xdead10cc`-safe [`CacheShellHandle`].
    #[uniffi::constructor]
    pub fn open_with_shell_cache(
        environment_id: String,
        shell_cache: Arc<CacheShellHandle>,
    ) -> Result<Arc<Self>, FfiParityStoreError> {
        let outbox = NoteOutbox::open(ShellKv(shell_cache)).map_err(outbox_err)?;
        Ok(Self::build(environment_id, outbox))
    }
    /// Enqueue or update an offline note edit in the durable `note_outbox` namespace.
    pub fn enqueue_note_outbox(
        &self,
        write: FfiNoteOutboxWrite,
    ) -> Result<FfiNoteOutboxEntry, FfiParityStoreError> {
        Ok(self.ob(|o| o.enqueue(write.into()))?.into())
    }
    pub fn list_note_outbox(
        &self,
        environment_id: Option<String>,
    ) -> Result<Vec<FfiNoteOutboxEntry>, FfiParityStoreError> {
        let rows = self.lock_outbox()?.rows(environment_id.as_deref());
        Ok(rows.into_iter().map(Into::into).collect())
    }
    pub fn mark_note_outbox_in_flight(
        &self,
        environment_id: String,
        path: String,
    ) -> Result<FfiNoteOutboxEntry, FfiParityStoreError> {
        self.ob_row(|o| o.mark_in_flight(&environment_id, &path))?
            .ok_or_else(|| int("missing entry"))
    }
    pub fn ack_note_outbox(
        &self,
        environment_id: String,
        path: String,
        sent_updated_at_ms: u64,
        new_revision: String,
    ) -> Result<Option<FfiNoteOutboxEntry>, FfiParityStoreError> {
        self.ob_row(|o| o.acknowledge(&environment_id, &path, sent_updated_at_ms, new_revision))
    }
    pub fn mark_note_outbox_conflict(
        &self,
        environment_id: String,
        path: String,
        remote_note_json: String,
    ) -> Result<FfiNoteOutboxEntry, FfiParityStoreError> {
        self.ob_row(|o| o.mark_conflict(&environment_id, &path, remote_note_json))?
            .ok_or_else(|| int("missing entry"))
    }
    pub fn resolve_note_outbox_conflict(
        &self,
        environment_id: String,
        path: String,
        keep_mine: bool,
        new_base_revision: Option<String>,
    ) -> Result<Option<FfiNoteOutboxEntry>, FfiParityStoreError> {
        self.ob_row(|o| o.resolve_conflict(&environment_id, &path, keep_mine, new_base_revision))
    }
    /// Make a sent edit pending again after its request failed, and return the row now held. `sent_updated_at_ms` names
    /// the failed request, so a late failure leaves a newer send alone. `None` clears whatever is on its way.
    pub fn clear_in_flight(
        &self,
        environment_id: String,
        path: String,
        sent_updated_at_ms: Option<u64>,
    ) -> Result<Option<FfiNoteOutboxEntry>, FfiParityStoreError> {
        self.ob_row(|o| o.clear_in_flight(&environment_id, &path, sent_updated_at_ms))
    }
    /// Make every sent edit of one host pending again, as before a new delivery run. Returns how many there were.
    pub fn clear_host_in_flight(&self, environment_id: String) -> Result<u64, FfiParityStoreError> {
        self.ob(|o| o.clear_host_in_flight(&environment_id))
    }
    /// Delete every queued edit of a removed host, and refuse later ones until `reinstate_environment`. Unlike
    /// `revoke_environment` this leaves no tombstone. After an error, call it again to delete the rest.
    pub fn clear_host_outbox(&self, environment_id: String) -> Result<u64, FfiParityStoreError> {
        self.ob(|o| o.clear_host(&environment_id))
    }
    /// Drop the notes, drafts and conflicts this handle holds for its own host. Returns how many notes and drafts.
    pub fn clear_host_catalog(&self) -> Result<u64, FfiParityStoreError> {
        self.cell.mutate(|s| s.clear_host() as u64, meta)
    }
    pub fn remove_note_outbox(
        &self,
        environment_id: String,
        path: String,
    ) -> Result<bool, FfiParityStoreError> {
        self.ob(|o| o.remove(&environment_id, &path))
    }
    /// Persist a durable revocation tombstone and wipe all queued `note_outbox` entries for `environment_id`.
    pub fn revoke_environment(
        &self,
        environment_id: String,
        reason: FfiRevokedEnvReason,
        now_ms: u64,
    ) -> Result<FfiRevokedEnvTombstone, FfiParityStoreError> {
        Ok(self
            .ob(|o| o.revoke(environment_id, reason.into(), now_ms))?
            .into())
    }
    /// Lift an active revocation block, or the block `clear_host_outbox` left, after re-pairing while keeping the
    /// durable `revoked_at_ms` floor.
    pub fn reinstate_environment(
        &self,
        environment_id: String,
    ) -> Result<Option<FfiRevokedEnvTombstone>, FfiParityStoreError> {
        Ok(self.ob(|o| o.reinstate(&environment_id))?.map(Into::into))
    }
    pub fn get_revoked_env_tombstone(
        &self,
        environment_id: String,
    ) -> Result<Option<FfiRevokedEnvTombstone>, FfiParityStoreError> {
        self.ob(|o| {
            check_outbox_id("environment_id", &environment_id)?;
            Ok(o.tombstone(&environment_id).cloned().map(Into::into))
        })
    }
    pub fn is_environment_revoked(
        &self,
        environment_id: String,
    ) -> Result<bool, FfiParityStoreError> {
        self.ob(|o| {
            check_outbox_id("environment_id", &environment_id)?;
            Ok(o.is_revoked(&environment_id))
        })
    }
    pub fn list_revoked_envs(&self) -> Result<Vec<FfiRevokedEnvTombstone>, FfiParityStoreError> {
        let outbox = self.lock_outbox()?;
        Ok(outbox.tombstones().cloned().map(Into::into).collect())
    }
    pub fn edit_draft(
        &self,
        note_id: String,
        title: String,
        body: String,
        tags: Vec<String>,
        now_ms: u64,
    ) -> Result<FfiNoteDraft, FfiParityStoreError> {
        self.c_mut(|s| s.edit_draft(&note_id, title, body, tags, now_ms))
    }
    pub fn discard_draft(&self, note_id: String) -> Result<bool, FfiParityStoreError> {
        self.cell.mutate(|s| s.discard_draft(&note_id), meta)
    }
    /// Build any request of the Notes hub from `{"kind":"write","path":…}`, with canonical paths and checked fields.
    pub fn build_hub_note_request(
        &self,
        request_json: String,
    ) -> Result<FfiRpcRequestSpec, FfiParityStoreError> {
        let request: NotesHubRequest = serde_json::from_str(&request_json).map_err(inv)?;
        let env = self.cell.read(|s| s.environment_id().to_owned())?;
        let spec = build_notes_hub_request(&env, &request).map_err(wire)?;
        Ok(spec.into())
    }
    pub fn resolve_conflict(
        &self,
        note_id: String,
        strategy: FfiNoteConflictResolution,
        now_ms: u64,
    ) -> Result<FfiNoteConflictOutcome, FfiParityStoreError> {
        self.c_mut(|s| s.resolve_conflict(&note_id, strategy.into(), now_ms))
    }
    pub fn set_filter(&self, filter: FfiNoteFilter) -> Result<(), FfiParityStoreError> {
        self.cell.mutate(|s| s.set_filter(filter.into()), meta)
    }
    pub fn subscribe(
        &self,
        listener: Arc<dyn ParityChangeListener>,
    ) -> Result<u64, FfiParityStoreError> {
        self.cell.subscribe(listener, meta)
    }
    pub fn unsubscribe(&self, id: u64) -> Result<bool, FfiParityStoreError> {
        self.cell.unsubscribe(id, meta)
    }
    pub fn drain_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiNotesChangeBatch, FfiParityStoreError> {
        self.cell
            .drain(byte_budget, |s, b| s.drain_changes(b).into())
    }
    pub fn listener_failures(&self) -> u64 {
        self.cell.listener_failures()
    }
}

/// Not called by an app today, so not exported.
impl NotesStoreHandle {
    pub fn persistence_path(&self) -> Result<Option<String>, FfiParityStoreError> {
        Ok(self.lock_outbox()?.kv().map(|kv| kv.0.path()))
    }

    pub fn hydrate_catalog(&self, records: Vec<FfiNoteRecord>) -> Result<(), FfiParityStoreError> {
        let converted: Vec<NoteRecord> = records.into_iter().map(Into::into).collect();
        self.c_mut(|s| s.hydrate_catalog(converted))
    }
    pub fn upsert_remote_note(&self, record: FfiNoteRecord) -> Result<(), FfiParityStoreError> {
        self.c_mut(|s| s.upsert_remote_note(record.into()))
    }
    pub fn remove_remote_note(&self, note_id: String) -> Result<bool, FfiParityStoreError> {
        self.cell.mutate(|s| s.remove_remote_note(&note_id), meta)
    }
    pub fn build_create_request(
        &self,
        kind: FfiNoteItemKind,
        title: String,
        body: String,
        tags: Vec<String>,
    ) -> Result<FfiRpcRequestSpec, FfiParityStoreError> {
        self.c_rd(|s| s.build_create_request(kind.into(), &title, &body, &tags))
    }
    pub fn build_save_request(
        &self,
        note_id: String,
        expected_version: u64,
        title: String,
        body: String,
        tags: Vec<String>,
    ) -> Result<FfiRpcRequestSpec, FfiParityStoreError> {
        self.c_rd(|s| s.build_save_request(&note_id, expected_version, &title, &body, &tags))
    }
    pub fn build_save_draft_request(
        &self,
        note_id: String,
    ) -> Result<FfiRpcRequestSpec, FfiParityStoreError> {
        self.c_rd(|s| s.build_save_draft_request(&note_id))
    }
    pub fn active_conflicts(&self) -> Result<Vec<FfiNoteConflict>, FfiParityStoreError> {
        self.cell
            .read(|s| s.active_conflicts().into_iter().map(Into::into).collect())
    }
    pub fn filtered_notes(&self) -> Result<Vec<FfiNoteRecord>, FfiParityStoreError> {
        self.cell
            .read(|s| s.filtered_notes().into_iter().map(Into::into).collect())
    }
    pub fn all_tags(&self) -> Result<Vec<String>, FfiParityStoreError> {
        self.cell.read(NotesStore::all_tags)
    }
}

#[cfg(test)]
mod outbox_tests {
    use goat2_client_core::domains::notes::{
        MAX_CONFLICT_REMOTE_JSON_BYTES, NOTE_OUTBOX_KV_NAMESPACE, note_outbox_kv_key as kv_key,
    };

    use super::{NotesStoreHandle as H, *};
    fn enq(h: &H, e: &str, p: &str, b: &str, t: u64) -> Res<FfiNoteOutboxEntry> {
        h.enqueue_note_outbox(FfiNoteOutboxWrite {
            environment_id: e.into(),
            path: p.into(),
            title: None,
            body: b.into(),
            status: Some("doing".into()),
            tags: vec![],
            base_revision: None,
            now_ms: t,
        })
    }
    fn seed(sh: &CacheShellHandle, e: &str, p: &str, val: &str, ts: i64) {
        let w = FfiKvWrite {
            namespace: NOTE_OUTBOX_KV_NAMESPACE.into(),
            key: kv_key(e, p).expect("k"),
            value: val.into(),
            durability: FfiKvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: ts,
        };
        let wc = CacheWriteClass::Essential;
        sh.kv_set(sh.generation(), wc, w).expect("seed");
    }
    /// Two spellings of one file name are one note.
    #[test]
    fn note_outbox_spellings_share_one_row() {
        let h = H::new("e1".into());
        enq(&h, "e1", "cafe\u{301}.md", "one", 1).expect("nfd");
        enq(&h, "e1", "caf\u{e9}.md", "two", 2).expect("nfc");
        let rows = h.list_note_outbox(None).expect("list");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].path.as_str(), rows[0].body.as_str()),
            ("caf\u{e9}.md", "two")
        );
    }
    fn open(dir: &tempfile::TempDir) -> (Arc<CacheShellHandle>, Arc<H>) {
        let sp = dir.path().join("s.sqlite").to_string_lossy().into_owned();
        let sh = CacheShellHandle::new(sp, default_cache_shell_config()).expect("sh");
        let h = H::open_with_shell_cache("e1".into(), Arc::clone(&sh)).expect("open");
        (sh, h)
    }
    fn held(h: &H) -> Vec<(String, String)> {
        let rows = h.list_note_outbox(None).expect("list");
        rows.into_iter().map(|e| (e.path, e.body)).collect()
    }
    #[test]
    fn note_outbox_spellings_on_disk_move_to_one_key_without_losing_text() {
        let row = |p: &str, b: &str, t: u64| {
            serde_json::json!({"environmentId": "e1", "path": p, "body": b, "localUpdatedAt": t, "state": "pending"})
                .to_string()
        };
        let pair = |p: &str, b: &str| (p.to_owned(), b.to_owned());
        let (nfc, nfd) = ("caf\u{e9}.md", "cafe\u{301}.md");
        let dir = tempfile::tempdir().expect("td");
        let (sh, _) = open(&dir);
        seed(&sh, "e1", nfc, &row(nfc, "old", 1), 1);
        seed(&sh, "e1", nfd, &row(nfd, "new", 2), 2);
        seed(
            &sh,
            "e1",
            "re\u{301}.md",
            &row("re\u{301}.md", "moved", 3),
            3,
        );
        sh.shutdown();
        // Two drafts of one note stay two rows. A lone one moves to the canonical key.
        let (sh, h) = open(&dir);
        enq(&h, "e1", nfd, "newer", 4).expect("edit the other draft");
        let moved = pair("r\u{e9}.md", "moved");
        assert_eq!(
            held(&h),
            [pair(nfc, "old"), moved.clone(), pair(nfd, "newer")]
        );
        assert!(h.remove_note_outbox("e1".into(), nfc.into()).expect("rm"));
        sh.shutdown();
        // The other draft takes the canonical key once it is free. Removed by either spelling, it stays gone.
        let (sh, h) = open(&dir);
        assert_eq!(held(&h), [moved.clone(), pair(nfc, "newer")]);
        assert!(h.remove_note_outbox("e1".into(), nfd.into()).expect("rm"));
        sh.shutdown();
        assert_eq!(held(&open(&dir).1), [moved]);
    }
    #[test]
    fn note_outbox_clear_in_flight_and_host_removal() {
        let s = str::to_owned;
        let dir = tempfile::tempdir().expect("td");
        let (sh, h) = open(&dir);
        for (e, p) in [("e1", "a.md"), ("e1", "b.md"), ("e2", "a.md")] {
            enq(&h, e, p, "x", 10).expect("enq");
            h.mark_note_outbox_in_flight(s(e), s(p)).expect("sent");
        }
        enq(&h, "e1", "a.md", "newer", 11).expect("edit");
        let clear = |sent| {
            h.clear_in_flight(s("e1"), s("a.md"), sent)
                .expect("clear")
                .expect("row")
        };
        assert!(clear(Some(9)).in_flight);
        let row = clear(Some(10));
        assert_eq!((row.in_flight, row.body.as_str()), (false, "newer"));
        // The failed request's late reply acknowledges nothing, and the edit can be sent again.
        let late = h
            .ack_note_outbox(s("e1"), s("a.md"), 10, s("rev"))
            .expect("ack");
        assert_eq!(late.expect("kept").base_revision, None);
        h.mark_note_outbox_in_flight(s("e1"), s("a.md"))
            .expect("again");
        assert_eq!(
            h.clear_in_flight(s("e1"), s("none.md"), None)
                .expect("none"),
            None
        );
        assert_eq!(h.clear_host_in_flight(s("e1")).expect("host"), 2);

        assert_eq!(h.clear_host_outbox(s("e1")).expect("clear host"), 2);
        assert!(enq(&h, "e1", "late.md", "x", 99).is_err());
        assert_eq!(h.get_revoked_env_tombstone(s("e1")).expect("none"), None);
        h.reinstate_environment(s("e1")).expect("added again");
        enq(&h, "e1", "c.md", "y", 12).expect("enq");
        sh.shutdown();
        // The store is closed: nothing is forgotten, and nothing more is sent.
        assert!(h.clear_host_outbox(s("e1")).is_err() && held(&h).len() == 2);
        assert!(h.mark_note_outbox_in_flight(s("e1"), s("c.md")).is_err());
        let left = held(&open(&dir).1);
        assert_eq!(left, [(s("a.md"), s("x")), (s("c.md"), s("y"))]);
    }
    #[test]
    fn note_hub_requests_and_replies_cross_the_boundary() {
        let h = H::new("e1".into());
        let spec = h.build_hub_note_request(r#"{"kind":"read","path":" a.md"}"#.into());
        let spec = spec.expect("request");
        assert_eq!(
            (spec.method.as_str(), spec.params_json.as_str()),
            ("notes.read", r#"{"path":"a.md"}"#)
        );
        assert!(
            h.build_hub_note_request(r#"{"kind":"read","path":"a/b/c.md"}"#.into())
                .is_err()
        );
        let reply = note_classify_write_reply("a.md".into(), r#"{"reason":"exists"}"#.into());
        assert_eq!(reply, Ok(FfiNoteWriteReply::Exists));
        assert_eq!(
            note_canonical_path("notes/a.md ".into()),
            Ok("notes/a.md".into())
        );
        assert_eq!(note_file_path("a.md".into(), "b.png".into()), None);
        assert_eq!(h.clear_host_catalog(), Ok(0));
    }
    #[test]
    fn durable_note_outbox_revocation_legacy_rn_and_clear_volatile() {
        let (s, e1, e2, e3, nm) = (str::to_owned, "e1", "e2", "e3", "n.md");
        let ls = |h: &H, e: Option<&str>| h.list_note_outbox(e.map(s)).expect("l");
        let ack = |h: &H, ts, rev: &str| h.ack_note_outbox(s(e1), s(nm), ts, s(rev)).expect("a");
        let flt = |h: &H| {
            h.mark_note_outbox_in_flight(s(e1), s(nm))
                .expect("f")
                .in_flight
        };
        let dir = tempfile::tempdir().expect("td");
        let sp = dir.path().join("s.sqlite").to_string_lossy().into_owned();
        let sh = CacheShellHandle::new(sp.clone(), default_cache_shell_config()).expect("sh");
        let leg = r#"{"environmentId":"e1","path":"rn/a.md","body":"rn","status":"idea","baseRevision":"aaaa","localUpdatedAt":500,"state":"pending","current":null,"inFlight":{"body":"rn","localUpdatedAt":500}}"#;
        seed(&sh, e1, "rn/a.md", leg, 500);
        {
            let h = H::open_with_shell_cache(s(e1), Arc::clone(&sh)).expect("o");
            let r = ls(&h, None);
            assert!((r.len(), r[0].path.as_str(), r[0].in_flight) == (1, "rn/a.md", false));
            enq(&h, e1, nm, "v1", 1_000).expect("e1");
            assert!(flt(&h));
            enq(&h, e2, "s.md", "wipe", 1_050).expect("e2");
            let t = h
                .revoke_environment(s(e2), FfiRevokedEnvReason::Ws4401, 2_000)
                .expect("rv");
            assert!((t.active, t.revoked_at_ms, t.generation) == (true, 2_000, 1));
            assert!(ls(&h, Some(e2)).is_empty() && enq(&h, e2, "b.md", "x", 2_100).is_err());
        }
        let ess = CacheWriteClass::Essential;
        sh.kv_clear_volatile(sh.generation(), ess).expect("cv");
        sh.shutdown();
        let h2 = H::open_persistent(s(e1), sp.clone()).expect("reopen");
        let r = ls(&h2, Some(e1));
        assert!((r.len(), r[1].path.as_str(), r[1].in_flight) == (2, nm, false));
        let rein = h2.reinstate_environment(s(e2)).expect("re").expect("t");
        assert!(!rein.active && rein.revoked_at_ms == 2_000);
        assert!(enq(&h2, e2, "o.md", "x", 2_000).is_err());
        enq(&h2, e2, "new.md", "ok", 2_001).expect("post");
        let big = "x".repeat(MAX_CONFLICT_REMOTE_JSON_BYTES + 1);
        assert!(h2.mark_note_outbox_conflict(s(e1), s(nm), big).is_err());
        let c = h2
            .mark_note_outbox_conflict(s(e1), s(nm), s("{}"))
            .expect("c");
        assert!(
            c.state == FfiNoteOutboxState::Conflict
                && ack(&h2, c.local_updated_at_ms, "r0").is_some()
        );
        let res = h2
            .resolve_note_outbox_conflict(s(e1), s(nm), true, Some(s("bbbb")))
            .expect("r")
            .expect("e");
        let ts = res.local_updated_at_ms;
        assert!(
            flt(&h2)
                && ack(&h2, ts - 1, "r0").expect("k").in_flight
                && ack(&h2, ts, "cccc").is_none()
        );
        enq(&h2, e3, "p.md", "pre", 500).expect("e3");
        h2.revoke_environment(s(e3), FfiRevokedEnvReason::EnvironmentRemoved, 600)
            .expect("r3");
        drop(h2);
        #[cfg(unix)]
        {
            let ln = dir.path().join("link.sqlite");
            std::os::unix::fs::symlink(dir.path().join("s.sqlite"), &ln).expect("ln");
            assert!(H::open_persistent(s(e1), ln.to_string_lossy().into_owned()).is_err());
            assert!(H::open_persistent(s(e1), format!("{}/.", dir.path().display())).is_err());
        }
        let sh3 = CacheShellHandle::new(sp, default_cache_shell_config()).expect("sh3");
        let stale = r#"{"environmentId":"e3","path":"p.md","body":"stale","localUpdatedAt":500,"state":"pending","current":null,"inFlight":null}"#;
        seed(&sh3, e3, "p.md", stale, 500);
        let h3 = H::open_with_shell_cache(s(e1), Arc::clone(&sh3)).expect("o3");
        assert!(ls(&h3, Some(e3)).is_empty() && ls(&h3, Some(e1)).len() == 1);
        sh3.shutdown();
        assert!(enq(&h3, e1, "fail.md", "x", 9_000).is_err() && ls(&h3, Some(e1)).len() == 1);
    }
}
