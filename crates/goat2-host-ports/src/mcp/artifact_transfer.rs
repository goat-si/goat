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

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::ThreadId;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::api::{ErrorCode, SurfaceResult};
use crate::util::new_id;
#[cfg(unix)]
use std::ffi::OsStr;
use std::io::{self, Read};

pub mod protocol;

/// The largest artifact either way.
pub const ARTIFACT_MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// A read session unused this long ends (its handle closes).
pub const READ_IDLE: Duration = Duration::from_secs(2 * 60);
pub const READS_PER_PEER: usize = 4;
pub const READS_PER_HOST: usize = 16;
/// A put session unused this long ends and its part is removed.
pub const PUT_IDLE: Duration = Duration::from_secs(60);
pub const PUTS_PER_PEER: usize = 2;
pub const PUTS_PER_HOST: usize = 4;
/// A write never leaves its volume with less than this free.
pub const KEEP_FREE_BYTES: u64 = 10 * 1024 * 1024 * 1024;
/// Leftover parts older than this are removed when their folder is next used.
pub const PULL_PART_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
pub const PUT_PART_MAX_AGE: Duration = Duration::from_secs(60 * 60);
pub const PUT_PART_PREFIX: &str = ".agent-put-";

pub fn err(
    code: ErrorCode,
    reason: &str,
    message: impl Into<String>,
    retryable: bool,
) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, retryable)
}

pub fn ok(value: impl Serialize) -> SurfaceResult {
    match serde_json::to_value(value) {
        Ok(value) => SurfaceResult::ok(value),
        Err(_) => err(ErrorCode::Internal, "internal", "invalid answer", false),
    }
}

pub fn busy() -> SurfaceResult {
    err(
        ErrorCode::ResourceExhausted,
        "busy",
        "this machine is moving other artifacts; try again in a moment",
        true,
    )
}

pub fn session_gone() -> SurfaceResult {
    err(
        ErrorCode::NotFound,
        "artifact_session_gone",
        "the transfer ended on the other machine; call again to continue",
        true,
    )
}

pub fn changed() -> SurfaceResult {
    err(
        ErrorCode::FailedPrecondition,
        "artifact_changed",
        "the file changed while it was copied; nothing was kept, call again to copy it as it is now",
        true,
    )
}

pub fn storage(error: impl std::fmt::Display) -> SurfaceResult {
    tracing::warn!(%error, "artifact storage");
    err(
        ErrorCode::Internal,
        "internal",
        "the artifacts folder could not be written",
        true,
    )
}

pub fn valid_sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// One path component: no separators, not `.`/`..`, no control characters, not hidden, at most
/// 255 characters.
pub fn valid_artifact_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
        && name.trim() == name
}

/// `name` with `-n` before its extension (`log.txt` -> `log-2.txt`).
pub fn numbered(name: &str, n: u32) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}-{n}.{ext}"),
        _ => format!("{name}-{n}"),
    }
}

/// The volume holding `dir` keeps [KEEP_FREE_BYTES] after `bytes` more (unknown: allowed).
pub fn room_for(dir: &Path, bytes: u64) -> bool {
    crate::worktree::space::disk_space(dir)
        .is_none_or(|space| space.available >= bytes.saturating_add(KEEP_FREE_BYTES))
}

pub fn disk_full() -> SurfaceResult {
    err(
        ErrorCode::ResourceExhausted,
        "disk_full",
        "the machine would keep less than 10 GiB free; nothing was copied",
        false,
    )
}

/// A thread's `artifacts/` folder, opened without following links.
pub struct Folder {
    pub path: PathBuf,
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
}

impl Folder {
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            path: self.path.clone(),
            #[cfg(unix)]
            fd: self.fd.try_clone()?,
        })
    }

    /// `<data>/threads/<thread>/artifacts` (made when missing). Walked from the data folder one
    /// component at a time without following links (Unix), so a link at `threads`, the thread's
    /// folder or `artifacts` is refused and can never lead the write elsewhere (PR 4 review r1).
    pub fn artifacts(data_dir: &Path, thread: &ThreadId) -> io::Result<Self> {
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
    pub fn display(&self, name: &str) -> String {
        crate::assets::agent_files::strip_verbatim(&self.path.join(name).to_string_lossy())
    }

    #[cfg(not(unix))]
    pub fn plain_file(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.path.join(name);
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::other("not a plain file"));
        }
        Ok(path)
    }

    /// A new part for reading and writing (its creator hashes it through this handle).
    pub fn create_new(&self, name: &str) -> io::Result<std::fs::File> {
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
    pub fn open_rw(&self, name: &str) -> io::Result<std::fs::File> {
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

    pub fn open_read(&self, name: &str) -> io::Result<std::fs::File> {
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
    pub fn link(&self, from: &str, to: &str) -> io::Result<()> {
        #[cfg(unix)]
        {
            crate::files::anchored::link_at(&self.fd, OsStr::new(from), OsStr::new(to))
        }
        #[cfg(not(unix))]
        {
            std::fs::hard_link(self.plain_file(from)?, self.path.join(to))
        }
    }

    pub fn remove(&self, name: &str) {
        #[cfg(unix)]
        let _ = crate::files::anchored::unlink_at(&self.fd, OsStr::new(name));
        #[cfg(not(unix))]
        let _ = self.plain_file(name).and_then(std::fs::remove_file);
    }

    /// Removes this folder's parts named `prefix...` (and ending `suffix`) older than `age`.
    pub fn sweep(&self, prefix: &str, suffix: &str, age: Duration) {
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
    pub fn digest(&self, name: &str) -> io::Result<String> {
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
    pub fn publish(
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
    pub fn link_handle(&self, handle: &std::fs::File, part: &str, to: &str) -> io::Result<()> {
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
    pub fn holds(&self, handle: &std::fs::File, name: &str) -> io::Result<bool> {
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
pub fn windows_file_id(file: &std::fs::File) -> io::Result<(u32, u64)> {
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
pub fn handle_digest(handle: &std::fs::File, size: u64) -> io::Result<Option<String>> {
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
pub fn read_at(file: &std::fs::File, offset: u64, len: usize) -> io::Result<Vec<u8>> {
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

pub struct ReadSession {
    peer: String,
    file: Arc<std::fs::File>,
    size: u64,
    used: std::time::Instant,
}

pub struct PutSession {
    pub folder: Folder,
    pub part: String,
    pub file: std::fs::File,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub received: u64,
    pub published: bool,
    /// Where the published file is recorded for its key (`artifact_puts`).
    pub receipt_key: String,
}

impl Drop for PutSession {
    fn drop(&mut self) {
        if !self.published {
            self.folder.remove(&self.part);
        }
    }
}

pub struct PutSlot {
    peer: String,
    session: Arc<tokio::sync::Mutex<PutSession>>,
    used: std::time::Instant,
}

/// The owner's artifact sessions.
#[derive(Default)]
pub struct Sessions {
    reads: Mutex<HashMap<String, ReadSession>>,
    puts: Mutex<HashMap<String, PutSlot>>,
    /// A task ends idle put sessions (and removes their parts) while any is open.
    pub reaper: std::sync::atomic::AtomicBool,
}

impl Sessions {
    pub fn open_read(&self, peer: &str, file: std::fs::File, size: u64) -> Option<String> {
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

    pub fn read_handle(&self, peer: &str, id: &str) -> Option<(Arc<std::fs::File>, u64)> {
        let mut reads = self.reads.lock().unwrap_or_else(|p| p.into_inner());
        reads.retain(|_, s| s.used.elapsed() < READ_IDLE);
        let session = reads.get_mut(id).filter(|s| s.peer == peer)?;
        session.used = std::time::Instant::now();
        Some((session.file.clone(), session.size))
    }

    /// The caller has read session `id` to its end: it closes (a retry opens it again).
    pub fn end_read(&self, id: &str) {
        let ended = self
            .reads
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        drop(ended);
    }

    /// Reads open now (tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn reads(&self) -> usize {
        self.reads.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    pub fn open_put(&self, peer: &str, session: PutSession) -> Option<String> {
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

    pub fn put(&self, peer: &str, id: &str) -> Option<Arc<tokio::sync::Mutex<PutSession>>> {
        let mut puts = self.puts.lock().unwrap_or_else(|p| p.into_inner());
        puts.retain(|_, s| s.used.elapsed() < PUT_IDLE);
        let slot = puts.get_mut(id).filter(|s| s.peer == peer)?;
        slot.used = std::time::Instant::now();
        Some(slot.session.clone())
    }

    pub fn end_put(&self, id: &str) {
        let ended = self
            .puts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        drop(ended);
    }

    /// Ends idle put sessions; answers how many stay open.
    pub fn reap_puts(&self) -> usize {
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

    /// Whether any put session is currently open.
    pub fn has_open_puts(&self) -> bool {
        !self
            .puts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_empty()
    }

    /// Puts open now (tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn puts(&self) -> usize {
        self.puts.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    /// Tests only: every session was last used `ago` (an abandoned transfer, without waiting).
    #[cfg(any(test, feature = "test-support"))]
    pub fn age_for_tests(&self, ago: Duration) {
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
