//! `artifact.pull` and `artifact.push` (lane AT PR 4, docs/design/agent-attachments.md section 2):
//! one file up to 1 GiB between linked machines over Pen 2, checked with SHA-256, behind
//! [goat2_host_peer::peer::MESH_CAP_REMOTE_ARTIFACTS].
//!
//! Owner side: a pull opens a **read session** that pins the admitted file's handle (every byte is
//! read from it at an offset, the path is never opened again), a push opens a **put session** that
//! writes an owner-named part file in the thread's `artifacts/` folder and publishes it under the
//! validated name only when its digest matches. Caller side: a pull writes `.<sha256>.part` in the
//! caller's own `artifacts/` folder, resumes it on a retry and publishes it after the digest check;
//! a push streams the admitted handle. Folders are opened without following links (Unix: anchored
//! descriptors; Windows: checked then named, the documented residual of `files::anchored`).

use super::*;
use crate::api::{ArtifactPullArgs, ArtifactPushArgs};
use base64::Engine as _;
use goat2_host_peer::rpc::{
    ARTIFACT_CHUNK_BYTES, ArtifactBytes, ArtifactOpened, ArtifactPutProgress, ArtifactPutStarted,
};
use std::ffi::OsStr;
use std::io::{self, Read, Seek, SeekFrom, Write};

/// The largest artifact either way.
pub(crate) const ARTIFACT_MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// A read session unused this long ends (its handle closes).
const READ_IDLE: Duration = Duration::from_secs(2 * 60);
const READS_PER_PEER: usize = 4;
const READS_PER_HOST: usize = 16;
/// A put session unused this long ends and its part is removed.
const PUT_IDLE: Duration = Duration::from_secs(60);
const PUTS_PER_PEER: usize = 2;
const PUTS_PER_HOST: usize = 4;
/// A write never leaves its volume with less than this free.
const KEEP_FREE_BYTES: u64 = 10 * 1024 * 1024 * 1024;
/// Leftover parts older than this are removed when their folder is next used.
const PULL_PART_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const PUT_PART_MAX_AGE: Duration = Duration::from_secs(60 * 60);
const PUT_PART_PREFIX: &str = ".agent-put-";

fn err(
    code: ErrorCode,
    reason: &str,
    message: impl Into<String>,
    retryable: bool,
) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, retryable)
}

fn ok(value: impl Serialize) -> SurfaceResult {
    match serde_json::to_value(value) {
        Ok(value) => SurfaceResult::ok(value),
        Err(_) => err(ErrorCode::Internal, "internal", "invalid answer", false),
    }
}

fn busy() -> SurfaceResult {
    err(
        ErrorCode::ResourceExhausted,
        "busy",
        "this machine is moving other artifacts; try again in a moment",
        true,
    )
}

fn session_gone() -> SurfaceResult {
    err(
        ErrorCode::NotFound,
        "artifact_session_gone",
        "the transfer ended on the other machine; call again to continue",
        true,
    )
}

fn changed() -> SurfaceResult {
    err(
        ErrorCode::FailedPrecondition,
        "artifact_changed",
        "the file changed while it was copied; nothing was kept, call again to copy it as it is now",
        true,
    )
}

fn storage(error: impl std::fmt::Display) -> SurfaceResult {
    tracing::warn!(%error, "artifact storage");
    err(
        ErrorCode::Internal,
        "internal",
        "the artifacts folder could not be written",
        true,
    )
}

fn valid_sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// One path component: no separators, not `.`/`..`, no control characters, not hidden, at most
/// 255 characters.
pub(crate) fn valid_artifact_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
        && name.trim() == name
}

/// `name` with `-n` before its extension (`log.txt` -> `log-2.txt`).
fn numbered(name: &str, n: u32) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}-{n}.{ext}"),
        _ => format!("{name}-{n}"),
    }
}

/// The volume holding `dir` keeps [KEEP_FREE_BYTES] after `bytes` more (unknown: allowed).
fn room_for(dir: &Path, bytes: u64) -> bool {
    crate::worktree::space::disk_space(dir)
        .is_none_or(|space| space.available >= bytes.saturating_add(KEEP_FREE_BYTES))
}

fn disk_full() -> SurfaceResult {
    err(
        ErrorCode::ResourceExhausted,
        "disk_full",
        "the machine would keep less than 10 GiB free; nothing was copied",
        false,
    )
}

/// A thread's `artifacts/` folder, opened without following links.
struct Folder {
    path: PathBuf,
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
}

impl Folder {
    fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            path: self.path.clone(),
            #[cfg(unix)]
            fd: self.fd.try_clone()?,
        })
    }

    /// `<data>/threads/<thread>/artifacts` (made when missing). Walked from the data folder one
    /// component at a time without following links (Unix), so a link at `threads`, the thread's
    /// folder or `artifacts` is refused and can never lead the write elsewhere (PR 4 review r1).
    fn artifacts(data_dir: &Path, thread: &ThreadId) -> io::Result<Self> {
        let data_real = std::fs::canonicalize(data_dir)?;
        #[cfg(unix)]
        {
            use crate::files::anchored;
            let step = |dir: &std::os::fd::OwnedFd, name: &str| {
                let name = OsStr::new(name);
                match anchored::open_dir_at(dir, name) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        match anchored::mkdir_at(dir, name) {
                            Ok(()) => {}
                            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                            Err(e) => return Err(e),
                        }
                        anchored::open_dir_at(dir, name)
                    }
                    other => other,
                }
            };
            let root = anchored::open_root(&data_real)?;
            let threads = step(&root, "threads")?;
            let own = step(&threads, thread.as_str())?;
            let fd = step(&own, "artifacts")?;
            Ok(Self {
                path: data_real
                    .join("threads")
                    .join(thread.as_str())
                    .join("artifacts"),
                fd,
            })
        }
        #[cfg(not(unix))]
        {
            let own = data_real.join("threads").join(thread.as_str());
            std::fs::create_dir_all(&own)?;
            let own_real = std::fs::canonicalize(&own)?;
            if own_real != own {
                return Err(io::Error::other("the thread's folder is a link"));
            }
            let path = own_real.join("artifacts");
            match std::fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            let meta = std::fs::symlink_metadata(&path)?;
            if !meta.is_dir()
                || meta.file_type().is_symlink()
                || std::fs::canonicalize(&path)? != path
            {
                return Err(io::Error::other("the artifacts folder is a link"));
            }
            Ok(Self { path })
        }
    }

    /// The answer's spelling of `name` in this folder (no Windows verbatim prefix).
    fn display(&self, name: &str) -> String {
        crate::assets::agent_files::strip_verbatim(&self.path.join(name).to_string_lossy())
    }

    #[cfg(not(unix))]
    fn plain_file(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.path.join(name);
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::other("not a plain file"));
        }
        Ok(path)
    }

    /// A new part for reading and writing (its creator hashes it through this handle).
    fn create_new(&self, name: &str) -> io::Result<std::fs::File> {
        #[cfg(unix)]
        {
            crate::files::anchored::create_new_rw_at(&self.fd, OsStr::new(name), 0o600)
        }
        #[cfg(not(unix))]
        {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(self.path.join(name))
        }
    }

    /// An existing regular file for reading and writing.
    fn open_rw(&self, name: &str) -> io::Result<std::fs::File> {
        #[cfg(unix)]
        let file = crate::files::anchored::open_rw_at(&self.fd, OsStr::new(name))?;
        #[cfg(not(unix))]
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.plain_file(name)?)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("not a plain file"));
        }
        Ok(file)
    }

    fn open_read(&self, name: &str) -> io::Result<std::fs::File> {
        #[cfg(unix)]
        let file = crate::files::anchored::open_file_at(&self.fd, OsStr::new(name))?;
        #[cfg(not(unix))]
        let file = std::fs::File::open(self.plain_file(name)?)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("not a plain file"));
        }
        Ok(file)
    }

    /// A second name `to` for `from`; `AlreadyExists` when `to` is taken (never replaces).
    fn link(&self, from: &str, to: &str) -> io::Result<()> {
        #[cfg(unix)]
        {
            crate::files::anchored::link_at(&self.fd, OsStr::new(from), OsStr::new(to))
        }
        #[cfg(not(unix))]
        {
            std::fs::hard_link(self.plain_file(from)?, self.path.join(to))
        }
    }

    fn remove(&self, name: &str) {
        #[cfg(unix)]
        let _ = crate::files::anchored::unlink_at(&self.fd, OsStr::new(name));
        #[cfg(not(unix))]
        let _ = self.plain_file(name).and_then(std::fs::remove_file);
    }

    /// Removes this folder's parts named `prefix...` (and ending `suffix`) older than `age`.
    fn sweep(&self, prefix: &str, suffix: &str, age: Duration) {
        let Ok(entries) = std::fs::read_dir(&self.path) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) || !name.ends_with(suffix) {
                continue;
            }
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|elapsed| elapsed > age);
            if old {
                self.remove(&name);
            }
        }
    }

    /// SHA-256 of the regular file `name`.
    fn digest(&self, name: &str) -> io::Result<String> {
        let mut file = self.open_read(name)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }

    /// Publishes the part `handle` holds (named `part`) under `name` (or `name-N` when another
    /// file holds it; the same digest answers that file) and removes the part. The published entry
    /// must be the very file `handle` holds (the bytes that were hashed through it): a part
    /// swapped for another file or a link is removed again and refused (PR 4 review r1). Answers
    /// the published name.
    fn publish(
        &self,
        handle: &std::fs::File,
        part: &str,
        name: &str,
        sha256: &str,
    ) -> io::Result<String> {
        // The part must still be this handle's file before it gets a public name (PR 4 review r2).
        if !self.holds(handle, part)? {
            self.remove(part);
            return Err(io::Error::other("the part was replaced"));
        }
        for n in 1..=100 {
            let candidate = if n == 1 {
                name.to_owned()
            } else {
                numbered(name, n)
            };
            match self.link_handle(handle, part, &candidate) {
                Ok(()) => {
                    // Linked by the part's name (not Linux): the entry must be the handle's file.
                    if !self.holds(handle, &candidate)? {
                        self.remove(&candidate);
                        self.remove(part);
                        return Err(io::Error::other("the part was replaced"));
                    }
                    self.remove(part);
                    return Ok(candidate);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    if self.digest(&candidate).is_ok_and(|d| d == sha256) {
                        self.remove(part);
                        return Ok(candidate);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("too many files with this name"))
    }

    /// A name `to` for the file `handle` holds: on Linux through the descriptor itself (no path
    /// of the part is involved), elsewhere (or without `/proc`) by the part's name.
    fn link_handle(&self, handle: &std::fs::File, part: &str, to: &str) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        match crate::files::anchored::link_fd_at(handle, &self.fd, OsStr::new(to)) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
            Err(_) => {}
        }
        #[cfg(not(target_os = "linux"))]
        let _ = handle;
        self.link(part, to)
    }

    /// Whether `name` here is the regular file `handle` holds (same device and inode; not a link).
    fn holds(&self, handle: &std::fs::File, name: &str) -> io::Result<bool> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = handle.metadata()?;
            let (dev, ino, regular) =
                crate::files::anchored::identity_at(&self.fd, OsStr::new(name))?;
            Ok(regular && dev == meta.dev() && ino == meta.ino())
        }
        #[cfg(windows)]
        {
            // Windows: the entry, opened without following a reparse point, is the handle's file
            // (same volume and file index).
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            let opened = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
                .open(self.path.join(name))?;
            let meta = opened.metadata()?;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !meta.is_file() {
                return Ok(false);
            }
            Ok(windows_file_id(&opened)? == windows_file_id(handle)?)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (handle, name);
            Ok(false)
        }
    }
}

/// Volume serial number and file index of an open file (`GetFileInformationByHandle`).
#[cfg(windows)]
fn windows_file_id(file: &std::fs::File) -> io::Result<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;
    #[allow(dead_code)] // reason: the documented BY_HANDLE_FILE_INFORMATION layout; two fields are read
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[allow(dead_code)] // reason: the documented BY_HANDLE_FILE_INFORMATION layout; two fields are read
    #[repr(C)]
    struct ByHandleFileInformation {
        file_attributes: u32,
        creation_time: FileTime,
        last_access_time: FileTime,
        last_write_time: FileTime,
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(
            handle: *mut std::ffi::c_void,
            info: *mut ByHandleFileInformation,
        ) -> i32;
    }
    let mut info = std::mem::MaybeUninit::<ByHandleFileInformation>::zeroed();
    // SAFETY: a valid open handle and a writable out-structure of the documented layout.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded and filled the structure.
    let info = unsafe { info.assume_init() };
    Ok((
        info.volume_serial_number,
        (u64::from(info.file_index_high) << 32) | u64::from(info.file_index_low),
    ))
}

/// SHA-256 of the first `size` bytes read through `handle` (never by name); `None` when it holds
/// another length.
fn handle_digest(handle: &std::fs::File, size: u64) -> io::Result<Option<String>> {
    if handle.metadata()?.len() != size {
        return Ok(None);
    }
    let mut hasher = Sha256::new();
    let mut offset = 0u64;
    while offset < size {
        let len = (size - offset).min(1024 * 1024) as usize;
        let bytes = read_at(handle, offset, len)?;
        if bytes.is_empty() {
            return Ok(None);
        }
        hasher.update(&bytes);
        offset += bytes.len() as u64;
    }
    Ok(Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    ))
}

/// Reads up to `len` bytes at `offset` from `file` (fewer only at its end).
fn read_at(file: &std::fs::File, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    let mut filled = 0;
    while filled < len {
        #[cfg(unix)]
        let n =
            std::os::unix::fs::FileExt::read_at(file, &mut buf[filled..], offset + filled as u64)?;
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(
            file,
            &mut buf[filled..],
            offset + filled as u64,
        )?;
        #[cfg(not(any(unix, windows)))]
        let n = {
            let _ = (file, offset);
            0
        };
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    Ok(buf)
}

struct ReadSession {
    peer: String,
    file: Arc<std::fs::File>,
    size: u64,
    used: std::time::Instant,
}

struct PutSession {
    folder: Folder,
    part: String,
    file: std::fs::File,
    name: String,
    size: u64,
    sha256: String,
    received: u64,
    published: bool,
    /// Where the published file is recorded for its key (`artifact_puts`).
    receipt_key: String,
}

impl Drop for PutSession {
    fn drop(&mut self) {
        if !self.published {
            self.folder.remove(&self.part);
        }
    }
}

struct PutSlot {
    peer: String,
    session: Arc<tokio::sync::Mutex<PutSession>>,
    used: std::time::Instant,
}

/// The owner's artifact sessions.
#[derive(Default)]
pub(crate) struct Sessions {
    reads: Mutex<HashMap<String, ReadSession>>,
    puts: Mutex<HashMap<String, PutSlot>>,
    /// A task ends idle put sessions (and removes their parts) while any is open.
    reaper: std::sync::atomic::AtomicBool,
}

impl Sessions {
    fn open_read(&self, peer: &str, file: std::fs::File, size: u64) -> Option<String> {
        let mut reads = self.reads.lock().unwrap_or_else(|p| p.into_inner());
        reads.retain(|_, s| s.used.elapsed() < READ_IDLE);
        if reads.len() >= READS_PER_HOST
            || reads.values().filter(|s| s.peer == peer).count() >= READS_PER_PEER
        {
            return None;
        }
        let id = new_id("art");
        reads.insert(
            id.clone(),
            ReadSession {
                peer: peer.to_owned(),
                file: Arc::new(file),
                size,
                used: std::time::Instant::now(),
            },
        );
        Some(id)
    }

    fn read_handle(&self, peer: &str, id: &str) -> Option<(Arc<std::fs::File>, u64)> {
        let mut reads = self.reads.lock().unwrap_or_else(|p| p.into_inner());
        reads.retain(|_, s| s.used.elapsed() < READ_IDLE);
        let session = reads.get_mut(id).filter(|s| s.peer == peer)?;
        session.used = std::time::Instant::now();
        Some((session.file.clone(), session.size))
    }

    /// The caller has read session `id` to its end: it closes (a retry opens it again).
    fn end_read(&self, id: &str) {
        let ended = self
            .reads
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        drop(ended);
    }

    /// Reads open now (tests).
    #[cfg(test)]
    pub(crate) fn reads(&self) -> usize {
        self.reads.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    fn open_put(&self, peer: &str, session: PutSession) -> Option<String> {
        let mut puts = self.puts.lock().unwrap_or_else(|p| p.into_inner());
        puts.retain(|_, s| s.used.elapsed() < PUT_IDLE);
        if puts.len() >= PUTS_PER_HOST
            || puts.values().filter(|s| s.peer == peer).count() >= PUTS_PER_PEER
        {
            return None;
        }
        let id = new_id("put");
        puts.insert(
            id.clone(),
            PutSlot {
                peer: peer.to_owned(),
                session: Arc::new(tokio::sync::Mutex::new(session)),
                used: std::time::Instant::now(),
            },
        );
        Some(id)
    }

    fn put(&self, peer: &str, id: &str) -> Option<Arc<tokio::sync::Mutex<PutSession>>> {
        let mut puts = self.puts.lock().unwrap_or_else(|p| p.into_inner());
        puts.retain(|_, s| s.used.elapsed() < PUT_IDLE);
        let slot = puts.get_mut(id).filter(|s| s.peer == peer)?;
        slot.used = std::time::Instant::now();
        Some(slot.session.clone())
    }

    fn end_put(&self, id: &str) {
        let ended = self
            .puts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        drop(ended);
    }

    /// Ends idle put sessions; answers how many stay open.
    fn reap_puts(&self) -> usize {
        let mut puts = self.puts.lock().unwrap_or_else(|p| p.into_inner());
        let idle: Vec<String> = puts
            .iter()
            .filter(|(_, s)| s.used.elapsed() >= PUT_IDLE)
            .map(|(id, _)| id.clone())
            .collect();
        let ended: Vec<PutSlot> = idle.iter().filter_map(|id| puts.remove(id)).collect();
        let left = puts.len();
        drop(puts);
        drop(ended);
        left
    }

    /// Puts open now (tests).
    #[cfg(test)]
    pub(crate) fn puts(&self) -> usize {
        self.puts.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    /// Tests only: every session was last used `ago` (an abandoned transfer, without waiting).
    #[cfg(test)]
    pub(crate) fn age_for_tests(&self, ago: Duration) {
        let then = std::time::Instant::now().checked_sub(ago);
        if let Some(then) = then {
            for s in self
                .reads
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .values_mut()
            {
                s.used = then;
            }
            for s in self
                .puts
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .values_mut()
            {
                s.used = then;
            }
        }
    }
}

// ------------------------------------------------------------------ Owner side

/// `ArtifactOpen`: `path` admitted inside `thread_id`'s boundary for a caller that may read that
/// thread (its launcher, or any caller of a full peer), hashed from the opened handle, which the
/// session keeps.
pub(super) async fn owner_open(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: ThreadId,
    path: String,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let card = match authorize_peer_thread(host, peer, &caller_thread_id, &thread_id) {
        Ok(card) => card,
        Err(e) => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads)) {
                return *e;
            }
            match host.inner.store.card(&thread_id) {
                Some(card) => card,
                None => {
                    return err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        "remote thread not found",
                        false,
                    );
                }
            }
        }
    };
    let admitted = match crate::mcp::agent_attachments::admit_in_thread(
        host,
        &card.id,
        &path,
        ARTIFACT_MAX_BYTES,
    )
    .await
    {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    let sessions = &host.inner.remote_dispatch.artifacts;
    match sessions.open_read(&peer.node_id, admitted.file, admitted.size_bytes) {
        Some(session) => ok(ArtifactOpened {
            session,
            name: admitted.name,
            size_bytes: admitted.size_bytes,
            sha256: admitted.sha256,
        }),
        None => busy(),
    }
}

/// `ArtifactRead`: bytes from the session's pinned handle (never the path again).
pub(super) async fn owner_read(
    host: &Host,
    peer: &Peer,
    session: String,
    offset: u64,
    len: u32,
) -> SurfaceResult {
    let Some((file, size)) = host
        .inner
        .remote_dispatch
        .artifacts
        .read_handle(&peer.node_id, &session)
    else {
        return session_gone();
    };
    if offset > size || len == 0 {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "offset or length out of range",
            false,
        );
    }
    let len = u64::from(len.min(ARTIFACT_CHUNK_BYTES)).min(size - offset) as usize;
    match tokio::task::spawn_blocking(move || read_at(&file, offset, len)).await {
        Ok(Ok(bytes)) => {
            // The last bytes went out: the session ends so a peer's next pulls never wait on it.
            if offset + bytes.len() as u64 >= size {
                host.inner.remote_dispatch.artifacts.end_read(&session);
            }
            ok(ArtifactBytes {
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
            })
        }
        _ => err(
            ErrorCode::Unavailable,
            "unreadable",
            "the file could not be read",
            true,
        ),
    }
}

/// `ArtifactPutBegin`: a part file in `thread_id`'s `artifacts/` folder for a caller that may
/// write that thread (as `SendThread` authorizes).
#[allow(clippy::too_many_arguments)] // reason: one wire op's fields, as the other peer handlers
pub(super) async fn owner_put_begin(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    thread_id: ThreadId,
    name: String,
    size_bytes: u64,
    sha256: String,
    key: String,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let (card, _, _) = match remote_write_target(
        host,
        peer,
        &caller_thread_id,
        Some(caller_runtime_mode),
        &thread_id,
        access,
    ) {
        Ok(target) => target,
        Err(e) => return *e,
    };
    if !valid_artifact_name(&name) || !valid_sha(&sha256) || !valid_id_token(&key) {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid artifact name, digest or key",
            false,
        );
    }
    if size_bytes == 0 || size_bytes > ARTIFACT_MAX_BYTES {
        return err(
            ErrorCode::InvalidRequest,
            "artifact_too_large",
            "an artifact holds 1 byte to 1 GiB",
            false,
        );
    }
    // A key that already published here answers that file again; other bytes under it are refused
    // (PR 4 review r2: the owner's own record, never a guess from the names in the folder).
    let receipt_key = format!("{}:{}:{key}", peer.node_id, caller_thread_id);
    let published = host
        .inner
        .remote_dispatch
        .state
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .persisted
        .artifact_puts
        .get(&receipt_key)
        .cloned();
    if let Some(receipt) = published {
        if receipt.sha256 != sha256 {
            return err(
                ErrorCode::Conflict,
                "idempotency_conflict",
                "this clientRequestId already pushed other bytes here; use a new clientRequestId",
                false,
            );
        }
        return ok(ArtifactPutStarted {
            session: None,
            path: Some(receipt.path),
        });
    }
    let data_dir = host.inner.opts.data_dir.clone();
    let thread = card.id.clone();
    let made = tokio::task::spawn_blocking(move || {
        let folder = Folder::artifacts(&data_dir, &thread)?;
        folder.sweep(PUT_PART_PREFIX, "", PUT_PART_MAX_AGE);
        if !room_for(&folder.path, size_bytes) {
            return Ok(None);
        }
        let part = format!("{PUT_PART_PREFIX}{}", new_id("p"));
        let file = folder.create_new(&part)?;
        Ok::<_, io::Error>(Some((folder, part, file)))
    })
    .await;
    let (folder, part, file) = match made {
        Ok(Ok(Some(made))) => made,
        Ok(Ok(None)) => return disk_full(),
        Ok(Err(e)) => return storage(e),
        Err(e) => return storage(e),
    };
    let session = PutSession {
        folder,
        part,
        file,
        name,
        size: size_bytes,
        sha256,
        received: 0,
        published: false,
        receipt_key,
    };
    match host
        .inner
        .remote_dispatch
        .artifacts
        .open_put(&peer.node_id, session)
    {
        Some(session) => {
            ensure_put_reaper(host);
            ok(ArtifactPutStarted {
                session: Some(session),
                path: None,
            })
        }
        None => busy(),
    }
}

/// What a published push left on the owner, kept for its key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PutReceipt {
    pub sha256: String,
    pub path: String,
}

/// Records a published push for its key (a write failure is logged: the file is published, and a
/// retry without the record finds the same bytes under the name).
fn record_put(host: &Host, key: &str, sha256: &str, path: &str) {
    let mut state = host
        .inner
        .remote_dispatch
        .state
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    state.persisted.artifact_puts.insert(
        key.to_owned(),
        PutReceipt {
            sha256: sha256.to_owned(),
            path: path.to_owned(),
        },
    );
    if let Err(error) = host.inner.remote_dispatch.persist_checked(&state.persisted) {
        tracing::warn!(%error, "artifact push receipt not recorded");
    }
}

/// Starts the task that ends idle put sessions, unless it runs: an abandoned push's part never
/// outlives its idle time while the host runs (PR 4 review r1). It holds the host weakly.
fn ensure_put_reaper(host: &Host) {
    use std::sync::atomic::Ordering::SeqCst;
    if host
        .inner
        .remote_dispatch
        .artifacts
        .reaper
        .swap(true, SeqCst)
    {
        return;
    }
    let weak = Arc::downgrade(&host.inner);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(PUT_IDLE / 2).await;
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let sessions = &inner.remote_dispatch.artifacts;
            if sessions.reap_puts() > 0 {
                continue;
            }
            sessions.reaper.store(false, SeqCst);
            // A put opened since: keep reaping unless another task took over.
            let open = !sessions
                .puts
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_empty();
            if !open || sessions.reaper.swap(true, SeqCst) {
                return;
            }
        }
    });
}

/// `ArtifactPutChunk`: the next bytes, in order, never past the declared size; the last one checks
/// the digest and publishes. Any refusal ends the session (its part is removed).
pub(super) async fn owner_put_chunk(
    host: &Host,
    peer: &Peer,
    id: String,
    offset: u64,
    data: String,
    last: bool,
) -> SurfaceResult {
    let sessions = &host.inner.remote_dispatch.artifacts;
    let Some(session) = sessions.put(&peer.node_id, &id) else {
        return session_gone();
    };
    let mut s = session.lock().await;
    let refuse = |answer: SurfaceResult| {
        sessions.end_put(&id);
        answer
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.as_bytes()) else {
        return refuse(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid chunk data",
            false,
        ));
    };
    if offset != s.received
        || bytes.len() > ARTIFACT_CHUNK_BYTES as usize
        || s.received + bytes.len() as u64 > s.size
    {
        return refuse(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "chunk out of order or past the size",
            false,
        ));
    }
    if let Err(e) = s.file.write_all(&bytes) {
        return refuse(storage(e));
    }
    s.received += bytes.len() as u64;
    if !last {
        return ok(ArtifactPutProgress {
            received: s.received,
            path: None,
            sha256: None,
        });
    }
    if s.received != s.size {
        return refuse(changed());
    }
    // The digest is of the part itself, read through this session's own handle, and the file
    // published is that same file (PR 4 review r1).
    let (file, folder) = match (s.file.try_clone(), s.folder.try_clone()) {
        (Ok(file), Ok(folder)) => (file, folder),
        (Err(e), _) | (_, Err(e)) => return refuse(storage(e)),
    };
    let (part, name, sha256, size) = (s.part.clone(), s.name.clone(), s.sha256.clone(), s.size);
    let published = tokio::task::spawn_blocking(move || {
        file.sync_all()?;
        if handle_digest(&file, size)?.as_deref() != Some(sha256.as_str()) {
            return Ok(None);
        }
        folder.publish(&file, &part, &name, &sha256).map(Some)
    })
    .await
    .unwrap_or_else(|e| Err(io::Error::other(e.to_string())));
    match published {
        Ok(Some(name)) => {
            s.published = true;
            let path = s.folder.display(&name);
            record_put(host, &s.receipt_key, &s.sha256, &path);
            let answer = ArtifactPutProgress {
                received: s.received,
                path: Some(path),
                sha256: Some(s.sha256.clone()),
            };
            drop(s);
            sessions.end_put(&id);
            ok(answer)
        }
        Ok(None) => refuse(changed()),
        Err(e) => refuse(storage(e)),
    }
}

// ------------------------------------------------------------------ Caller side

/// The peer for `host`, or why there is none (this machine; an outside MCP client).
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
fn remote_target(host: &Host, caller: &Caller, target: &str) -> Result<String, SurfaceResult> {
    if crate::core::mcp_ops::outside_client_for_caller(caller).is_some() {
        return Err(err(
            ErrorCode::PermissionDenied,
            "thread_required",
            "artifacts move between GOAT threads; this MCP client has none",
            false,
        ));
    }
    match resolve_target_host(host, Some(target))? {
        Some(peer) => Ok(peer),
        None => Err(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "host names this machine: its files are already here",
            false,
        )),
    }
}

/// A peer stream that serves artifacts, or `remote_outdated` before anything is sent.
async fn artifacts_client(host: &Host, peer_host: &str) -> Result<PeerRpcClient, SurfaceResult> {
    let mut client = open_and_handshake_peer_rpc(&host.inner.remote_dispatch, peer_host).await?;
    if !client.supports_artifacts {
        let name = client.peer_name.clone();
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!("Update GOAT 2 on {name} to move artifacts with it; nothing was sent"),
            false,
        ));
    }
    Ok(client)
}

/// One request on `client` with a fresh deadline; the owner's refusal as this call's answer.
async fn call(
    host: &Host,
    client: &mut PeerRpcClient,
    body: PeerRpcBody,
) -> Result<Value, SurfaceResult> {
    let deadline = tokio::time::Instant::now() + host.inner.remote_dispatch.rpc_timeout();
    let resp = rpc_round_trip(client, body, deadline).await?;
    if !resp.ok {
        return Err(resp.into_surface());
    }
    Ok(resp.value.unwrap_or(Value::Null))
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, SurfaceResult> {
    serde_json::from_value(value).map_err(|_| {
        err(
            ErrorCode::Internal,
            "internal",
            "the other machine answered something else",
            false,
        )
    })
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
fn require_key(key: Option<&str>) -> Result<(), SurfaceResult> {
    if key.is_some_and(valid_id_token) {
        Ok(())
    } else {
        Err(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId is required",
            false,
        ))
    }
}

/// `artifact.pull` on the caller: the file into this thread's `artifacts/` folder.
pub(crate) async fn pull(host: &Host, caller: &Caller, args: ArtifactPullArgs) -> SurfaceResult {
    let fingerprint = {
        let mut unkeyed = args.clone();
        unkeyed.client_request_id = None;
        args_fingerprint(&unkeyed)
    };
    if let Err(e) = require_key(args.client_request_id.as_deref()) {
        return e;
    }
    let peer_host = match remote_target(host, caller, &args.host) {
        Ok(peer) => peer,
        Err(e) => return e,
    };
    let sent = match SentLaunch::check_in(
        host,
        "pull",
        caller,
        args.client_request_id.as_deref(),
        fingerprint,
    ) {
        Ok(sent) => sent,
        Err(answer) => return answer,
    };
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let result = pull_inner(host, caller, &peer_host, &args, sent.as_ref()).await;
    if let Some(sent) = &sent {
        sent.record(host, &result);
    }
    result
}

async fn pull_inner(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    args: &ArtifactPullArgs,
    sent: Option<&SentLaunch>,
) -> SurfaceResult {
    let mut client = match artifacts_client(host, peer_host).await {
        Ok(client) => client,
        Err(e) => return e,
    };
    // The key is reserved on disk before anything moves (PR 4 review r1): a retry with other
    // arguments is refused, also after a failure or a lost answer.
    if let Some(sent) = sent
        && let Err(refused) = sent.reserve(host)
    {
        return refused;
    }
    let opened: ArtifactOpened = match call(
        host,
        &mut client,
        PeerRpcBody::ArtifactOpen {
            caller_thread_id: caller.thread_id.clone(),
            thread_id: args.thread_id.clone(),
            path: args.path.clone(),
        },
    )
    .await
    .and_then(decode)
    {
        Ok(opened) => opened,
        Err(e) => return e,
    };
    if !valid_sha(&opened.sha256)
        || opened.size_bytes == 0
        || opened.size_bytes > ARTIFACT_MAX_BYTES
    {
        return err(
            ErrorCode::Internal,
            "internal",
            "the other machine answered an invalid artifact",
            false,
        );
    }
    let name = if valid_artifact_name(&opened.name) {
        opened.name.clone()
    } else {
        "artifact".to_owned()
    };
    // The key's bytes: a retry of it whose file there now holds other bytes is refused.
    if let Some(sent) = sent
        && let Err(refused) = sent.pin_digest(host, &opened.sha256)
    {
        return refused;
    }
    // One pull writes a digest's part at a time.
    let _part_guard = match crate::mcp::agent_attachments::guard(
        host,
        &format!("pull-part:{}:{}", caller.thread_id, opened.sha256),
    ) {
        Ok(guard) => guard,
        Err(busy) => return busy,
    };
    // The caller's folder and its part: resumed when an earlier pull of these bytes stopped.
    let data_dir = host.inner.opts.data_dir.clone();
    let thread = caller.thread_id.clone();
    let part = format!(".{}.part", opened.sha256);
    let size = opened.size_bytes;
    let prepared = {
        let part = part.clone();
        tokio::task::spawn_blocking(move || {
            let folder = Folder::artifacts(&data_dir, &thread)?;
            folder.sweep(".", ".part", PULL_PART_MAX_AGE);
            let (mut file, have) = match folder.open_rw(&part) {
                Ok(file) => {
                    let have = file.metadata()?.len();
                    (file, have)
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (folder.create_new(&part)?, 0),
                Err(e) => return Err(e),
            };
            let have = if have > size {
                file.set_len(0)?;
                0
            } else {
                have
            };
            if !room_for(&folder.path, size - have) {
                return Ok(None);
            }
            file.seek(SeekFrom::Start(have))?;
            Ok::<_, io::Error>(Some((folder, file, have)))
        })
        .await
    };
    let (folder, mut file, mut offset) = match prepared {
        Ok(Ok(Some(prepared))) => prepared,
        Ok(Ok(None)) => return disk_full(),
        Ok(Err(e)) => return storage(e),
        Err(e) => return storage(e),
    };
    // A part already whole reads its last byte, so the owner ends the session it opened for this
    // pull (PR 4 review r2); the digest check below decides.
    if offset == size
        && let Err(e) = call(
            host,
            &mut client,
            PeerRpcBody::ArtifactRead {
                session: opened.session.clone(),
                offset: size - 1,
                len: 1,
            },
        )
        .await
    {
        return e;
    }
    while offset < size {
        let len = u64::from(ARTIFACT_CHUNK_BYTES).min(size - offset) as u32;
        let bytes: ArtifactBytes = match call(
            host,
            &mut client,
            PeerRpcBody::ArtifactRead {
                session: opened.session.clone(),
                offset,
                len,
            },
        )
        .await
        .and_then(decode)
        {
            Ok(bytes) => bytes,
            Err(e) => return e,
        };
        let Ok(data) = base64::engine::general_purpose::STANDARD.decode(bytes.data.as_bytes())
        else {
            return err(
                ErrorCode::Internal,
                "internal",
                "the other machine sent invalid bytes",
                true,
            );
        };
        if data.is_empty() || data.len() > len as usize {
            return changed();
        }
        if let Err(e) = file.write_all(&data) {
            return storage(e);
        }
        offset += data.len() as u64;
    }
    let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
    let sha = opened.sha256.clone();
    let published = tokio::task::spawn_blocking(move || {
        // Hashed through this pull's own handle, and that very file is what is published.
        file.sync_all()?;
        if handle_digest(&file, size)?.as_deref() != Some(sha.as_str()) {
            folder.remove(&part);
            return Ok(None);
        }
        let name = folder.publish(&file, &part, &name, &sha)?;
        Ok::<_, io::Error>(Some((folder.display(&name), name)))
    })
    .await;
    match published {
        Ok(Ok(Some((path, name)))) => SurfaceResult::ok(json!({
            "path": path,
            "name": name,
            "sizeBytes": size,
            "sha256": opened.sha256,
            "host": args.host,
            "threadId": args.thread_id,
        })),
        Ok(Ok(None)) => changed(),
        Ok(Err(e)) => storage(e),
        Err(e) => storage(e),
    }
}

/// `artifact.push` on the caller: an admitted file of this thread into a remote thread's
/// `artifacts/` folder.
pub(crate) async fn push(host: &Host, caller: &Caller, args: ArtifactPushArgs) -> SurfaceResult {
    let fingerprint = {
        let mut unkeyed = args.clone();
        unkeyed.client_request_id = None;
        args_fingerprint(&unkeyed)
    };
    if let Err(e) = require_key(args.client_request_id.as_deref()) {
        return e;
    }
    let peer_host = match remote_target(host, caller, &args.host) {
        Ok(peer) => peer,
        Err(e) => return e,
    };
    let sent = match SentLaunch::check_in(
        host,
        "push",
        caller,
        args.client_request_id.as_deref(),
        fingerprint,
    ) {
        Ok(sent) => sent,
        Err(answer) => return answer,
    };
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let result = push_inner(host, caller, &peer_host, &args, sent.as_ref()).await;
    if let Some(sent) = &sent {
        sent.record(host, &result);
    }
    result
}

async fn push_inner(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    args: &ArtifactPushArgs,
    sent: Option<&SentLaunch>,
) -> SurfaceResult {
    let admitted = match crate::mcp::agent_attachments::admit_in_thread(
        host,
        &caller.thread_id,
        &args.path,
        ARTIFACT_MAX_BYTES,
    )
    .await
    {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    if !valid_artifact_name(&admitted.name) {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "the file's name cannot be an artifact name (hidden, or with separators); copy it under another name",
            false,
        );
    }
    let Some(card) = host.inner.store.card(&caller.thread_id) else {
        return err(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        );
    };
    let stamp = match caller_brain_stamp(host, caller) {
        Ok(stamp) => stamp,
        Err(e) => return e,
    };
    let mut client = match artifacts_client(host, peer_host).await {
        Ok(client) => client,
        Err(e) => return e,
    };
    if let Err(e) = client.stamp(stamp).await {
        return e;
    }
    // Reserved before anything moves, with the bytes this key sends (PR 4 review r1).
    if let Some(sent) = sent {
        if let Err(refused) = sent.reserve(host) {
            return refused;
        }
        if let Err(refused) = sent.pin_digest(host, &admitted.sha256) {
            return refused;
        }
    }
    let started: ArtifactPutStarted = match call(
        host,
        &mut client,
        PeerRpcBody::ArtifactPutBegin {
            caller_thread_id: caller.thread_id.clone(),
            caller_runtime_mode: card.engine.runtime_mode.clone(),
            thread_id: args.thread_id.clone(),
            name: admitted.name.clone(),
            size_bytes: admitted.size_bytes,
            sha256: admitted.sha256.clone(),
            key: args.client_request_id.clone().unwrap_or_default(),
        },
    )
    .await
    .and_then(decode)
    {
        Ok(started) => started,
        Err(e) => return e,
    };
    let size = admitted.size_bytes;
    let session = match (started.session, started.path) {
        // The owner published these bytes for this key already (a retry after a lost answer).
        (_, Some(path)) => {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return pushed(args, &admitted.name, &admitted.sha256, size, path);
        }
        (Some(session), None) => session,
        (None, None) => {
            return err(
                ErrorCode::Internal,
                "internal",
                "the other machine answered something else",
                false,
            );
        }
    };
    let file = Arc::new(admitted.file);
    let mut offset = 0u64;
    let mut done: Option<ArtifactPutProgress> = None;
    while offset < size {
        let len = u64::from(ARTIFACT_CHUNK_BYTES).min(size - offset) as usize;
        let handle = file.clone();
        let bytes = match tokio::task::spawn_blocking(move || read_at(&handle, offset, len)).await {
            Ok(Ok(bytes)) if bytes.len() == len => bytes,
            Ok(Ok(_)) => return changed(),
            _ => {
                return err(
                    ErrorCode::Unavailable,
                    "unreadable",
                    "the file could not be read",
                    true,
                );
            }
        };
        let last = offset + len as u64 == size;
        let progress: ArtifactPutProgress = match call(
            host,
            &mut client,
            PeerRpcBody::ArtifactPutChunk {
                session: session.clone(),
                offset,
                data: base64::engine::general_purpose::STANDARD.encode(&bytes),
                last,
            },
        )
        .await
        .and_then(decode)
        {
            Ok(progress) => progress,
            Err(e) => return e,
        };
        offset += len as u64;
        if last {
            done = Some(progress);
        }
    }
    let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
    let Some(ArtifactPutProgress {
        path: Some(path), ..
    }) = done
    else {
        return err(
            ErrorCode::Internal,
            "internal",
            "the other machine did not keep the file",
            true,
        );
    };
    pushed(args, &admitted.name, &admitted.sha256, size, path)
}

/// The answer of a push whose file is at `path` on the other machine.
fn pushed(
    args: &ArtifactPushArgs,
    local_name: &str,
    sha256: &str,
    size: u64,
    path: String,
) -> SurfaceResult {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(local_name)
        .to_owned();
    SurfaceResult::ok(json!({
        "path": path,
        "name": name,
        "sizeBytes": size,
        "sha256": sha256,
        "host": args.host,
        "threadId": args.thread_id,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_names_are_one_plain_component() {
        for good in ["build.log", "a b.tar.gz", "x"] {
            assert!(valid_artifact_name(good), "{good}");
        }
        for bad in [
            "",
            ".",
            "..",
            ".hidden",
            "a/b",
            "a\\b",
            "C:x",
            " lead",
            "tab\t",
            &"n".repeat(256),
        ] {
            assert!(!valid_artifact_name(bad), "{bad:?}");
        }
        assert_eq!(numbered("log.txt", 2), "log-2.txt");
        assert_eq!(numbered("archive.tar.gz", 3), "archive.tar-3.gz");
        assert_eq!(numbered("README", 2), "README-2");
    }

    #[test]
    fn publishing_never_replaces_and_the_same_bytes_answer_the_file_there() {
        let dir = tempfile::tempdir().unwrap();
        let thread = ThreadId::new("thr_pub");
        let folder = Folder::artifacts(dir.path(), &thread).unwrap();
        let put = |part: &str, bytes: &[u8]| {
            let mut file = folder.create_new(part).unwrap();
            file.write_all(bytes).unwrap();
            let digest: String = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(
                handle_digest(&file, bytes.len() as u64).unwrap(),
                Some(digest.clone())
            );
            folder.publish(&file, part, "out.log", &digest).unwrap()
        };
        assert_eq!(put(".p1", b"one"), "out.log");
        assert_eq!(
            put(".p2", b"two"),
            "out-2.log",
            "another file under the name"
        );
        assert_eq!(put(".p3", b"one"), "out.log", "the same bytes");
        let names: Vec<String> = std::fs::read_dir(&folder.path)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !names.iter().any(|n| n.starts_with(".p")),
            "parts removed: {names:?}"
        );
        assert_eq!(std::fs::read(folder.path.join("out.log")).unwrap(), b"one");
    }

    #[cfg(unix)]
    #[test]
    fn an_artifacts_folder_that_is_a_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let own = dir.path().join("threads").join("thr_link");
        std::fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(outside.path(), own.join("artifacts")).unwrap();
        assert!(Folder::artifacts(dir.path(), &ThreadId::new("thr_link")).is_err());
    }

    /// PR 4 review r1: a link at the thread's folder (or above) never leads a write elsewhere.
    #[cfg(unix)]
    #[test]
    fn a_thread_folder_that_is_a_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("threads")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("threads/thr_swapped")).unwrap();
        assert!(Folder::artifacts(dir.path(), &ThreadId::new("thr_swapped")).is_err());
        assert!(
            !outside.path().join("artifacts").exists(),
            "nothing made there"
        );
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), other.path().join("threads")).unwrap();
        assert!(Folder::artifacts(other.path(), &ThreadId::new("thr_any")).is_err());
        assert!(
            !outside.path().join("thr_any").exists(),
            "nothing made there"
        );
    }

    /// PR 4 review r1: the published entry is the file that was hashed; a part swapped for a link
    /// (or another file) before publishing is refused and nothing is published.
    #[cfg(unix)]
    #[test]
    fn a_part_swapped_before_publishing_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder::artifacts(dir.path(), &ThreadId::new("thr_swap")).unwrap();
        let mut file = folder.create_new(".part").unwrap();
        file.write_all(b"checked bytes").unwrap();
        let digest = handle_digest(&file, 13).unwrap().unwrap();
        let elsewhere = dir.path().join("secret.txt");
        std::fs::write(&elsewhere, b"other").unwrap();
        std::fs::remove_file(folder.path.join(".part")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, folder.path.join(".part")).unwrap();
        assert!(folder.publish(&file, ".part", "out.log", &digest).is_err());
        assert!(
            std::fs::symlink_metadata(folder.path.join("out.log")).is_err(),
            "nothing published"
        );
        // The refusal removed the swapped entry; another plain file under the part's name is
        // refused the same way.
        assert!(std::fs::symlink_metadata(folder.path.join(".part")).is_err());
        std::fs::write(folder.path.join(".part"), b"checked bytes").unwrap();
        assert!(folder.publish(&file, ".part", "out.log", &digest).is_err());
        assert!(std::fs::symlink_metadata(folder.path.join("out.log")).is_err());
    }

    /// PR 4 review r1: a keyed transfer is reserved with its arguments and the bytes it moves; a
    /// retry with other arguments, or of a file that now holds other bytes, is refused.
    #[tokio::test]
    async fn a_transfer_key_is_reserved_with_its_arguments_and_bytes() {
        let (host, _dir) = crate::core::bot_work_kind_tests::make_host().await;
        let caller = Caller {
            thread_id: ThreadId::new("thr_keys"),
            run_id: RunId::new("run-keys"),
            process_generation: 1,
            kind: ThreadKind::User,
        };
        let reason = |answer: SurfaceResult| match answer {
            SurfaceResult::Error { error } => error.reason,
            other => panic!("expected a refusal, got {other:?}"),
        };
        let sent = SentLaunch::check_in(&host, "push", &caller, Some("k"), "args-1".into())
            .unwrap()
            .unwrap();
        sent.reserve(&host).unwrap();
        sent.pin_digest(&host, &"a".repeat(64)).unwrap();
        // The first attempt failed after the reservation: the key keeps its arguments and bytes.
        drop(sent);
        let Err(other) = SentLaunch::check_in(&host, "push", &caller, Some("k"), "args-2".into())
        else {
            panic!("other arguments under the key");
        };
        assert_eq!(reason(other), "idempotency_mismatch");
        let again = SentLaunch::check_in(&host, "push", &caller, Some("k"), "args-1".into())
            .unwrap()
            .unwrap();
        again.pin_digest(&host, &"a".repeat(64)).unwrap();
        assert_eq!(
            reason(again.pin_digest(&host, &"b".repeat(64)).unwrap_err()),
            "idempotency_conflict"
        );
        // Pull keys are their own.
        assert!(SentLaunch::check_in(&host, "pull", &caller, Some("k"), "args-2".into()).is_ok());
    }

    #[test]
    fn a_read_session_reads_its_pinned_handle_and_sessions_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.bin");
        std::fs::write(&path, b"original bytes").unwrap();
        let sessions = Sessions::default();
        let id = sessions
            .open_read("peer-a", std::fs::File::open(&path).unwrap(), 14)
            .unwrap();
        // The path now names other bytes of the same size: the session still reads the first.
        let swap = dir.path().join("swap.bin");
        std::fs::write(&swap, b"replaced bytes").unwrap();
        std::fs::rename(&swap, &path).unwrap();
        let (file, size) = sessions.read_handle("peer-a", &id).unwrap();
        assert_eq!(read_at(&file, 0, size as usize).unwrap(), b"original bytes");
        assert!(
            sessions.read_handle("peer-b", &id).is_none(),
            "another peer's session"
        );
        // Four per peer: a fifth waits; idle ones end.
        for _ in 0..3 {
            sessions
                .open_read("peer-a", std::fs::File::open(&path).unwrap(), 14)
                .unwrap();
        }
        assert!(
            sessions
                .open_read("peer-a", std::fs::File::open(&path).unwrap(), 14)
                .is_none()
        );
        assert!(
            sessions
                .open_read("peer-b", std::fs::File::open(&path).unwrap(), 14)
                .is_some()
        );
        sessions.age_for_tests(READ_IDLE + Duration::from_secs(1));
        assert!(
            sessions
                .open_read("peer-a", std::fs::File::open(&path).unwrap(), 14)
                .is_some()
        );
        assert_eq!(sessions.reads(), 1);
    }

    #[test]
    fn an_ended_put_session_removes_its_part() {
        let dir = tempfile::tempdir().unwrap();
        let thread = ThreadId::new("thr_put");
        let sessions = Sessions::default();
        let open = |n: usize| {
            let folder = Folder::artifacts(dir.path(), &thread).unwrap();
            let part = format!("{PUT_PART_PREFIX}{n}");
            let file = folder.create_new(&part).unwrap();
            sessions.open_put(
                "peer-a",
                PutSession {
                    folder,
                    part,
                    file,
                    name: "x.bin".into(),
                    size: 1,
                    sha256: "0".repeat(64),
                    received: 0,
                    published: false,
                    receipt_key: format!("peer-a:thr_put:k{n}"),
                },
            )
        };
        let first = open(1).unwrap();
        open(2).unwrap();
        assert!(open(3).is_none(), "two per peer");
        let parts = || {
            std::fs::read_dir(dir.path().join("threads/thr_put/artifacts"))
                .unwrap()
                .count()
        };
        // The refused third session's part went with it.
        assert_eq!(parts(), 2);
        sessions.end_put(&first);
        assert_eq!(parts(), 1);
        sessions.age_for_tests(PUT_IDLE + Duration::from_secs(1));
        assert!(open(4).is_some(), "an idle session made room");
        assert_eq!(sessions.puts(), 1);
        assert_eq!(parts(), 1, "the idle session's part is removed");
    }

    /// PR 4 review r2: a digest pin that could not be written is taken back, so a retry pins again
    /// (never a pin only in memory that a restart would lose).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_pin_that_cannot_be_written_is_taken_back() {
        use std::os::unix::fs::PermissionsExt;
        let (host, dir) = crate::core::bot_work_kind_tests::make_host().await;
        let caller = Caller {
            thread_id: ThreadId::new("thr_pin"),
            run_id: RunId::new("run-pin"),
            process_generation: 1,
            kind: ThreadKind::User,
        };
        let sent = SentLaunch::check_in(&host, "pull", &caller, Some("k"), "args".into())
            .unwrap()
            .unwrap();
        sent.reserve(&host).unwrap();
        let state_dir = dir.path().join("remote-dispatch");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let refused = sent.pin_digest(&host, &"a".repeat(64));
        std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(refused.is_err(), "the pin was not written");
        let pinned = host
            .inner
            .remote_dispatch
            .state
            .lock()
            .unwrap()
            .persisted
            .launch_receipts
            .get("pull:thr_pin:k")
            .and_then(|r| r.attachments.clone());
        assert_eq!(pinned, None, "nothing pinned in memory either");
        sent.pin_digest(&host, &"b".repeat(64)).unwrap();
    }
}
