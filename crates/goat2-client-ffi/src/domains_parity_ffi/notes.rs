//! Thin UniFFI handle for `goat2_client_core::domains::notes::NotesStore`, backed by durable
//! `note_outbox` persistence and `revoked_envs` tombstones in `shell-store.sqlite`.

use std::collections::BTreeMap;
use std::path::{Component, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_client_core::domains::notes::{
    MAX_NOTE_BODY_BYTES, MAX_NOTE_TITLE_CHARS, NoteConflict, NoteConflictOutcome,
    NoteConflictResolution, NoteDraft, NoteFilter, NoteItemKind, NoteRecord, NotesChange,
    NotesChangeBatch, NotesStore,
};
use serde::{Deserialize, Deserializer, Serialize};

use super::wake::{FfiParityDomain, FfiParityStoreError, ParityChangeListener, ParityStoreCell};
use crate::cache::{CacheReadClass, CacheWriteClass};
use crate::cache_shell_ffi::{
    CacheShellHandle,
    types::{CacheShellError, FfiKvDurability, FfiKvWrite, default_cache_shell_config},
};
use crate::rpc_ffi::FfiRpcRequestSpec;

/// Durable KV namespace in `shell-store.sqlite` for queued offline note edits.
pub const NOTE_OUTBOX_KV_NAMESPACE: &str = "note_outbox";
/// Durable KV namespace in `shell-store.sqlite` for environment revocation tombstones.
pub const REVOKED_ENVS_KV_NAMESPACE: &str = "revoked_envs";
const MAX_NOTE_OUTBOX_ENTRIES: usize = 512;
const MAX_NOTE_OUTBOX_TOTAL_BYTES: usize = 6 * 1024 * 1024;
const MAX_CONFLICT_REMOTE_JSON_BYTES: usize = 512 * 1024;
const MAX_REVOKED_ENVS: usize = 512;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum FfiNoteOutboxState {
    Pending,
    Conflict,
}

fn de_in_flight<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Bool(b) => b,
        serde_json::Value::Object(_) => true,
        _ => false,
    })
}

/// Durable queued offline note edit persisted in `note_outbox` (native & legacy RN compatible).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct FfiNoteOutboxEntry {
    pub environment_id: String,
    pub path: String,
    #[serde(default)]
    pub title: Option<String>,
    pub body: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub base_revision: Option<String>,
    #[serde(alias = "localUpdatedAt")]
    pub local_updated_at_ms: u64,
    pub state: FfiNoteOutboxState,
    #[serde(default)]
    pub conflict_remote_json: Option<String>,
    #[serde(default, deserialize_with = "de_in_flight")]
    pub in_flight: bool,
}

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

/// Reason an environment's offline data was revoked or wiped (Part 9 P9-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
pub enum FfiRevokedEnvReason {
    #[serde(rename = "ws-4401")]
    Ws4401,
    #[serde(rename = "room-revoked")]
    RoomRevoked,
    #[serde(rename = "sealed-key-lost")]
    SealedKeyLost,
    #[serde(rename = "environment-removed")]
    EnvironmentRemoved,
}

/// Durable revocation tombstone persisted in `revoked_envs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct FfiRevokedEnvTombstone {
    pub environment_id: String,
    pub reason: FfiRevokedEnvReason,
    #[serde(alias = "atMs")]
    pub revoked_at_ms: u64,
    pub active: bool,
    pub generation: u64,
}

type Res<T> = Result<T, FfiParityStoreError>;
type ObRow = (FfiNoteOutboxEntry, Option<u64>);
use FfiParityStoreError as E;
macro_rules! errs {
    ($($f:ident => $v:ident),+ $(,)?) => {
        $(fn $f(m: impl std::fmt::Display) -> E { E::$v { reason: m.to_string() } })+
    };
}
errs!(inv => InvalidInput, int => Internal, cap => CapacityExceeded, conf => Conflict, perm => PermissionDenied);
fn check_id(f: &str, v: &str) -> Res<()> {
    if v.trim().is_empty() || v.contains('\0') {
        return Err(inv(format!("{f} must be non-empty without NUL")));
    }
    Ok(())
}
fn check_pair(e: &str, p: &str) -> Res<()> {
    check_id("environment_id", e)?;
    check_id("path", p)
}
fn kv_key(e: &str, p: &str) -> Res<String> {
    serde_json::to_string(&[e, p]).map_err(inv)
}
fn map_sh(err: CacheShellError) -> E {
    match err {
        CacheShellError::InvalidInput { reason } => E::InvalidInput { reason },
        other => int(format!("shell-store persistence failed: {other}")),
    }
}
fn check_db_path(raw: &str) -> Res<()> {
    check_id("store_path", raw)?;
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
fn decode_outbox(raw: &str) -> Res<(FfiNoteOutboxEntry, bool)> {
    let val: serde_json::Value = serde_json::from_str(raw).map_err(inv)?;
    let cur = val
        .get("current")
        .filter(|v| !v.is_null())
        .map(ToString::to_string);
    let mut e: FfiNoteOutboxEntry = serde_json::from_value(val).map_err(inv)?;
    e.conflict_remote_json = e.conflict_remote_json.or(cur);
    let was_if = std::mem::replace(&mut e.in_flight, false);
    Ok((e, was_if))
}

#[derive(Default)]
struct NotesOutboxState {
    /// `(entry, serialized_kv_bytes, in_flight_sent_ts)`.
    entries: BTreeMap<(String, String), (FfiNoteOutboxEntry, usize, Option<u64>)>,
    total_bytes: usize,
    revoked: BTreeMap<String, FfiRevokedEnvTombstone>,
    shell: Option<Arc<CacheShellHandle>>,
}

impl NotesOutboxState {
    fn open_shell(sh: Arc<CacheShellHandle>) -> Res<Self> {
        let (g, rc, lim) = (
            sh.generation(),
            CacheReadClass::Required,
            Some(SHELL_KV_SCAN_LIMIT),
        );
        let scan = |ns: &str| {
            sh.kv_prefix_scan(g, rc, ns.into(), String::new(), lim, 0)
                .map_err(map_sh)
        };
        let (r_rows, o_rows) = (
            scan(REVOKED_ENVS_KV_NAMESPACE)?,
            scan(NOTE_OUTBOX_KV_NAMESPACE)?,
        );
        let mut st = Self {
            shell: Some(sh),
            ..Self::default()
        };
        for r in r_rows {
            let t: FfiRevokedEnvTombstone = serde_json::from_str(&r.value).map_err(inv)?;
            check_id("environment_id", &t.environment_id)?;
            st.revoked.insert(t.environment_id.clone(), t);
        }
        let (mut rec, mut stale) = (Vec::new(), Vec::new());
        for r in o_rows {
            let (e, was_if) = decode_outbox(&r.value)?;
            check_pair(&e.environment_id, &e.path)?;
            if st.is_blocked(&e.environment_id, e.local_updated_at_ms) {
                stale.push(r.key);
                continue;
            }
            let key = (e.environment_id.clone(), e.path.clone());
            let sz = r.key.len().saturating_add(r.value.len());
            if was_if {
                rec.push((key.clone(), e.clone()));
            }
            st.put_mem(key, e, sz, None);
        }
        if let Some(ref sh) = st.shell {
            let (g, wc) = (sh.generation(), CacheWriteClass::Essential);
            for k in stale {
                let _ = sh.kv_delete(g, wc, NOTE_OUTBOX_KV_NAMESPACE.into(), k);
            }
        }
        for (key, e) in rec {
            if let Ok(sz) = st.persist(&e, &key, false) {
                st.put_mem(key, e, sz, None);
            }
        }
        Ok(st)
    }
    fn is_revoked(&self, env: &str) -> bool {
        self.revoked.get(env).is_some_and(|t| t.active)
    }
    fn is_blocked(&self, env: &str, ts_ms: u64) -> bool {
        self.revoked
            .get(env)
            .is_some_and(|t| t.active || ts_ms <= t.revoked_at_ms)
    }
    fn put_mem(&mut self, k: (String, String), e: FfiNoteOutboxEntry, sz: usize, ft: Option<u64>) {
        let old = self.entries.insert(k, (e, sz, ft)).map_or(0, |v| v.1);
        self.total_bytes = self.total_bytes.saturating_sub(old).saturating_add(sz);
    }
    fn del_mem(&mut self, k: &(String, String)) {
        if let Some((_, old, _)) = self.entries.remove(k) {
            self.total_bytes = self.total_bytes.saturating_sub(old);
        }
    }
    fn kv_put(&self, ns: &str, key: String, value: String, ts: u64) -> Res<()> {
        let Some(ref sh) = self.shell else {
            return Ok(());
        };
        let w = FfiKvWrite {
            namespace: ns.into(),
            key,
            value,
            durability: FfiKvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: i64::try_from(ts).unwrap_or(i64::MAX),
        };
        sh.kv_set(sh.generation(), CacheWriteClass::Essential, w)
            .map_err(map_sh)
    }
    fn persist(&self, e: &FfiNoteOutboxEntry, k: &(String, String), chk: bool) -> Res<usize> {
        let (kk, v) = (
            kv_key(&e.environment_id, &e.path)?,
            serde_json::to_string(e).map_err(int)?,
        );
        let sz = kk.len().saturating_add(v.len());
        let next = self
            .total_bytes
            .saturating_sub(self.entries.get(k).map_or(0, |r| r.1));
        if chk && next.saturating_add(sz) > MAX_NOTE_OUTBOX_TOTAL_BYTES {
            return Err(cap("note_outbox byte budget exceeded"));
        }
        self.kv_put(NOTE_OUTBOX_KV_NAMESPACE, kk, v, e.local_updated_at_ms)?;
        Ok(sz)
    }
    fn del_entry(&self, env: &str, path: &str) -> Res<()> {
        let Some(ref sh) = self.shell else {
            return Ok(());
        };
        let (ns, k) = (NOTE_OUTBOX_KV_NAMESPACE.into(), kv_key(env, path)?);
        sh.kv_delete(sh.generation(), CacheWriteClass::Essential, ns, k)
            .map_err(map_sh)?;
        Ok(())
    }
    fn put_tombstone(&self, t: &FfiRevokedEnvTombstone) -> Res<()> {
        let (ns, k, v) = (
            REVOKED_ENVS_KV_NAMESPACE,
            t.environment_id.clone(),
            serde_json::to_string(t).map_err(int)?,
        );
        self.kv_put(ns, k, v, t.revoked_at_ms)
    }
    fn mutate_entry(
        &mut self,
        env: &str,
        path: &str,
        f: impl FnOnce(FfiNoteOutboxEntry, Option<u64>) -> Res<Option<ObRow>>,
    ) -> Res<Option<FfiNoteOutboxEntry>> {
        let key = (env.to_owned(), path.to_owned());
        let (prev, _, ft) = self.entries.get(&key).cloned().ok_or_else(|| E::NotFound {
            reason: format!("note_outbox `{env}:{path}` not found"),
        })?;
        match f(prev, ft)? {
            Some((next, next_ft)) => {
                let sz = self.persist(&next, &key, true)?;
                self.put_mem(key, next.clone(), sz, next_ft);
                Ok(Some(next))
            }
            None => {
                self.del_entry(env, path)?;
                self.del_mem(&key);
                Ok(None)
            }
        }
    }
    fn enqueue(&mut self, w: FfiNoteOutboxWrite) -> Res<FfiNoteOutboxEntry> {
        check_pair(&w.environment_id, &w.path)?;
        if w.title
            .as_ref()
            .is_some_and(|t| t.chars().count() > MAX_NOTE_TITLE_CHARS)
        {
            return Err(inv("note title exceeds max length"));
        }
        if w.body.len() > MAX_NOTE_BODY_BYTES {
            return Err(cap("note body too large"));
        }
        if w.status
            .as_deref()
            .is_some_and(|s| !matches!(s, "idea" | "doing" | "done"))
        {
            return Err(inv("invalid note status"));
        }
        if self.is_blocked(&w.environment_id, w.now_ms) {
            return Err(perm(format!("environment `{}` revoked", w.environment_id)));
        }
        let key = (w.environment_id.clone(), w.path.clone());
        let prev = self.entries.get(&key);
        if prev.is_none() && self.entries.len() >= MAX_NOTE_OUTBOX_ENTRIES {
            return Err(cap("note_outbox full"));
        }
        let (p, ft) = (prev.map(|r| &r.0), prev.and_then(|r| r.2));
        let next = FfiNoteOutboxEntry {
            environment_id: w.environment_id,
            path: w.path,
            title: w.title.or_else(|| p.and_then(|x| x.title.clone())),
            body: w.body,
            status: w.status.or_else(|| p.and_then(|x| x.status.clone())),
            tags: w.tags,
            base_revision: p.map_or(w.base_revision, |x| x.base_revision.clone()),
            local_updated_at_ms: p.map_or(w.now_ms, |x| {
                w.now_ms.max(x.local_updated_at_ms.saturating_add(1))
            }),
            state: p.map_or(FfiNoteOutboxState::Pending, |x| x.state),
            conflict_remote_json: p.and_then(|x| x.conflict_remote_json.clone()),
            in_flight: p.is_some_and(|x| x.in_flight),
        };
        let sz = self.persist(&next, &key, true)?;
        self.put_mem(key, next.clone(), sz, ft);
        Ok(next)
    }
    fn revoke(
        &mut self,
        env: String,
        reason: FfiRevokedEnvReason,
        now_ms: u64,
    ) -> Res<FfiRevokedEnvTombstone> {
        check_id("environment_id", &env)?;
        let prev = self.revoked.get(&env);
        if prev.is_none() && self.revoked.len() >= MAX_REVOKED_ENVS {
            return Err(cap("revoked_envs full"));
        }
        let is_act = matches!(
            reason,
            FfiRevokedEnvReason::Ws4401 | FfiRevokedEnvReason::RoomRevoked
        );
        let t = FfiRevokedEnvTombstone {
            environment_id: env.clone(),
            reason,
            revoked_at_ms: prev.map_or(now_ms, |p| p.revoked_at_ms.max(now_ms)),
            active: is_act || prev.is_some_and(|p| p.active),
            generation: prev.map_or(1, |p| p.generation.saturating_add(1)),
        };
        // Persist tombstone FIRST (P9-2), then commit memory immediately before deleting entries.
        self.put_tombstone(&t)?;
        self.revoked.insert(env.clone(), t.clone());
        let keys: Vec<_> = self
            .entries
            .keys()
            .filter(|(e, _)| e == &env)
            .cloned()
            .collect();
        for k in &keys {
            self.del_mem(k);
        }
        for (_, path) in keys {
            self.del_entry(&env, &path)?;
        }
        Ok(t)
    }
}

/// Thread-safe UniFFI facade over [`NotesStore`] with durable `note_outbox` and `revoked_envs`.
#[derive(uniffi::Object)]
pub struct NotesStoreHandle {
    cell: ParityStoreCell<NotesStore>,
    outbox: Mutex<NotesOutboxState>,
}

impl NotesStoreHandle {
    fn build(environment_id: String, outbox: NotesOutboxState) -> Arc<Self> {
        Arc::new(Self {
            cell: ParityStoreCell::new(FfiParityDomain::Notes, NotesStore::new(environment_id)),
            outbox: Mutex::new(outbox),
        })
    }
    fn lock_outbox(&self) -> Res<MutexGuard<'_, NotesOutboxState>> {
        self.outbox.lock().map_err(|_| E::Poisoned)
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
        Self::build(environment_id, NotesOutboxState::default())
    }
    /// Construct a `NotesStoreHandle` backed by a standalone `shell-store.sqlite` at `store_path`.
    /// Mobile/iOS callers MUST prefer [`Self::open_with_shell_cache`] for `0xdead10cc` quiescing.
    #[uniffi::constructor]
    pub fn open_persistent(
        environment_id: String,
        store_path: String,
    ) -> Result<Arc<Self>, FfiParityStoreError> {
        check_db_path(&store_path)?;
        let sh = CacheShellHandle::new(store_path, default_cache_shell_config()).map_err(map_sh)?;
        Self::open_with_shell_cache(environment_id, sh)
    }
    /// Construct a `NotesStoreHandle` sharing an existing `0xdead10cc`-safe [`CacheShellHandle`].
    #[uniffi::constructor]
    pub fn open_with_shell_cache(
        environment_id: String,
        shell_cache: Arc<CacheShellHandle>,
    ) -> Result<Arc<Self>, FfiParityStoreError> {
        Ok(Self::build(
            environment_id,
            NotesOutboxState::open_shell(shell_cache)?,
        ))
    }
    pub fn persistence_path(&self) -> Result<Option<String>, FfiParityStoreError> {
        Ok(self.lock_outbox()?.shell.as_ref().map(|s| s.path()))
    }
    /// Enqueue or update an offline note edit in the durable `note_outbox` namespace.
    pub fn enqueue_note_outbox(
        &self,
        write: FfiNoteOutboxWrite,
    ) -> Result<FfiNoteOutboxEntry, FfiParityStoreError> {
        self.lock_outbox()?.enqueue(write)
    }
    pub fn list_note_outbox(
        &self,
        environment_id: Option<String>,
    ) -> Result<Vec<FfiNoteOutboxEntry>, FfiParityStoreError> {
        let g = self.lock_outbox()?;
        let env = environment_id.as_deref();
        let mut out: Vec<_> = g
            .entries
            .values()
            .map(|r| &r.0)
            .filter(|e| env.is_none_or(|x| e.environment_id == x))
            .cloned()
            .collect();
        out.sort_by_key(|e| {
            (
                e.local_updated_at_ms,
                e.environment_id.clone(),
                e.path.clone(),
            )
        });
        Ok(out)
    }
    pub fn mark_note_outbox_in_flight(
        &self,
        environment_id: String,
        path: String,
    ) -> Result<FfiNoteOutboxEntry, FfiParityStoreError> {
        check_pair(&environment_id, &path)?;
        let mut g = self.lock_outbox()?;
        if g.is_revoked(&environment_id) {
            return Err(perm("environment revoked"));
        }
        g.mutate_entry(&environment_id, &path, |mut e, _| {
            if e.state == FfiNoteOutboxState::Conflict || e.in_flight {
                return Err(conf("already in-flight or conflicted"));
            }
            e.in_flight = true;
            let ts = e.local_updated_at_ms;
            Ok(Some((e, Some(ts))))
        })?
        .ok_or_else(|| int("missing entry"))
    }
    pub fn ack_note_outbox(
        &self,
        environment_id: String,
        path: String,
        sent_updated_at_ms: u64,
        new_revision: String,
    ) -> Result<Option<FfiNoteOutboxEntry>, FfiParityStoreError> {
        check_pair(&environment_id, &path)?;
        check_id("new_revision", &new_revision)?;
        let key = (environment_id.clone(), path.clone());
        let mut g = self.lock_outbox()?;
        let Some((cur, _, ft)) = g.entries.get(&key) else {
            return Ok(None);
        };
        if cur.state != FfiNoteOutboxState::Pending
            || !cur.in_flight
            || *ft != Some(sent_updated_at_ms)
            || cur.local_updated_at_ms < sent_updated_at_ms
        {
            return Ok(Some(cur.clone()));
        }
        g.mutate_entry(&environment_id, &path, |mut e, _| {
            if e.local_updated_at_ms == sent_updated_at_ms {
                return Ok(None);
            }
            e.base_revision = Some(new_revision);
            e.in_flight = false;
            Ok(Some((e, None)))
        })
    }
    pub fn mark_note_outbox_conflict(
        &self,
        environment_id: String,
        path: String,
        remote_note_json: String,
    ) -> Result<FfiNoteOutboxEntry, FfiParityStoreError> {
        check_pair(&environment_id, &path)?;
        if remote_note_json.len() > MAX_CONFLICT_REMOTE_JSON_BYTES {
            return Err(cap("conflict remote json too large"));
        }
        self.lock_outbox()?
            .mutate_entry(&environment_id, &path, |mut e, _| {
                e.state = FfiNoteOutboxState::Conflict;
                e.in_flight = false;
                e.conflict_remote_json = Some(remote_note_json);
                Ok(Some((e, None)))
            })?
            .ok_or_else(|| int("missing entry"))
    }
    pub fn resolve_note_outbox_conflict(
        &self,
        environment_id: String,
        path: String,
        keep_mine: bool,
        new_base_revision: Option<String>,
    ) -> Result<Option<FfiNoteOutboxEntry>, FfiParityStoreError> {
        check_pair(&environment_id, &path)?;
        self.lock_outbox()?
            .mutate_entry(&environment_id, &path, |mut e, _| {
                if e.state != FfiNoteOutboxState::Conflict {
                    return Err(conf("entry not in conflict"));
                }
                if !keep_mine {
                    return Ok(None);
                }
                e.base_revision = new_base_revision;
                e.state = FfiNoteOutboxState::Pending;
                e.conflict_remote_json = None;
                e.in_flight = false;
                Ok(Some((e, None)))
            })
    }
    pub fn remove_note_outbox(
        &self,
        environment_id: String,
        path: String,
    ) -> Result<bool, FfiParityStoreError> {
        check_pair(&environment_id, &path)?;
        let mut g = self.lock_outbox()?;
        if !g
            .entries
            .contains_key(&(environment_id.clone(), path.clone()))
        {
            return Ok(false);
        }
        g.mutate_entry(&environment_id, &path, |_, _| Ok(None))?;
        Ok(true)
    }
    /// Persist a durable revocation tombstone and wipe all queued `note_outbox` entries for `environment_id`.
    pub fn revoke_environment(
        &self,
        environment_id: String,
        reason: FfiRevokedEnvReason,
        now_ms: u64,
    ) -> Result<FfiRevokedEnvTombstone, FfiParityStoreError> {
        self.lock_outbox()?.revoke(environment_id, reason, now_ms)
    }
    /// Lift an active revocation block after re-pairing while keeping the durable `revoked_at_ms` floor.
    pub fn reinstate_environment(
        &self,
        environment_id: String,
    ) -> Result<Option<FfiRevokedEnvTombstone>, FfiParityStoreError> {
        check_id("environment_id", &environment_id)?;
        let mut g = self.lock_outbox()?;
        let Some(mut u) = g.revoked.get(&environment_id).cloned() else {
            return Ok(None);
        };
        if !u.active {
            return Ok(Some(u));
        }
        u.active = false;
        g.put_tombstone(&u)?;
        g.revoked.insert(environment_id, u.clone());
        Ok(Some(u))
    }
    pub fn get_revoked_env_tombstone(
        &self,
        environment_id: String,
    ) -> Result<Option<FfiRevokedEnvTombstone>, FfiParityStoreError> {
        check_id("environment_id", &environment_id)?;
        Ok(self.lock_outbox()?.revoked.get(&environment_id).cloned())
    }
    pub fn is_environment_revoked(
        &self,
        environment_id: String,
    ) -> Result<bool, FfiParityStoreError> {
        check_id("environment_id", &environment_id)?;
        Ok(self.lock_outbox()?.is_revoked(&environment_id))
    }
    pub fn list_revoked_envs(&self) -> Result<Vec<FfiRevokedEnvTombstone>, FfiParityStoreError> {
        Ok(self.lock_outbox()?.revoked.values().cloned().collect())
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
    pub fn resolve_conflict(
        &self,
        note_id: String,
        strategy: FfiNoteConflictResolution,
        now_ms: u64,
    ) -> Result<FfiNoteConflictOutcome, FfiParityStoreError> {
        self.c_mut(|s| s.resolve_conflict(&note_id, strategy.into(), now_ms))
    }
    pub fn active_conflicts(&self) -> Result<Vec<FfiNoteConflict>, FfiParityStoreError> {
        self.cell
            .read(|s| s.active_conflicts().into_iter().map(Into::into).collect())
    }
    pub fn set_filter(&self, filter: FfiNoteFilter) -> Result<(), FfiParityStoreError> {
        self.cell.mutate(|s| s.set_filter(filter.into()), meta)
    }
    pub fn filtered_notes(&self) -> Result<Vec<FfiNoteRecord>, FfiParityStoreError> {
        self.cell
            .read(|s| s.filtered_notes().into_iter().map(Into::into).collect())
    }
    pub fn all_tags(&self) -> Result<Vec<String>, FfiParityStoreError> {
        self.cell.read(NotesStore::all_tags)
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

#[cfg(test)]
mod outbox_tests {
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
