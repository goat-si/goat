//! `CommittedScopeVersions`: what each memory scope held after the last snapshot was committed, so the
//! same snapshot received again changes nothing on disk.
//!
//! The store ignores a page it already has, but it writes every received conflict copy again and
//! rebuilds the whole full-text index after each snapshot. Here a file is left out of a snapshot when
//! its scope was committed with the same content received, the file on disk is still what that commit
//! left, and the store's own records agree ([is_settled]). The index is rebuilt only when a file
//! changed. A snapshot that leaves nothing to do does not reach the store.
//!
//! **Crash safety.** The file is replaced atomically and only ever saves work. It is written before
//! the store is called (an index rebuild is owed) and after it returned (the new versions). A crash
//! in between, a file that cannot be read and a `scope_version` that does not fit its entries all mean
//! that the snapshot is applied in full. The sync database can lose its last writes in a power loss
//! while this file keeps them, which is why the database is asked too.
//!
//! All of it runs under the store lock. Paths are kept as hashes: a forgotten page leaves no name.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use goat2_contracts::{MemoryFileKind, MemoryHlc, MemorySnapshotFile, MemoryVersionVector};
use goat2_memory::episodic::{EpisodicRecord, is_pruned_stub, parse_markdown_shard};
use goat2_memory::forget::{ForgetTombstone, read_tombstones};
use goat2_memory::hlc::compare_hlc_origin;
use goat2_memory::io::{safe_read_to_string, sha256_hex};
use goat2_memory::lww::conflict_path_for;
use goat2_memory::parts::parse_member_path;
use goat2_memory::paths::{classify_path, resolve_no_symlinks};
use goat2_memory::{ApplySnapshotOutcome, MemoryError, MemoryStore};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::atomic_write_service_file;

/// The committed versions, beside the sync database (neither synced nor watched).
pub(super) const REL_PATH: &str = ".sync/committed_scope_versions.json";
const SYNC_DB_REL_PATH: &str = ".sync/sync.sqlite";
const FORMAT: u32 = 1;
/// Files kept in all scopes. A store past it applies the rest of each snapshot in full.
const MAX_FILES: usize = 8_192;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommittedScopeVersions {
    format: u32,
    /// A snapshot wrote files and its last chunk has not rebuilt the index yet.
    #[serde(default)]
    rebuild_owed: bool,
    /// Files the unfinished snapshot changed.
    #[serde(default)]
    changed_files: u32,
    /// By the hash of the scope's name.
    #[serde(default)]
    scopes: BTreeMap<String, CommittedScope>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommittedScope {
    /// The hash over `files`.
    scope_version: String,
    /// By the hash of the file's path.
    files: BTreeMap<String, CommittedFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommittedFile {
    /// SHA-256 of the content received.
    received: String,
    /// SHA-256 of the file after the commit.
    on_disk: String,
}

impl CommittedScope {
    fn version(&self) -> String {
        let mut all = String::new();
        for (path, file) in &self.files {
            let _ = writeln!(all, "{path} {} {}", file.received, file.on_disk);
        }
        sha256_hex(all.as_bytes())
    }
}

impl CommittedScopeVersions {
    /// What was saved; empty when there is nothing usable.
    fn load(root: &Path) -> Self {
        let Ok(Some(raw)) = safe_read_to_string(root, Path::new(REL_PATH)) else {
            return Self::default();
        };
        let Ok(mut saved) = serde_json::from_str::<Self>(&raw) else {
            // An unfinished snapshot may be unknown now: its next last chunk rebuilds.
            return Self {
                rebuild_owed: true,
                ..Self::default()
            };
        };
        if saved.format != FORMAT {
            saved.scopes.clear();
        }
        saved
            .scopes
            .retain(|_, scope| scope.scope_version == scope.version());
        saved
    }

    fn save(&mut self, root: &Path) -> Result<(), MemoryError> {
        self.format = FORMAT;
        for scope in self.scopes.values_mut() {
            scope.scope_version = scope.version();
        }
        let path = resolve_no_symlinks(root, Path::new(REL_PATH))?;
        atomic_write_service_file(&path, &serde_json::to_vec(self)?)
    }

    fn committed(&self, scope: &str, path: &str) -> Option<&CommittedFile> {
        self.scopes.get(scope)?.files.get(path)
    }

    /// Records what each file of a chunk came to, or takes it out. [Self::save] computes the versions.
    fn record(&mut self, files: Vec<(String, String, Option<CommittedFile>)>) {
        let mut kept: usize = self.scopes.values().map(|s| s.files.len()).sum();
        for (scope, path, file) in files {
            let entry = self.scopes.entry(scope).or_default();
            kept -= usize::from(entry.files.remove(&path).is_some());
            if let Some(file) = file
                && kept < MAX_FILES
            {
                entry.files.insert(path, file);
                kept += 1;
            }
        }
        self.scopes.retain(|_, scope| !scope.files.is_empty());
    }
}

/// Drops the committed versions: a forget must leave no trace of what it removed, and changes files
/// behind their back.
pub(super) fn forget(root: &Path) {
    let mut saved = CommittedScopeVersions::load(root);
    if !saved.scopes.is_empty() {
        saved.scopes.clear();
        if let Err(why) = saved.save(root) {
            tracing::warn!(%why, "committed memory versions not cleared");
        }
    }
}

/// What applying one chunk did.
#[derive(Debug, Default)]
pub(super) struct Applied {
    pub(super) outcome: ApplySnapshotOutcome,
    /// After the last chunk: the files the whole snapshot changed.
    pub(super) changed_files: u32,
}

/// Applies a snapshot chunk, leaving out the files its scopes already hold.
pub(super) fn apply_snapshot_chunk(
    store: &mut MemoryStore,
    files: Vec<MemorySnapshotFile>,
    forgotten_lines: &[String],
    vector: &MemoryVersionVector,
    is_final: bool,
    now_ms: u64,
) -> Result<Applied, MemoryError> {
    let root = store.root().to_owned();
    let loaded = CommittedScopeVersions::load(&root);
    let mut saved = loaded.clone();
    let new_forget = holds_new_forget(&root, forgotten_lines)?;
    let database = SyncRecords::open(&root);
    // A new forget line can change any file, so nothing is left out of its chunk.
    let left = if new_forget {
        saved.scopes.clear();
        files
    } else {
        without_committed(&root, &database, &saved, files)?
    };
    let mut outcome = ApplySnapshotOutcome::default();
    if !left.is_empty() || new_forget {
        // Owed until the files are known to have changed nothing, or the rebuild is done.
        saved.rebuild_owed = true;
        // One, in case the store stops halfway: what it changed by then is not known later.
        saved.changed_files = loaded.changed_files.saturating_add(1);
        saved.save(&root)?;
        outcome = store.apply_snapshot_chunk(&left, forgotten_lines, vector, false, now_ms)?;
        let changed = outcome.written_paths.len() + outcome.removed_paths.len();
        saved.rebuild_owed = loaded.rebuild_owed || new_forget || changed > 0;
        saved.changed_files = loaded
            .changed_files
            .saturating_add(u32::try_from(changed).unwrap_or(u32::MAX));
        let mut files = Vec::with_capacity(left.len());
        for file in &left {
            let (scope, path) = keys_of(&file.path);
            files.push((scope, path, committed_file(&root, &database, file)?));
        }
        saved.record(files);
        saved.save(&root)?;
    }
    let mut changed_files = 0;
    if is_final {
        // The store commits the vector and rebuilds its index in this call.
        let vector_covered =
            !store.snapshot_needed()? && !store.version_vector()?.is_behind(vector);
        if saved.rebuild_owed || !vector_covered {
            // The vector is committed first, so the next snapshot could not tell from it that the
            // rebuild did not end.
            if !saved.rebuild_owed {
                saved.rebuild_owed = true;
                saved.save(&root)?;
            }
            store.apply_snapshot_chunk(&[], &[], vector, true, now_ms)?;
        }
        changed_files = std::mem::take(&mut saved.changed_files);
        if saved.rebuild_owed || changed_files > 0 {
            saved.rebuild_owed = false;
            saved.save(&root)?;
        }
    }
    Ok(Applied {
        outcome,
        changed_files,
    })
}

/// The files the store does not hold already.
fn without_committed(
    root: &Path,
    database: &SyncRecords,
    saved: &CommittedScopeVersions,
    files: Vec<MemorySnapshotFile>,
) -> Result<Vec<MemorySnapshotFile>, MemoryError> {
    let mut left = Vec::new();
    for file in files {
        let (scope, path) = keys_of(&file.path);
        let held = match saved.committed(&scope, &path) {
            Some(committed) if committed.received == sha256_hex(file.content.as_bytes()) => {
                committed_file(root, database, &file)?.as_ref() == Some(committed)
            }
            _ => false,
        };
        if !held {
            left.push(file);
        }
    }
    Ok(left)
}

/// The version of a received file whose content the store holds; None when it does not (it was
/// refused, scrubbed or replaced), so the next snapshot offers it again.
fn committed_file(
    root: &Path,
    database: &SyncRecords,
    file: &MemorySnapshotFile,
) -> Result<Option<CommittedFile>, MemoryError> {
    let Ok(info) = classify_path(&file.path) else {
        return Ok(None);
    };
    let Some(disk) = safe_read_to_string(root, Path::new(&info.path))? else {
        return Ok(None);
    };
    if !is_settled(root, database, file, &info.path, info.kind, &disk)? {
        return Ok(None);
    }
    Ok(Some(CommittedFile {
        received: sha256_hex(file.content.as_bytes()),
        on_disk: sha256_hex(disk.as_bytes()),
    }))
}

/// Whether applying `file` again would change nothing.
fn is_settled(
    root: &Path,
    database: &SyncRecords,
    file: &MemorySnapshotFile,
    path: &str,
    kind: MemoryFileKind,
    disk: &str,
) -> Result<bool, MemoryError> {
    // Neither carries a stamp of its own (a snapshot gives them the time it was built), so only
    // the content counts.
    if kind == MemoryFileKind::Conflict {
        return Ok(disk == file.content);
    }
    if kind == MemoryFileKind::Episodic && !is_pruned_stub(&file.content) {
        let held = record_ids(disk);
        return Ok(record_ids(&file.content).is_subset(&held));
    }
    let Some(record) = database.record(path) else {
        return Ok(false);
    };
    let order = compare_hlc_origin(&file.hlc, &file.origin, &record.hlc, &record.origin);
    if order == Ordering::Greater || record.deleted {
        return Ok(false);
    }
    if disk == file.content {
        return Ok(record.content_sha256 == sha256_hex(file.content.as_bytes()));
    }
    // Another version won here: the received one is kept as a conflict copy.
    let copy = conflict_path_for(path, &file.hlc, &file.origin);
    Ok(record.content_sha256 == sha256_hex(disk.as_bytes())
        && safe_read_to_string(root, Path::new(&copy))?.as_deref() == Some(&*file.content))
}

fn record_ids(shard: &str) -> BTreeSet<(String, String)> {
    let lines = shard
        .lines()
        .filter_map(|line| serde_json::from_str::<EpisodicRecord>(line.trim()).ok());
    parse_markdown_shard(shard, "", "")
        .into_iter()
        .chain(lines)
        .map(|record| (record.device_id, record.id))
        .collect()
}

/// The hashed names of a file's scope and path. A scope is what is edited as one: the rules pages,
/// a page with its parts, a bot, a thread, the episodic log, the conflict copies.
fn keys_of(path: &str) -> (String, String) {
    let parts: Vec<&str> = path.split('/').collect();
    let scope = match (parse_member_path(path), parts.as_slice()) {
        (Some(member), _) => format!("{}/{}", member.dir, member.stem),
        (None, [_]) => "rules".to_owned(),
        (None, [dir @ ("episodic" | "conflicts"), ..]) => (*dir).to_owned(),
        (None, [dir, name, ..]) => {
            format!("{dir}/{}", name.strip_suffix(".md").unwrap_or(name))
        }
        (None, []) => String::new(),
    };
    (sha256_hex(scope.as_bytes()), sha256_hex(path.as_bytes()))
}

fn holds_new_forget(root: &Path, lines: &[String]) -> Result<bool, MemoryError> {
    if lines.is_empty() {
        return Ok(false);
    }
    let known: BTreeSet<String> = read_tombstones(root)?
        .into_iter()
        .map(|t| t.tombstone_id)
        .collect();
    Ok(lines
        .iter()
        .filter_map(|line| serde_json::from_str::<ForgetTombstone>(line.trim()).ok())
        .any(|t| !known.contains(&t.tombstone_id)))
}

struct SyncRecord {
    hlc: MemoryHlc,
    origin: String,
    content_sha256: String,
    deleted: bool,
}

/// Reads the store's last-write-wins records. Without them no ordinary page counts as committed.
struct SyncRecords(Option<Connection>);

impl SyncRecords {
    fn open(root: &Path) -> Self {
        let path = resolve_no_symlinks(root, Path::new(SYNC_DB_REL_PATH));
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        Self(
            path.ok()
                .and_then(|path| Connection::open_with_flags(path, flags).ok()),
        )
    }

    fn record(&self, path: &str) -> Option<SyncRecord> {
        self.0
            .as_ref()?
            .prepare_cached(
                "SELECT hlc_ms, hlc_c, origin, content_sha256, deleted
                 FROM sync_lww WHERE path = ?1",
            )
            .and_then(|mut stmt| {
                stmt.query_row([path], |r| {
                    Ok(SyncRecord {
                        hlc: MemoryHlc {
                            ms: r.get::<_, i64>(0)? as u64,
                            c: r.get::<_, i64>(1)? as u32,
                        },
                        origin: r.get(2)?,
                        content_sha256: r.get(3)?,
                        deleted: r.get::<_, i64>(4)? != 0,
                    })
                })
                .optional()
            })
            .ok()
            .flatten()
    }
}
