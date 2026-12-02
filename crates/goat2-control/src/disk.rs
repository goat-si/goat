//! The control record on disk: `<data dir>/control/` (PRD home.md "저장").
//!
//! ```text
//! control/cluster.json                  cluster id, lineage, this node's id and machine
//! control/raft/vote                     current vote (atomic replace)
//! control/raft/committed                last committed log id (atomic replace)
//! control/raft/purged                   last purged log id (atomic replace)
//! control/raft/log/log.jsonl            one entry per line, appended with one fsync per batch
//! control/raft/snapshots/<index>-<term>.bin   zstd(meta JSON, newline, state JSON), newest 2 kept
//! ```
//!
//! The log is small (snapshots purge it), so entries are also kept in memory and reads never touch
//! the disk. Truncation and purging, both rare, rewrite the file whole and swap it in. Every file
//! operation runs on the blocking pool so an fsync never stalls the host's runtime.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::RangeBounds;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use openraft::entry::RaftEntry;
use openraft::storage::{IOFlushed, RaftLogStorage};
use openraft::type_config::alias::{LogIdOf, SnapshotMetaOf, VoteOf};
use openraft::{LogState, OptionalSend, RaftLogReader};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::state::{LineageId, MAX_SNAPSHOT_COMPRESSED_BYTES, MAX_SNAPSHOT_UNCOMPRESSED_BYTES};
use crate::types::{NodeId, TypeConfig};

type C = TypeConfig;
type Entry = <C as openraft::RaftTypeConfig>::Entry;

/// Snapshot files kept. The newest is loaded at start; a corrupt newest file refuses to open
/// (no silent fallback to older state), so the one before it is only for a person repairing it.
pub const SNAPSHOTS_KEPT: usize = 2;

fn invalid(e: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// Flushes file data and metadata to persistent storage.
///
/// On macOS, explicitly invokes `fcntl(F_FULLFSYNC)` in an `EINTR` retry loop so durable writes
/// always issue a full hardware flush barrier regardless of stdlib implementation details.
#[cfg(target_os = "macos")]
pub(crate) fn durable_sync(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let fd = file.as_raw_fd();
    loop {
        // SAFETY: `fd` is a valid open file descriptor borrowed from `file`, and `F_FULLFSYNC`
        // takes no extra arguments.
        let rc = unsafe { libc::fcntl(fd, libc::F_FULLFSYNC) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

/// Flushes file data and metadata to persistent storage on non-macOS platforms.
#[cfg(not(target_os = "macos"))]
pub(crate) fn durable_sync(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Flushes appended log data to persistent storage: explicit `F_FULLFSYNC` on macOS,
/// `sync_data()` on other platforms.
pub(crate) fn durable_sync_data(file: &File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        durable_sync(file)
    }
    #[cfg(not(target_os = "macos"))]
    {
        file.sync_data()
    }
}

/// Writes `bytes` to `path` so a crash leaves either the old file or the new one.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no parent folder"))?;
    let tmp = path.with_extension("tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(bytes)?;
    durable_sync(&f)?;
    rename_durable(&tmp, path)?;
    sync_dir(dir)
}

/// Unix: rename, then the caller syncs the folder.
#[cfg(not(windows))]
fn rename_durable(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// Windows: a plain rename has no durability barrier (std uses MOVEFILE_REPLACE_EXISTING alone);
/// MOVEFILE_WRITE_THROUGH returns only after the move is flushed to disk.
#[cfg(windows)]
fn rename_durable(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both are NUL-terminated UTF-16 paths that live across the call.
    let ok = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Creates `dir` and any missing ancestors, then syncs each newly created folder's parent,
/// top-down: a folder's entry lives in its parent, so the path a first write relies on survives a
/// power loss even when the data dir itself was just made (log.jsonl's own entry is synced by
/// DiskLogStore::open).
fn create_dirs_durably(dir: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut p = Some(dir);
    while let Some(d) = p {
        if d.exists() {
            break;
        }
        missing.push(d.to_owned());
        p = d.parent();
    }
    fs::create_dir_all(dir)?;
    for created in missing.iter().rev() {
        if let Some(parent) = created.parent().filter(|p| !p.as_os_str().is_empty()) {
            sync_dir(parent)?;
        }
    }
    Ok(())
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    // Windows cannot open a folder as a file; renames there are made durable by
    // rename_durable's write-through flag, and NTFS journals directory creation.
    if cfg!(windows) {
        Ok(())
    } else {
        let f = File::open(dir)?;
        durable_sync(&f)
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(invalid),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    write_atomic(path, &serde_json::to_vec(value).map_err(invalid)?)
}

/// `control/cluster.json`: which record this node belongs to. `lineage` grows when a person
/// starts a new Home on a broken record, so an old member can tell it is behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClusterInfo {
    pub v: u16,
    pub cluster_id: String,
    pub lineage: LineageId,
    pub node_id: NodeId,
    pub machine: String,
    /// Set by the host when its node reports a newer lineage (ControlNode::superseded): this
    /// record must not start again; the machine rejoins the newer one on an empty folder.
    #[serde(default)]
    pub superseded_by: Option<LineageId>,
}

/// The control folder and its fixed paths.
#[derive(Debug, Clone)]
pub struct ControlDir {
    root: PathBuf,
}

impl ControlDir {
    /// `<data dir>/control`, created if missing.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        let root = data_dir.join("control");
        let raft = root.join("raft");
        create_dirs_durably(&raft.join("log"))?;
        create_dirs_durably(&raft.join("snapshots"))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn cluster(&self) -> io::Result<Option<ClusterInfo>> {
        read_json(&self.root.join("cluster.json"))
    }

    pub fn save_cluster(&self, info: &ClusterInfo) -> io::Result<()> {
        write_json(&self.root.join("cluster.json"), info)
    }

    fn raft(&self, name: &str) -> PathBuf {
        self.root.join("raft").join(name)
    }

    pub(crate) fn snapshots(&self) -> PathBuf {
        self.raft("snapshots")
    }
}

/// The Raft log and vote on disk. Clones share one store.
///
/// Two locks: the in-memory copy (held only for short, IO-free sections, so a read never waits
/// behind an fsync) and the file (held by writers across their IO on the blocking pool). Writers
/// take the file lock first, so the copy changes only in the order the file does.
#[derive(Debug, Clone)]
pub struct DiskLogStore {
    mem: Arc<Mutex<Mem>>,
    disk: Arc<Mutex<Disk>>,
}

#[derive(Debug, Default)]
struct Mem {
    log: BTreeMap<u64, Entry>,
    last_purged: Option<LogIdOf<C>>,
    committed: Option<LogIdOf<C>>,
    vote: Option<VoteOf<C>>,
}

#[derive(Debug)]
struct Disk {
    dir: ControlDir,
    /// The append handle; None only inside a rewrite (Windows will not replace an open file).
    file: Option<File>,
}

fn poisoned() -> io::Error {
    io::Error::other("log store lock poisoned")
}

/// Reads log.jsonl framed by bytes: every newline-terminated record must parse (a bad one is
/// corruption and refuses to open); an unterminated tail is what a crash mid-append leaves and is
/// repaired (kept if it parses, dropped if not). Returns the entries and whether the file needs a
/// rewrite.
fn read_log(path: &Path) -> io::Result<(BTreeMap<u64, Entry>, bool)> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    let mut log = BTreeMap::new();
    let mut rest = &bytes[..];
    let mut repair = false;
    while !rest.is_empty() {
        match rest.iter().position(|&b| b == b'\n') {
            Some(end) => {
                let e: Entry = serde_json::from_slice(&rest[..end]).map_err(invalid)?;
                log.insert(e.index(), e);
                rest = &rest[end + 1..];
            }
            None => {
                if let Ok(e) = serde_json::from_slice::<Entry>(rest) {
                    log.insert(e.index(), e);
                }
                repair = true;
                break;
            }
        }
    }
    Ok((log, repair))
}

fn encode_lines<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for e in entries {
        serde_json::to_writer(&mut bytes, e).map_err(invalid)?;
        bytes.push(b'\n');
    }
    Ok(bytes)
}

impl DiskLogStore {
    /// Loads the log (see read_log for the crash rules) and finishes a purge that stopped after
    /// writing raft/purged but before rewriting the log.
    pub fn open(dir: &ControlDir) -> io::Result<Self> {
        let last_purged: Option<LogIdOf<C>> = read_json(&dir.raft("purged"))?;
        let log_dir = dir.raft("log");
        let path = log_dir.join("log.jsonl");
        let (mut log, mut rewrite) = read_log(&path)?;
        if let Some(p) = last_purged {
            let kept = log.split_off(&(p.index() + 1));
            rewrite |= !log.is_empty();
            log = kept;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        // The file's own directory entry must survive a power loss before the first append counts.
        sync_dir(&log_dir)?;
        let mem = Mem {
            log,
            last_purged,
            // save_committed writes Option<LogId>, so null is a valid content.
            committed: read_json::<Option<LogIdOf<C>>>(&dir.raft("committed"))?.flatten(),
            vote: read_json(&dir.raft("vote"))?,
        };
        let mut disk = Disk {
            dir: dir.clone(),
            file: Some(file),
        };
        if rewrite {
            disk.rewrite(&encode_lines(mem.log.values())?)?;
        }
        Ok(Self {
            mem: Arc::new(Mutex::new(mem)),
            disk: Arc::new(Mutex::new(disk)),
        })
    }

    fn with<R>(&self, f: impl FnOnce(&Mem) -> R) -> io::Result<R> {
        Ok(f(&*self.mem.lock().map_err(|_| poisoned())?))
    }

    /// Runs f on the blocking pool with the file lock held; f gets the in-memory copy's lock too.
    async fn blocking<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Disk, &Mutex<Mem>) -> io::Result<R> + Send + 'static,
    ) -> io::Result<R> {
        let (disk, mem) = (self.disk.clone(), self.mem.clone());
        tokio::task::spawn_blocking(move || {
            let mut disk = disk.lock().map_err(|_| poisoned())?;
            f(&mut disk, &mem)
        })
        .await
        .map_err(io::Error::other)?
    }
}

impl Disk {
    /// Replaces log.jsonl with these bytes.
    fn rewrite(&mut self, bytes: &[u8]) -> io::Result<()> {
        let path = self.dir.raft("log").join("log.jsonl");
        // Close the append handle first: replacing a file that is open fails on Windows.
        self.file = None;
        write_atomic(&path, bytes)?;
        self.file = Some(OpenOptions::new().append(true).open(&path)?);
        Ok(())
    }

    fn file(&mut self) -> io::Result<&mut File> {
        // Only a failed rewrite leaves no handle; reopen rather than append nowhere.
        if self.file.is_none() {
            let path = self.dir.raft("log").join("log.jsonl");
            self.file = Some(OpenOptions::new().create(true).append(true).open(&path)?);
        }
        self.file
            .as_mut()
            .ok_or_else(|| io::Error::other("log file not open"))
    }
}

fn lock(mem: &Mutex<Mem>) -> io::Result<std::sync::MutexGuard<'_, Mem>> {
    mem.lock().map_err(|_| poisoned())
}

impl RaftLogReader<C> for DiskLogStore {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + Debug + OptionalSend>(
        &mut self,
        range: RB,
    ) -> Result<Vec<Entry>, io::Error> {
        self.with(|m| m.log.range(range).map(|(_, e)| e.clone()).collect())
    }

    async fn read_vote(&mut self) -> Result<Option<VoteOf<C>>, io::Error> {
        self.with(|m| m.vote)
    }
}

impl RaftLogStorage<C> for DiskLogStore {
    type LogReader = Self;

    async fn get_log_state(&mut self) -> Result<LogState<C>, io::Error> {
        self.with(|m| {
            let last = m.log.values().next_back().map(|e| e.log_id());
            LogState {
                last_purged_log_id: m.last_purged,
                last_log_id: last.or(m.last_purged),
            }
        })
    }

    async fn save_committed(&mut self, committed: Option<LogIdOf<C>>) -> Result<(), io::Error> {
        self.blocking(move |d, mem| {
            write_json(&d.dir.raft("committed"), &committed)?;
            lock(mem)?.committed = committed;
            Ok(())
        })
        .await
    }

    async fn read_committed(&mut self) -> Result<Option<LogIdOf<C>>, io::Error> {
        self.with(|m| m.committed)
    }

    async fn save_vote(&mut self, vote: &VoteOf<C>) -> Result<(), io::Error> {
        let vote = *vote;
        self.blocking(move |d, mem| {
            write_json(&d.dir.raft("vote"), &vote)?;
            lock(mem)?.vote = Some(vote);
            Ok(())
        })
        .await
    }

    async fn append<I>(&mut self, entries: I, callback: IOFlushed<C>) -> Result<(), io::Error>
    where
        I: IntoIterator<Item = Entry> + OptionalSend,
    {
        let entries: Vec<Entry> = entries.into_iter().collect();
        let result = self
            .blocking(move |d, mem| {
                let file = d.file()?;
                file.write_all(&encode_lines(&entries)?)?;
                durable_sync_data(file)?;
                let mut m = lock(mem)?;
                for e in entries {
                    m.log.insert(e.index(), e);
                }
                Ok(())
            })
            .await;
        match result {
            Ok(()) => {
                callback.io_completed(Ok(()));
                Ok(())
            }
            Err(e) => {
                callback.io_completed(Err(io::Error::new(e.kind(), e.to_string())));
                Err(e)
            }
        }
    }

    async fn truncate_after(&mut self, last: Option<LogIdOf<C>>) -> Result<(), io::Error> {
        let start = last.map_or(0, |id| id.index() + 1);
        self.blocking(move |d, mem| {
            let kept = {
                let m = lock(mem)?;
                if m.log.range(start..).next().is_none() {
                    return Ok(());
                }
                encode_lines(m.log.range(..start).map(|(_, e)| e))?
            };
            d.rewrite(&kept)?;
            lock(mem)?.log.split_off(&start);
            Ok(())
        })
        .await
    }

    async fn purge(&mut self, log_id: LogIdOf<C>) -> Result<(), io::Error> {
        self.blocking(move |d, mem| {
            write_json(&d.dir.raft("purged"), &Some(log_id))?;
            let kept = {
                let m = lock(mem)?;
                encode_lines(m.log.range(log_id.index() + 1..).map(|(_, e)| e))?
            };
            d.rewrite(&kept)?;
            let mut m = lock(mem)?;
            m.last_purged = Some(log_id);
            m.log = m.log.split_off(&(log_id.index() + 1));
            Ok(())
        })
        .await
    }

    async fn get_log_reader(&mut self) -> Self::LogReader {
        self.clone()
    }
}

/// Headroom for snapshot metadata JSON alongside the state bytes in on-disk snapshot files.
const MAX_SNAPSHOT_META_BYTES: usize = 256 * 1024;

/// Maximum on-disk snapshot envelope size accepted before reading or after decompression.
const MAX_SNAPSHOT_DISK_ENVELOPE_BYTES: usize =
    MAX_SNAPSHOT_UNCOMPRESSED_BYTES + MAX_SNAPSHOT_META_BYTES;

/// Writes a snapshot file and drops all but the newest [`SNAPSHOTS_KEPT`].
pub(crate) fn save_snapshot(
    folder: &Path,
    meta: &SnapshotMetaOf<C>,
    data: &[u8],
) -> io::Result<()> {
    if data.len() > MAX_SNAPSHOT_COMPRESSED_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "snapshot data ({} bytes) exceeds limit ({MAX_SNAPSHOT_COMPRESSED_BYTES})",
                data.len()
            ),
        ));
    }
    let (index, term) = meta
        .last_log_id
        .map_or((0, 0), |id| (id.index(), id.committed_leader_id().term));
    let mut plain = serde_json::to_vec(meta).map_err(invalid)?;
    if plain.len() > MAX_SNAPSHOT_META_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "snapshot metadata exceeds limit",
        ));
    }
    plain.push(b'\n');
    plain.extend_from_slice(data);
    // State bytes are already zstd-compressed; level 1 keeps metadata compact without re-burning CPU.
    let packed = zstd::encode_all(&plain[..], 1)?;
    write_atomic(&folder.join(format!("{index:020}-{term:020}.bin")), &packed)?;
    let mut files = snapshot_files(folder)?;
    let extra = files.len().saturating_sub(SNAPSHOTS_KEPT);
    for old in files.drain(..extra) {
        match fs::remove_file(old) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// The newest snapshot, if any: its meta and the bounded state bytes.
pub(crate) fn load_snapshot(folder: &Path) -> io::Result<Option<(SnapshotMetaOf<C>, Vec<u8>)>> {
    let Some(newest) = snapshot_files(folder)?.pop() else {
        return Ok(None);
    };
    let file = File::open(&newest)?;
    let file_len = file.metadata()?.len();
    if file_len > MAX_SNAPSHOT_DISK_ENVELOPE_BYTES as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "snapshot file ({file_len} bytes) exceeds limit ({MAX_SNAPSHOT_DISK_ENVELOPE_BYTES})"
            ),
        ));
    }
    let decoder = zstd::stream::read::Decoder::new(file)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut plain = Vec::new();
    decoder
        .take((MAX_SNAPSHOT_DISK_ENVELOPE_BYTES + 1) as u64)
        .read_to_end(&mut plain)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if plain.len() > MAX_SNAPSHOT_DISK_ENVELOPE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "snapshot disk envelope exceeds maximum size",
        ));
    }
    let split = plain
        .iter()
        .position(|&b| b == b'\n')
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "snapshot without meta"))?;
    let meta = serde_json::from_slice(&plain[..split]).map_err(invalid)?;
    let data = plain[split + 1..].to_vec();
    if data.len() > MAX_SNAPSHOT_COMPRESSED_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "snapshot payload exceeds compressed size limit",
        ));
    }
    Ok(Some((meta, data)))
}

/// Snapshot files, oldest first (names sort by index, then term).
fn snapshot_files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        // An unreadable entry must not hide a snapshot (open could load an older one).
        let path = entry?.path();
        if path.extension().is_some_and(|x| x == "bin") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests;
