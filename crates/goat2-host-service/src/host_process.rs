//! The host-process helpers of `goat2-host`'s `server.rs` (PART_HOT Wave 2, W2-service): the
//! `host.json` record and its private writes, the identity-checked local connection, stop, status
//! and the service probes (`service_host`, `ensure_host_absent`, `request_stop_expecting`,
//! `service_stopping`, `service_busy_threads`, `process_gone`). `goat2_host::server` re-exports
//! them at their old paths; the server itself (start, bind, the routes) stays in the facade.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_host_kit::staging::make_staging_private;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::HostOwner;

/// `<dataDir>/host.json`, mode 0600.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostJson {
    pub pid: u32,
    /// The host's own process group.
    pub pgid: i32,
    pub port: u16,
    pub generation: u64,
    /// The UI token of this server start (always written; the file is mode 0600). An app that
    /// attaches reads it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The desktop tab relay credential of this server start (P3-S): Electron main reads it here
    /// to attach as the screen relay. Like the token, only ever in this mode-0600 file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_relay_credential: Option<String>,
    /// Random per start. `/health` answers it, so a client can tell this server from anything
    /// else listening on the port.
    #[serde(default)]
    pub instance: String,
    /// `app` (the desktop app started it and stops it on quit) or `service`.
    #[serde(default)]
    pub owner: HostOwner,
    /// [version] of the running binary; the app compares it with the host it ships.
    #[serde(default)]
    pub version: String,
    /// The host's own group identity (leader start time + executable), checked before a later
    /// start signals that group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// Engine process groups alive at the last write, with their identity; the next start kills
    /// a group only if its leader still has exactly this identity.
    #[serde(default)]
    pub engine_groups: Vec<GroupRecord>,
    /// The desktop app install that started this host (`GOAT2_APP_OWNER_ID`); app-owned only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
    /// When this server start took the store lock (Unix ms).
    #[serde(default)]
    pub started_at_ms: u64,
    /// The data dir this host serves (absolute).
    #[serde(default)]
    pub data_dir: String,
}

/// Debug never prints the two secrets (the UI token and the relay credential), only whether
/// they are set; StartError::AlreadyRunning's Debug goes through this.
impl std::fmt::Debug for HostJson {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let secret = |s: &Option<String>| if s.is_some() { "<redacted>" } else { "<none>" };
        f.debug_struct("HostJson")
            .field("pid", &self.pid)
            .field("pgid", &self.pgid)
            .field("port", &self.port)
            .field("generation", &self.generation)
            .field("token", &secret(&self.token))
            .field(
                "screen_relay_credential",
                &secret(&self.screen_relay_credential),
            )
            .field("instance", &self.instance)
            .field("owner", &self.owner)
            .field("version", &self.version)
            .field("identity", &self.identity)
            .field("engine_groups", &self.engine_groups)
            .field("owner_id", &self.owner_id)
            .field("started_at_ms", &self.started_at_ms)
            .field("data_dir", &self.data_dir)
            .finish()
    }
}

/// A process group and the identity of its leader when it was recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRecord {
    pub pgid: i32,
    /// `ps -o lstart= -o comm=` of the leader: start time and executable. A reused group id
    /// has a different start time.
    pub identity: String,
}

/// Engine-group snapshots for `host.json`. Each snapshot is numbered by the host core when it is
/// taken (Host::on_engine_groups, under the lock the groups are read under); a writer
/// whose snapshot is older than the one already written drops it, so a late writer never removes
/// a live engine group from `host.json`.
pub struct HostJsonSnapshots {
    path: PathBuf,
    /// (current record, newest snapshot written, closed by shutdown)
    state: Mutex<(HostJson, u64, bool)>,
}

impl HostJsonSnapshots {
    pub fn new(path: PathBuf, base: HostJson) -> Self {
        Self {
            path,
            state: Mutex::new((base, 0, false)),
        }
    }

    /// Write snapshot `seq` unless a newer one is already written. Returns whether it wrote. A
    /// failed write changes nothing, so a later snapshot (or this one's older sibling, which is
    /// still newer than the file) is written in its place. Nothing is written after [Self::close].
    pub fn write(&self, seq: u64, groups: Vec<GroupRecord>) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        let (json, written, closed) = &mut *guard;
        if *closed || seq <= *written {
            return false;
        }
        let next = HostJson {
            engine_groups: groups,
            ..json.clone()
        };
        match write_host_json(&self.path, &next) {
            Ok(()) => {
                *json = next;
                *written = seq;
                true
            }
            Err(err) => {
                tracing::warn!(%err, seq, "host.json engine groups not written");
                false
            }
        }
    }

    /// Shutdown: stop publishing and remove our record, under the same lock as [Self::write], so a
    /// snapshot thread that finishes late cannot bring `host.json` back. A record another host
    /// wrote (other instance) is left alone.
    pub fn close(&self) {
        let mut guard = self.state.lock().expect("host.json");
        let (json, _, closed) = &mut *guard;
        *closed = true;
        if read_host_json(&self.path).is_some_and(|h| h.instance == json.instance) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// Rewrite `owner` (detach: the app no longer stops this host). Refused after [Self::close].
    pub fn set_owner(&self, owner: HostOwner) -> Result<(), String> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "host.json state is poisoned".to_owned())?;
        let (json, _, closed) = &mut *guard;
        if *closed {
            return Err("the host is shutting down".into());
        }
        let next = HostJson {
            owner,
            ..json.clone()
        };
        write_host_json(&self.path, &next).map_err(|e| format!("host.json: {e}"))?;
        *json = next;
        Ok(())
    }
}

/// `<dataDir>/host.json`, when present and readable.
pub fn read_host_json(path: &Path) -> Option<HostJson> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// A new folder only this user can enter, beside `path` (a fresh, uniquely named one for every
/// write: never one another account could have prepared). Files created in it cannot be opened by
/// anyone else from the moment they exist, whatever the data dir's mode or inheritable ACLs allow.
pub fn private_staging_dir(path: &Path) -> std::io::Result<PathBuf> {
    // Resolved once: the checks below and the staging folder all use the real directory, never a
    // symlink to it (metadata would follow the link while the ACL listing would not).
    let parent = &std::fs::canonicalize(
        path.parent()
            .ok_or_else(|| std::io::Error::other("host.json has no parent folder"))?,
    )?;
    // The data dir must be this user's alone to change: otherwise another account could swap the
    // staging folder between its creation and the token write.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(parent)?;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if meta.uid() != me || meta.mode() & 0o022 != 0 {
            return Err(std::io::Error::other(format!(
                "{} must be owned by this user and not writable by others to hold host.json",
                parent.display()
            )));
        }
    }
    // macOS ACLs sit beside the mode bits: an entry letting anyone else add, delete or replace
    // entries in the data dir is refused too.
    #[cfg(target_os = "macos")]
    if let Some(entry) = foreign_write_acl(parent)? {
        return Err(std::io::Error::other(format!(
            "{} has an ACL entry letting others change it ({entry}); remove it (chmod -N) to hold host.json",
            parent.display()
        )));
    }
    let dir = parent.join(format!(".host-json-{}", uuid::Uuid::new_v4().simple()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        // create, never reuse: fails if anything already has this name.
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir(&dir)?;
    let private = make_staging_private(&dir);
    if let Err(e) = private {
        let _ = std::fs::remove_dir(&dir);
        return Err(e);
    }
    Ok(dir)
}

/// std `output()` for a command whose stdio the caller left unset: its defaults (stdin null, stdout
/// and stderr piped), spawned under the host's spawn lock (goat2_engine_api::spawn_guard), waited
/// outside it.
#[cfg(all(unix, not(target_os = "linux")))]
fn locked_output(cmd: &mut std::process::Command) -> std::io::Result<std::process::Output> {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())?.wait_with_output()
}

/// The first ACL entry on `dir` that lets someone other than this user change its entries.
#[cfg(target_os = "macos")]
fn foreign_write_acl(dir: &Path) -> std::io::Result<Option<String>> {
    const CHANGE: [&str; 10] = [
        "add_file",
        "add_subdirectory",
        "delete_child",
        "delete",
        "write",
        "append",
        "writeattr",
        "writeextattr",
        "writesecurity",
        "chown",
    ];
    let me = locked_output(std::process::Command::new("/usr/bin/id").arg("-un"))?;
    let me = format!("user:{}", String::from_utf8_lossy(&me.stdout).trim());
    let out = locked_output(std::process::Command::new("/bin/ls").arg("-led").arg(dir))?;
    if !out.status.success() {
        return Err(std::io::Error::other("ls -led on the data dir failed"));
    }
    // Entry lines: " 0: group:everyone allow add_file,delete_child", inherited ones
    // " 0: group:everyone inherited allow add_file,...".
    for line in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
        let Some((_, rest)) = line.trim().split_once(": ") else {
            continue;
        };
        let mut words = rest.split_whitespace().filter(|w| *w != "inherited");
        let (Some(who), Some(kind), Some(perms)) = (words.next(), words.next(), words.next())
        else {
            continue;
        };
        if kind == "allow" && who != me && perms.split(',').any(|p| CHANGE.contains(&p)) {
            return Ok(Some(rest.to_owned()));
        }
    }
    Ok(None)
}

pub fn write_host_json(path: &Path, value: &HostJson) -> std::io::Result<()> {
    use std::io::Write;
    let body = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    // Staged inside a new folder only this user can enter, then renamed into place (same folder
    // tree, so the rename is atomic): the token is never in a file another user could have opened.
    let dir = private_staging_dir(path)?;
    let tmp = dir.join("host.json");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options.open(&tmp).and_then(|mut f| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(&body)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    let _ = std::fs::remove_dir(&dir);
    result
}

/// One HTTP/1.0 request to 127.0.0.1 (std only, 2 s timeouts): status code and JSON body.
pub fn local_request(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
) -> Option<(u16, serde_json::Value)> {
    use std::io::{Read, Write};
    // One deadline for the whole exchange (a per-read timeout lets a slow server stretch it).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let left = || deadline.checked_duration_since(std::time::Instant::now());
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = std::net::TcpStream::connect_timeout(&addr, left()?).ok()?;
    stream.set_write_timeout(Some(left()?)).ok()?;
    let auth = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
    let request =
        format!("{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n{auth}Content-Length: 0\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        stream.set_read_timeout(Some(left()?)).ok()?;
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                response.extend_from_slice(&buf[..n]);
                if response.len() > 64 * 1024 {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
    let text = String::from_utf8_lossy(&response);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    Some((
        status,
        serde_json::from_str(body).unwrap_or(serde_json::Value::Null),
    ))
}

/// `GET /health` body when it answers 200.
pub fn get_health(port: u16) -> Option<serde_json::Value> {
    match local_request(port, "GET", "/health", None)? {
        (200, body) => Some(body),
        _ => None,
    }
}

/// One keep-alive HTTP/1.1 connection to 127.0.0.1 with one overall deadline: requests sent on
/// it reach the same peer, so a check and the request it authorizes cannot be split across two
/// servers. Responses must carry Content-Length (axum's do).
struct LocalConn {
    stream: std::net::TcpStream,
    deadline: std::time::Instant,
    buf: Vec<u8>,
}

impl LocalConn {
    fn open(port: u16, budget: std::time::Duration) -> Option<Self> {
        let deadline = std::time::Instant::now() + budget;
        let left = deadline.checked_duration_since(std::time::Instant::now())?;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = std::net::TcpStream::connect_timeout(&addr, left).ok()?;
        Some(Self {
            stream,
            deadline,
            buf: Vec::new(),
        })
    }

    fn left(&self) -> Option<std::time::Duration> {
        self.deadline
            .checked_duration_since(std::time::Instant::now())
            .filter(|d| !d.is_zero())
    }

    /// Sends one request and reads its whole response; None when the peer closes or the deadline
    /// passes (the caller fails closed).
    fn request(
        &mut self,
        method: &str,
        path: &str,
        token: Option<&str>,
    ) -> Option<(u16, serde_json::Value)> {
        use std::io::{Read, Write};
        let auth = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Content-Length: 0\r\nConnection: keep-alive\r\n\r\n"
        );
        self.stream.set_write_timeout(Some(self.left()?)).ok()?;
        self.stream.write_all(request.as_bytes()).ok()?;
        let mut chunk = [0u8; 4096];
        let head_end = loop {
            if let Some(i) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            if self.buf.len() > 64 * 1024 {
                return None;
            }
            self.stream.set_read_timeout(Some(self.left()?)).ok()?;
            match self.stream.read(&mut chunk) {
                Ok(0) | Err(_) => return None,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&self.buf[..head_end]).into_owned();
        let status: u16 = head
            .lines()
            .next()?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        let length: usize = head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse().ok())?
            })
            .unwrap_or(0);
        let total = head_end + 4 + length;
        if total > 64 * 1024 {
            return None;
        }
        while self.buf.len() < total {
            self.stream.set_read_timeout(Some(self.left()?)).ok()?;
            match self.stream.read(&mut chunk) {
                Ok(0) | Err(_) => return None,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
            }
        }
        let body: Vec<u8> = self.buf.drain(..total).skip(head_end + 4).collect();
        Some((
            status,
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
        ))
    }
}

/// Whether `pid` is gone (unix: kill(pid, 0) says ESRCH). None where this cannot be told.
pub fn process_gone(pid: u32) -> Option<bool> {
    #[cfg(unix)]
    {
        // SAFETY: kill with signal 0 only checks that the pid exists.
        let rc = unsafe { libc::kill(pid as i32, 0) };
        if rc != 0 {
            return Some(std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH));
        }
        // Exited but not yet reaped by its parent (a zombie, state Z): it has exited.
        // macOS and Linux read the state from the kernel (P4-B: no `ps` child per check).
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return crate::process_identity::zombie(pid);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let stat = locked_output(std::process::Command::new("ps").args([
                "-o",
                "stat=",
                "-p",
                &pid.to_string(),
            ]))
            .ok()?;
            Some(
                String::from_utf8_lossy(&stat.stdout)
                    .trim()
                    .starts_with('Z'),
            )
        }
    }
    // Windows: open the pid; an invalid pid is gone, an opened handle tells whether it exited, and
    // access denied (another account's process) cannot be told.
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{
            CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, WAIT_OBJECT_0,
        };
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        };
        // SAFETY: OpenProcess with a pid; a null handle means it could not be opened.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if handle.is_null() {
            // SAFETY: reads this thread's last error.
            let gone = unsafe { GetLastError() } == ERROR_INVALID_PARAMETER;
            return gone.then_some(true);
        }
        // SAFETY: a valid handle, closed once below.
        let exited = unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0;
        unsafe { CloseHandle(handle) };
        Some(exited)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        None
    }
}

/// Resident memory (bytes) summed per process group id, for the host's engine memory sampler:
/// what `ps -A -o pgid=,rss=` adds up, read from the kernel on macOS and Linux (P4-B: no `ps`
/// child per sample). `None` where the process table cannot be read (other platforms).
pub fn group_rss_snapshot() -> Option<std::collections::HashMap<u32, u64>> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    return crate::process_identity::group_rss();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    None
}

/// Identity of a process: its start time and executable, the text `ps -o lstart= -o comm=` prints
/// in locale C and UTC. `goat2_host::server::process_identity` records it in `host.json`
/// (`identity`, of the host's group leader); `None` when it cannot be read (no such process).
/// macOS and Linux read it from the kernel (P4-B: no `ps` child at start-up or on each engine
/// group write), byte for byte what `ps` prints, so records written by an older host still match.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn process_identity(pid: u32) -> Option<String> {
    let (started, comm) = crate::process_identity::read(pid)?;
    // `ps` pads lstart to its column (28 wide on macOS, 24 with procps), then one space, then comm.
    let width = if cfg!(target_os = "macos") { 28 } else { 24 };
    let line = format!(
        "{:<width$} {comm}",
        crate::process_identity::lstart_utc(started)
    );
    let line = line.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

/// Platforms without a kernel reader (Windows; no group-leader identity is compared there).
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn process_identity(_pid: u32) -> Option<String> {
    None
}

/// Whether the process that had `identity` as `pid` is gone. A pid can be reused by an unrelated
/// process after the recorded one exited; a live pid whose identity now reads differently is that
/// case, so it counts as gone. Without a recorded identity this is [process_gone].
pub fn process_gone_since(pid: u32, identity: Option<&str>) -> Option<bool> {
    let gone = process_gone(pid);
    if gone == Some(true) {
        return gone;
    }
    let Some(expected) = identity.filter(|s| !s.is_empty()) else {
        return gone;
    };
    match process_identity(pid) {
        Some(now) if now != expected => Some(true),
        Some(_) => Some(false),
        // It may have exited between the two probes.
        None => process_gone(pid),
    }
}

/// Whether the server a `host.json` record names is gone, its start time and executable included:
/// the record's identity is that of its process group leader, so it proves the pid only when the
/// host leads its own group (a service always does).
pub fn record_gone(record: &HostJson) -> bool {
    let identity = record
        .identity
        .as_deref()
        .filter(|_| i64::from(record.pgid) == i64::from(record.pid));
    process_gone_since(record.pid, identity) == Some(true)
}

/// A handle to a process, held before the stop is sent, so its exit can be waited on (Windows has
/// no pid probe that survives reuse).
#[cfg(windows)]
struct ProcessHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl ProcessHandle {
    fn open(pid: u32) -> Option<Self> {
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
        // SAFETY: OpenProcess with a pid; a null handle means it could not be opened.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        (!handle.is_null()).then_some(Self(handle))
    }

    /// True once the process has exited within `timeout`.
    fn wait(&self, timeout: std::time::Duration) -> bool {
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: a valid process handle owned by self.
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }
}

#[cfg(windows)]
impl Drop for ProcessHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenProcess and is closed once.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// `goat2-host stop`: ask the data dir's server to stop and wait until its process has exited
/// (15 s). One `host.json` read; on one connection, that record's server must answer /health as
/// itself (pid + instance) before its token is sent, on the same connection, to stop it. A record
/// whose server does not answer as itself is an error (exit 1) unless its process is gone.
pub fn request_stop(data_dir: &Path) -> Result<serde_json::Value, String> {
    request_stop_inner(data_dir, None, std::time::Duration::from_secs(15))
}

/// Read the activity count from the same verified service connection before asking to restart.
pub fn service_busy_threads(data_dir: &Path) -> Result<u64, String> {
    let record = read_host_json(&data_dir.join("host.json")).ok_or("no readable host record")?;
    if record.owner != HostOwner::Service
        || !crate::windows_system::same_data_dir(Some(&record.data_dir), data_dir)
    {
        return Err("host is not the service for this data directory".into());
    }
    let mut conn = LocalConn::open(record.port, std::time::Duration::from_secs(2))
        .ok_or("service is not answering")?;
    let valid = matches!(conn.request("GET", "/health", None),
        Some((200, ref h)) if h["instance"].as_str() == Some(record.instance.as_str())
            && h["pid"].as_u64() == Some(u64::from(record.pid))
            && h["owner"].as_str() == Some("service")
            && crate::windows_system::same_data_dir(h["dataDir"].as_str(), data_dir));
    if !valid {
        return Err("host identity changed while checking activity".into());
    }
    let token = record.token.as_deref().ok_or("host record has no token")?;
    match conn.request("GET", "/lifecycle", Some(token)) {
        Some((200, value)) => value["busyThreads"]
            .as_u64()
            .ok_or("invalid lifecycle response".into()),
        _ => Err("could not check service activity".into()),
    }
}

/// Read stopping state only from the authenticated, identity-checked service connection.
pub fn service_stopping(
    data_dir: &Path,
    pid: u32,
    timeout: std::time::Duration,
) -> Result<bool, String> {
    let record = read_host_json(&data_dir.join("host.json")).ok_or("no readable host record")?;
    if record.pid != pid
        || record.instance.is_empty()
        || record.owner != HostOwner::Service
        || !crate::windows_system::same_data_dir(Some(&record.data_dir), data_dir)
    {
        return Err("host record does not match the expected service".into());
    }
    let mut conn = LocalConn::open(record.port, timeout).ok_or("service is not answering")?;
    let verified = matches!(conn.request("GET", "/health", None),
        Some((200, ref h)) if h["instance"].as_str() == Some(record.instance.as_str())
            && h["pid"].as_u64() == Some(u64::from(pid))
            && h["owner"].as_str() == Some("service")
            && crate::windows_system::same_data_dir(h["dataDir"].as_str(), data_dir));
    if !verified {
        return Err("service identity changed while checking lifecycle".into());
    }
    let token = record.token.as_deref().ok_or("host record has no token")?;
    match conn.request("GET", "/lifecycle", Some(token)) {
        Some((200, value)) => value["stopping"]
            .as_bool()
            .ok_or("invalid lifecycle response".into()),
        _ => Err("could not check service lifecycle".into()),
    }
}

/// Refuse to start a service over a host record whose process may still be alive.
pub fn ensure_host_absent(data_dir: &Path) -> Result<(), String> {
    let lock_path = data_dir.join("store.lock");
    if std::fs::symlink_metadata(&lock_path)
        .is_ok_and(|m| !m.is_file() || m.file_type().is_symlink())
    {
        return Err("store lock is not a regular file".into());
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)
        .map_err(|e| format!("cannot inspect store lock: {e}"))?;
    // A child spawned by any thread shares open file descriptions from fork until exec, so a lock
    // that was just released can look held for a moment (macOS saw it in the update tests). Like
    // goat2-thread-store's Store::open, a lock that goes away within 1 s is not a holder, and this
    // probe unlocks explicitly so its own description never keeps the lock in a forked child.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(_) => return Err("store lock is held or cannot be inspected".into()),
        }
    }
    // Held until this check returns, then released explicitly (not just closed).
    struct Unlock<'a>(&'a std::fs::File);
    impl Drop for Unlock<'_> {
        fn drop(&mut self) {
            let _ = self.0.unlock();
        }
    }
    let _held = Unlock(&lock);
    let path = data_dir.join("host.json");
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => {}
        _ => return Err("host record cannot be safely inspected".into()),
    }
    let record = read_host_json(&path).ok_or("host record cannot be read")?;
    if record_gone(&record) {
        Ok(())
    } else {
        Err("host record names a process that may still be running".into())
    }
}

/// Stop only the service identified by the scheduler, using the authenticated stop path.
pub fn request_stop_expecting(
    data_dir: &Path,
    expected_pid: u32,
    timeout: std::time::Duration,
) -> Result<serde_json::Value, String> {
    request_stop_inner(data_dir, Some(expected_pid), timeout)
}

fn request_stop_inner(
    data_dir: &Path,
    expected_pid: Option<u32>,
    timeout: std::time::Duration,
) -> Result<serde_json::Value, String> {
    let deadline = std::time::Instant::now() + timeout;
    let path = data_dir.join("host.json");
    let Some(record) = read_host_json(&path) else {
        // Only a missing file is "nothing to stop"; one that exists but cannot be read or parsed
        // may still name a running server.
        return match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(json!({ "stopped": false, "reason": "no host.json for this data dir" }))
            }
            _ => Err(format!(
                "{} exists but cannot be read as a host record; not stopping anything",
                path.display()
            )),
        };
    };
    if let Some(pid) = expected_pid
        && (record.pid != pid
            || record.owner != HostOwner::Service
            || !crate::windows_system::same_data_dir(Some(&record.data_dir), data_dir))
    {
        return Err(
            "host record does not match the scheduled service; not stopping anything".into(),
        );
    }
    let not_answering = || {
        if record_gone(&record) {
            Ok(
                json!({ "stopped": false, "reason": "the recorded server is not running", "pid": record.pid }),
            )
        } else {
            Err(format!(
                "pid {} named in host.json does not answer as that server; not stopping it",
                record.pid
            ))
        }
    };
    let io_budget = if expected_pid.is_some() {
        deadline
            .saturating_duration_since(std::time::Instant::now())
            .min(std::time::Duration::from_secs(4))
    } else {
        std::time::Duration::from_secs(4)
    };
    if io_budget.is_zero() {
        return Err("service stop timed out".into());
    }
    let Some(mut conn) = LocalConn::open(record.port, io_budget) else {
        return not_answering();
    };
    let verified = matches!(
        conn.request("GET", "/health", None),
        Some((200, ref h)) if h["instance"].as_str() == Some(record.instance.as_str())
            && h["pid"].as_u64() == Some(u64::from(record.pid))
            && (expected_pid.is_none() || (h["owner"].as_str() == Some("service") && crate::windows_system::same_data_dir(h["dataDir"].as_str(), data_dir)))
    );
    if !verified {
        return not_answering();
    }
    let token = record.token.as_deref().ok_or("host.json has no token")?;
    #[cfg(windows)]
    let handle = ProcessHandle::open(record.pid).ok_or_else(|| {
        format!(
            "cannot open pid {} to confirm it stops; not stopping it",
            record.pid
        )
    })?;
    match conn.request("POST", "/lifecycle/stop", Some(token)) {
        Some((200, _)) => {}
        Some((code, _)) => return Err(format!("the server refused to stop (HTTP {code})")),
        None => return Err("the connection closed before the server accepted the stop".into()),
    }
    drop(conn);
    let budget = if expected_pid.is_some() {
        deadline.saturating_duration_since(std::time::Instant::now())
    } else {
        timeout
    };
    #[cfg(windows)]
    let exited = handle.wait(budget);
    #[cfg(not(windows))]
    let exited = {
        let deadline = std::time::Instant::now() + budget;
        loop {
            if record_gone(&record) {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    if exited {
        Ok(json!({ "stopped": true, "pid": record.pid, "instance": record.instance }))
    } else {
        Err(format!(
            "pid {} accepted the stop but has not exited after {} s",
            record.pid,
            timeout.as_secs()
        ))
    }
}

/// What `goat2-host status` prints: the server `host.json` names and whether it answers as
/// itself on its port (same pid and instance). `running` is true only then.
pub fn status(data_dir: &Path) -> serde_json::Value {
    let Some(record) = read_host_json(&data_dir.join("host.json")) else {
        return json!({ "running": false, "dataDir": data_dir, "reason": "no host.json" });
    };
    let health = get_health(record.port);
    let answering = health.as_ref().is_some_and(|h| {
        h["instance"].as_str() == Some(record.instance.as_str())
            && h["pid"].as_u64() == Some(u64::from(record.pid))
    });
    json!({
        "running": answering,
        "dataDir": data_dir,
        "pid": record.pid,
        "port": record.port,
        "generation": record.generation,
        "owner": record.owner,
        "version": record.version,
        "reason": if answering { "answering" } else if health.is_some() { "another server answers on the port" } else { "not answering" },
    })
}

/// A host record and its health response, for identifying a service without sending signals.
pub fn service_host(data_dir: &Path, timeout: std::time::Duration) -> serde_json::Value {
    let path = data_dir.join("host.json");
    if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink()) {
        return json!({"running": false, "owner": "unknown"});
    }
    let Some(raw) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
    else {
        return json!({"running": false, "owner": "unknown"});
    };
    let owner = raw["owner"].as_str().unwrap_or("unknown");
    let Some(record) = read_host_json(&path) else {
        return json!({"running": false, "owner": owner, "pid": raw["pid"]});
    };
    let health =
        LocalConn::open(record.port, timeout).and_then(|mut c| c.request("GET", "/health", None));
    let answering = matches!(health, Some((200, ref h)) if h["pid"].as_u64() == Some(u64::from(record.pid))
        && h["instance"].as_str() == Some(record.instance.as_str()) && !record.instance.is_empty()
        && h["owner"].as_str() == Some(owner) && crate::windows_system::same_data_dir(h["dataDir"].as_str(), data_dir)
        && crate::windows_system::same_data_dir(Some(&record.data_dir), data_dir));
    let version = if answering {
        health
            .as_ref()
            .and_then(|(_, body)| body["version"].as_str())
    } else {
        None
    };
    json!({"running": answering, "owner": owner, "pid": record.pid, "dataDir": record.data_dir, "version": version})
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A `sleep` child whose identity has been read (so it has started), killed and reaped on drop.
    struct Sleeper(std::process::Child, String);
    impl Sleeper {
        fn start() -> Self {
            // Owned by the guard at once: a failed wait below still kills and reaps it.
            let mut sleeper = Self(
                std::process::Command::new("sleep")
                    .arg("30")
                    .spawn()
                    .expect("sleep starts"),
                String::new(),
            );
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if let Some(identity) = process_identity(sleeper.0.id()) {
                    sleeper.1 = identity;
                    return sleeper;
                }
                assert!(std::time::Instant::now() < deadline, "sleep never started");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
    impl Drop for Sleeper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn record_for(pid: u32, identity: Option<String>) -> HostJson {
        HostJson {
            pid,
            pgid: pid as i32,
            identity,
            owner: HostOwner::Service,
            instance: "i".into(),
            ..HostJson::default()
        }
    }

    #[test]
    fn poisoned_snapshot_write_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let snapshots = HostJsonSnapshots::new(dir.path().join("host.json"), HostJson::default());
        std::thread::scope(|scope| {
            let result = scope
                .spawn(|| {
                    let _guard = snapshots.state.lock().unwrap();
                    panic!("poison the snapshot state");
                })
                .join();
            assert!(result.is_err());
        });
        assert!(!snapshots.write(1, Vec::new()));
        assert!(!dir.path().join("host.json").exists());
    }

    #[test]
    fn poisoned_snapshot_owner_update_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let snapshots = HostJsonSnapshots::new(dir.path().join("host.json"), HostJson::default());
        std::thread::scope(|scope| {
            let result = scope
                .spawn(|| {
                    let _guard = snapshots.state.lock().unwrap();
                    panic!("poison the snapshot state");
                })
                .join();
            assert!(result.is_err());
        });
        assert!(snapshots.set_owner(HostOwner::Service).is_err());
        assert!(!dir.path().join("host.json").exists());
    }

    #[test]
    fn a_live_pid_with_another_identity_is_a_reused_pid_and_counts_as_gone() {
        let sleeper = Sleeper::start();
        let pid = sleeper.0.id();
        assert_eq!(process_gone(pid), Some(false), "the pid alone looks alive");
        assert_eq!(process_gone_since(pid, Some(&sleeper.1)), Some(false));
        let other = "Mon Jan  1 00:00:00 2001 goat2-host";
        assert_eq!(process_gone_since(pid, Some(other)), Some(true));
        assert!(!record_gone(&record_for(pid, Some(sleeper.1.clone()))));
        assert!(record_gone(&record_for(pid, Some(other.into()))));
        // No identity, or one of a different group leader, proves nothing beyond the pid.
        assert!(!record_gone(&record_for(pid, None)));
        let mut led_elsewhere = record_for(pid, Some(other.into()));
        led_elsewhere.pgid = 1;
        assert!(!record_gone(&led_elsewhere));
    }

    #[test]
    fn ensure_host_absent_accepts_a_record_whose_pid_was_reused() {
        let sleeper = Sleeper::start();
        let dir = tempfile::tempdir().unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = dir.path().join("host.json");
        let stale = record_for(
            sleeper.0.id(),
            Some("Mon Jan  1 00:00:00 2001 goat2-host".into()),
        );
        write_host_json(&path, &stale).unwrap();
        ensure_host_absent(dir.path()).expect("a reused pid is not the recorded host");
        let live = record_for(sleeper.0.id(), Some(sleeper.1.clone()));
        write_host_json(&path, &live).unwrap();
        assert!(
            ensure_host_absent(dir.path()).is_err(),
            "the recorded process still runs"
        );
    }
}
