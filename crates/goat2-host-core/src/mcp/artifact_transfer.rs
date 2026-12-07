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
    /// `<data>/threads/<thread>/artifacts` (made when missing). A link anywhere on the way, or in
    /// place of `artifacts`, is refused.
    fn artifacts(data_dir: &Path, thread: &ThreadId) -> io::Result<Self> {
        let own = data_dir.join("threads").join(thread.as_str());
        std::fs::create_dir_all(&own)?;
        let own_real = std::fs::canonicalize(&own)?;
        #[cfg(unix)]
        {
            use crate::files::anchored;
            let root = anchored::open_root(&own_real)?;
            let name = OsStr::new("artifacts");
            let fd = match anchored::open_dir_at(&root, name) {
                Ok(fd) => fd,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    match anchored::mkdir_at(&root, name) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(e),
                    }
                    anchored::open_dir_at(&root, name)?
                }
                Err(e) => return Err(e),
            };
            Ok(Self {
                path: own_real.join("artifacts"),
                fd,
            })
        }
        #[cfg(not(unix))]
        {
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

    fn create_new(&self, name: &str) -> io::Result<std::fs::File> {
        #[cfg(unix)]
        {
            crate::files::anchored::create_new_at(&self.fd, OsStr::new(name), 0o600)
        }
        #[cfg(not(unix))]
        {
            std::fs::OpenOptions::new()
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

    /// Publishes `part` under `name` (or `name-N` when another file holds it; the same digest
    /// answers that file) and removes the part. Answers the published name.
    fn publish(&self, part: &str, name: &str, sha256: &str) -> io::Result<String> {
        for n in 1..=100 {
            let candidate = if n == 1 {
                name.to_owned()
            } else {
                numbered(name, n)
            };
            match self.link(part, &candidate) {
                Ok(()) => {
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
    hasher: Sha256,
    published: bool,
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
    if !valid_artifact_name(&name) || !valid_sha(&sha256) {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid artifact name or digest",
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
        hasher: Sha256::new(),
        published: false,
    };
    match host
        .inner
        .remote_dispatch
        .artifacts
        .open_put(&peer.node_id, session)
    {
        Some(session) => ok(ArtifactPutStarted { session }),
        None => busy(),
    }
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
    s.hasher.update(&bytes);
    s.received += bytes.len() as u64;
    if !last {
        return ok(ArtifactPutProgress {
            received: s.received,
            path: None,
            sha256: None,
        });
    }
    let digest: String = std::mem::take(&mut s.hasher)
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if s.received != s.size || digest != s.sha256 {
        return refuse(changed());
    }
    if let Err(e) = s.file.sync_all() {
        return refuse(storage(e));
    }
    let published = s.folder.publish(&s.part, &s.name, &s.sha256);
    match published {
        Ok(name) => {
            s.published = true;
            let answer = ArtifactPutProgress {
                received: s.received,
                path: Some(s.folder.display(&name)),
                sha256: Some(s.sha256.clone()),
            };
            drop(s);
            sessions.end_put(&id);
            ok(answer)
        }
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
    let result = pull_inner(host, caller, &peer_host, &args).await;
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
) -> SurfaceResult {
    let mut client = match artifacts_client(host, peer_host).await {
        Ok(client) => client,
        Err(e) => return e,
    };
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
    drop(file);
    let sha = opened.sha256.clone();
    let published = tokio::task::spawn_blocking(move || {
        if folder.digest(&part)? != sha {
            folder.remove(&part);
            return Ok(None);
        }
        let name = folder.publish(&part, &name, &sha)?;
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
    let result = push_inner(host, caller, &peer_host, &args).await;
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
        },
    )
    .await
    .and_then(decode)
    {
        Ok(started) => started,
        Err(e) => return e,
    };
    let size = admitted.size_bytes;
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
                session: started.session.clone(),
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
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&admitted.name)
        .to_owned();
    SurfaceResult::ok(json!({
        "path": path,
        "name": name,
        "sizeBytes": size,
        "sha256": admitted.sha256,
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
            folder.create_new(part).unwrap().write_all(bytes).unwrap();
            let digest: String = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            folder.publish(part, "out.log", &digest).unwrap()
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
                    hasher: Sha256::new(),
                    published: false,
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
}
