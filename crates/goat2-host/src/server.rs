//! One 127.0.0.1 axum server (`/ws`, `/mcp`, `/health`), `host.json`, the ready line.
//!
//! One server per machine and data dir (PRD /lifecycle, docs/DECISIONS.md 2026-11-29): the store
//! lock refuses a second host before it touches anything ([StartError::AlreadyRunning]), the port
//! is held on every local address ([bind_exclusive]), and `/health` names the server that answers
//! (pid, generation, instance) so a client checks it reached the server `host.json` describes.

#[cfg(unix)]
use std::net::Ipv6Addr;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::routing::get;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{EngineChoice, HostConfig, HostOwner};
use crate::core::{Host, HostOptions};
use crate::engine::EngineFactory;
use crate::engine::claude::claude_factory;
use crate::engine::codex::codex_factory;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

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

/// `<dataDir>/server-owner.log`: one JSON line per host start, appended once that host holds the
/// store lock, so the last line names the current lock holder. Lifted from GOAT v1's owner
/// generation log (`server-owner.lock`, apps/server/src/serverOwnerLockFile.ts: every lock
/// acquisition records its owner) and owner tags (serverOwnerLock.ts `serverOwnerTag`). The app
/// reads it to prove that the running host is one it started (see docs/structure/10_processes.md).
pub const OWNER_LOG: &str = "server-owner.log";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OwnerGeneration {
    pub generation: u64,
    /// `app:<ownerId>`, `app` (no owner id) or `service`.
    pub owner: String,
    pub instance: String,
    pub pid: u32,
    pub started_at_ms: u64,
}

/// The owner tag recorded in the owner log (v1 `serverOwnerTag`).
pub fn owner_tag(owner: HostOwner, owner_id: Option<&str>) -> String {
    match (owner, owner_id) {
        (HostOwner::App, Some(id)) => format!("app:{id}"),
        (HostOwner::App, None) => "app".to_owned(),
        (HostOwner::Service, _) => "service".to_owned(),
    }
}

/// Appends this start's line; only called while holding the store lock. Keeps the newest 200
/// lines once the file passes 64 KiB.
fn append_owner_generation(data_dir: &Path, entry: &OwnerGeneration) -> std::io::Result<()> {
    use std::io::Write;
    let path = data_dir.join(OWNER_LOG);
    let line = serde_json::to_string(entry).map_err(std::io::Error::other)?;
    if std::fs::metadata(&path)
        .map(|m| m.len() > 64 * 1024)
        .unwrap_or(false)
    {
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let lines: Vec<&str> = old.lines().collect();
        let kept = lines[lines.len().saturating_sub(200)..].join("\n");
        let tmp = data_dir.join(format!("{OWNER_LOG}.tmp"));
        let mut options = std::fs::OpenOptions::new();
        options.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        // A leftover temp file keeps its old mode: set it again before writing.
        let mut file = options.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(format!("{kept}\n").as_bytes())?;
        file.sync_data()?;
        drop(file);
        std::fs::rename(&tmp, &path)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    file.write_all(format!("{line}\n").as_bytes())?;
    file.sync_data()
}

/// The newest readable line of the owner log.
pub fn last_owner_generation(data_dir: &Path) -> Option<OwnerGeneration> {
    let text = std::fs::read_to_string(data_dir.join(OWNER_LOG)).ok()?;
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())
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
        let mut guard = self.state.lock().expect("host.json");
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
        let mut guard = self.state.lock().expect("host.json");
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

/// The ready line printed to stdout once.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    pub ws_url: String,
    pub mcp_url: String,
    pub port: u16,
    pub generation: u64,
}

/// Why a host did not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// Another host holds this data dir's store lock. Nothing was signalled or written; the app
    /// attaches to that host instead (`goat2-host` exits with [ALREADY_RUNNING_EXIT]).
    #[error("another goat2-host serves {}{}", .data_dir.display(), holder_text(.holder))]
    AlreadyRunning {
        data_dir: PathBuf,
        holder: Option<Box<HostJson>>,
    },
    #[error("{0}")]
    Failed(String),
}

impl From<String> for StartError {
    fn from(value: String) -> Self {
        Self::Failed(value)
    }
}

fn holder_text(holder: &Option<Box<HostJson>>) -> String {
    match holder {
        Some(h) => format!(
            " (pid {}, port {}, owner {})",
            h.pid,
            h.port,
            serde_json::to_value(h.owner)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default()
        ),
        None => String::new(),
    }
}

/// Exit code of `goat2-host` when another host already serves the data dir (EX_TEMPFAIL). The app
/// supervisor reads it as "attach to that one", never as a crash.
pub const ALREADY_RUNNING_EXIT: i32 = 75;

/// The soft open-file limit (RLIMIT_NOFILE) the host raises itself to: macOS caps it at OPEN_MAX
/// (10240) or `kern.maxfilesperproc` if lower, Linux at 65536; never above the hard limit.
#[cfg(target_os = "macos")]
fn open_file_cap() -> u64 {
    const OPEN_MAX: u64 = 10_240;
    let mut per_proc: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: reads one c_int sysctl into a local of exactly that size.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&raw mut per_proc).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    match u64::try_from(per_proc) {
        Ok(per_proc) if rc == 0 && per_proc > 0 => OPEN_MAX.min(per_proc),
        _ => OPEN_MAX,
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_file_cap() -> u64 {
    65_536
}

/// The current (soft, hard) RLIMIT_NOFILE.
#[cfg(unix)]
fn open_file_limits() -> std::io::Result<(u64, u64)> {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes one rlimit into a local.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((lim.rlim_cur, lim.rlim_max))
}

/// Raises this process's soft open-file limit toward the hard limit, up to [open_file_cap], and
/// returns the soft limit (before, after). It never lowers the limit and a second call changes
/// nothing. The thread store keeps an append handle per thread it wrote to, so a host started
/// from Finder or an ssh shell (soft limit 256 on macOS) ran out of files after a few hundred
/// threads. A failure is logged and the host goes on with the limit it has.
/// Windows has no such per-process soft limit: it returns (u64::MAX, u64::MAX).
#[cfg(unix)]
pub fn raise_open_file_limit() -> (u64, u64) {
    let (soft, hard) = match open_file_limits() {
        Ok(limits) => limits,
        Err(error) => {
            tracing::warn!(%error, "could not read the open file limit");
            return (0, 0);
        }
    };
    let want = hard.min(open_file_cap());
    if soft >= want {
        return (soft, soft);
    }
    let lim = libc::rlimit {
        rlim_cur: want,
        rlim_max: hard,
    };
    // SAFETY: setrlimit reads one rlimit from a local; only the soft limit changes.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) } != 0 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(%error, soft, want, "could not raise the open file limit");
        return (soft, soft);
    }
    (soft, open_file_limits().map_or(want, |(after, _)| after))
}

#[cfg(not(unix))]
pub fn raise_open_file_limit() -> (u64, u64) {
    (u64::MAX, u64::MAX)
}

/// Test fixtures that keep many threads' append handles open call this first: it raises the soft
/// limit like a host start and fails the test, naming the limits, when it stays below `need`.
#[cfg(test)]
pub(crate) fn require_open_files(need: u64) {
    let (before, after) = raise_open_file_limit();
    #[cfg(unix)]
    let hard = open_file_limits().map_or(0, |(_, hard)| hard);
    #[cfg(not(unix))]
    let hard = u64::MAX;
    assert!(
        after >= need,
        "this test needs {need} open files: the soft limit (RLIMIT_NOFILE) is {after} after raising \
         it from {before} toward the hard limit {hard}; raise the hard limit (ulimit -Hn) to run it"
    );
}

/// This binary's version: `GOAT2_BUILD_VERSION` when stamped by a release build (matching the
/// release tag / `latest` pointer, e.g. `goat2-v0.1.0`), otherwise the crate version plus the
/// build commit when `GOAT2_BUILD_COMMIT` is set (scripts/build-dev-app.sh).
pub fn version() -> String {
    if let Some(ver) = option_env!("GOAT2_BUILD_VERSION")
        && !ver.is_empty()
    {
        return ver.to_owned();
    }
    let base = env!("CARGO_PKG_VERSION");
    match option_env!("GOAT2_BUILD_COMMIT") {
        Some(commit) if !commit.is_empty() => {
            format!("{base}+{}", &commit[..commit.len().min(12)])
        }
        _ => base.to_owned(),
    }
}

/// Sockets that keep the host's loopback port to itself; dropped with the server.
pub struct PortGuard {
    _sockets: Vec<tokio::net::TcpSocket>,
}

fn guard_socket(addr: SocketAddr) -> std::io::Result<tokio::net::TcpSocket> {
    let socket = match addr {
        SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
        SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
    };
    // Unix only: on Windows SO_REUSEADDR would let another socket take the port over.
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    Ok(socket)
}

#[cfg(unix)]
fn try_bind_exclusive(port: u16) -> std::io::Result<(tokio::net::TcpListener, PortGuard)> {
    let any4 = guard_socket(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?;
    let port = any4.local_addr()?.port();
    let mut sockets = vec![any4];
    for ip in [Ipv6Addr::UNSPECIFIED, Ipv6Addr::LOCALHOST] {
        match guard_socket(SocketAddr::from((ip, port))) {
            Ok(socket) => sockets.push(socket),
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => return Err(err),
            // No IPv6 on this machine: nothing can listen there either.
            Err(_) => {}
        }
    }
    let socket = guard_socket(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
    crate::ws::bound_send_buffer(&socket)?;
    let listener = socket.listen(1024)?;
    Ok((listener, PortGuard { _sockets: sockets }))
}

/// Windows: Winsock lets a later SO_REUSEADDR socket take an address over and lets wildcard and
/// specific binds coexist by default. A wildcard probe (no options) fails when another server
/// holds 0.0.0.0 at the port; the listener then binds 127.0.0.1 with SO_EXCLUSIVEADDRUSE, so no
/// other socket can bind it or a wildcard covering it while it is open.
#[cfg(windows)]
fn try_bind_exclusive(port: u16) -> std::io::Result<(tokio::net::TcpListener, PortGuard)> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, SOL_SOCKET, setsockopt};
    let probe = guard_socket(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?;
    let port = probe.local_addr()?.port();
    drop(probe);
    let socket = tokio::net::TcpSocket::new_v4()?;
    let on: i32 = 1;
    // SAFETY: a valid socket handle, an i32 option value and its size.
    let rc = unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&on as *const i32).cast(),
            std::mem::size_of::<i32>() as i32,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    socket.bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
    crate::ws::bound_send_buffer(&socket)?;
    Ok((
        socket.listen(1024)?,
        PortGuard {
            _sockets: Vec::new(),
        },
    ))
}

/// Listen on 127.0.0.1:`port` (0 = a free port) so that loopback clients of this port reach only
/// this host.
///
/// GOAT v1's "two servers on one port" (PRD /lifecycle, seen 2026-11-18): the app listened on
/// *:3773, and a stray headless server binding 127.0.0.1:3773 with SO_REUSEADDR (Node and tokio
/// set it) was let in beside it on macOS; loopback clients then talked to the stray server and got
/// 401. On unix the host first binds (never listens on) 0.0.0.0, [::] and [::1] at the port, then
/// listens on 127.0.0.1: binding the guards fails when a server already listens on the port's
/// wildcard or loopback addresses, and the 127.0.0.1 listener (no SO_REUSEPORT) cannot be shared.
/// On macOS the guards also keep later wildcard binds off the port. Not covered, and not needed by
/// GOAT: a server on another address of this machine (a LAN address, or [::1] on Linux) at the
/// same port cannot receive connections to 127.0.0.1, which is the only address GOAT clients use
/// (`host.json` port, `ws://127.0.0.1`, `http://127.0.0.1/mcp`), and clients check `/health`'s
/// instance besides.
pub fn bind_exclusive(port: u16) -> Result<(tokio::net::TcpListener, PortGuard), String> {
    // A free port picked for 0.0.0.0 may be taken on [::]; pick again a few times.
    let attempts = if port == 0 { 8 } else { 1 };
    let mut last = None;
    for _ in 0..attempts {
        match try_bind_exclusive(port) {
            Ok(bound) => return Ok(bound),
            Err(err) => last = Some(err),
        }
    }
    let err = last.expect("at least one attempt");
    Err(if err.kind() == std::io::ErrorKind::AddrInUse {
        format!("port {port} is already used by another server on this machine ({err})")
    } else {
        format!("bind 127.0.0.1:{port}: {err}")
    })
}

struct DrainListenerGuard {
    registry: Arc<crate::control::machine::MachineDrainRegistry>,
    listener_id: u64,
}

impl Drop for DrainListenerGuard {
    fn drop(&mut self) {
        self.registry.remove_change_listener(self.listener_id);
    }
}

pub struct Running {
    pub host: Host,
    pub ready: Ready,
    pub ui_token: String,
    pub data_dir: PathBuf,
    pub instance: String,
    server: tokio::task::JoinHandle<()>,
    ticker: tokio::task::JoinHandle<()>,
    keep_awake_stop: tokio::sync::watch::Sender<bool>,
    keep_awake: tokio::task::JoinHandle<()>,
    port_guard: PortGuard,
    snapshots: Arc<HostJsonSnapshots>,
    _drain_listener: DrainListenerGuard,
    /// Detach / stop requests from the app (`/lifecycle`).
    pub lifecycle: Arc<crate::lifecycle::Lifecycle>,
    /// Voice PCM16 WebSocket relay & speech sidecar lifecycle handle (`/ws/speech/{session_id}`).
    pub speech: Arc<crate::speech::SpeechService>,
}

impl Running {
    /// Stop engines and the server.
    pub async fn shutdown(self) {
        self.keep_awake_stop.send_replace(true);
        let _ = self.keep_awake.await;
        self.speech.shutdown().await;
        self.host.shutdown().await;
        self.server.abort();
        self.ticker.abort();
        // The listener lives in the server task: wait until it is dropped, so the port is free
        // when shutdown returns.
        let _ = self.server.await;
        drop(self.port_guard);
        // Still holding the store lock (self.host lives until the end of this function).
        self.snapshots.close();
    }
}

/// `<dataDir>/host.json`, when present and readable.
pub fn read_host_json(path: &Path) -> Option<HostJson> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// A new folder only this user can enter, beside `path` (a fresh, uniquely named one for every
/// write: never one another account could have prepared). Files created in it cannot be opened by
/// anyone else from the moment they exist, whatever the data dir's mode or inheritable ACLs allow.
fn private_staging_dir(path: &Path) -> std::io::Result<PathBuf> {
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

/// Make the new staging folder private to this user (macOS: drop inherited ACL entries;
/// Windows: an allow-list of exactly this user). Elsewhere the 0700 mode already does it.
pub(crate) fn make_staging_private(dir: &Path) -> std::io::Result<()> {
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = dir;
    // macOS ACLs sit beside the mode: drop entries the new folder inherited.
    #[cfg(target_os = "macos")]
    {
        let stripped = std::process::Command::new("/bin/chmod")
            .arg("-N")
            .arg(dir)
            .status()?;
        if !stripped.success() {
            return Err(std::io::Error::other(
                "chmod -N on the staging folder failed",
            ));
        }
    }
    // Windows: a new folder has only inherited entries; removing inheritance leaves an
    // allow-list of exactly this user, inherited by what is created inside.
    #[cfg(windows)]
    {
        let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
            (Ok(d), Ok(u)) if !d.is_empty() => format!("{d}\\{u}"),
            (_, Ok(u)) => u,
            _ => {
                return Err(std::io::Error::other(
                    "no USERNAME for the staging folder ACL",
                ));
            }
        };
        let acl = std::process::Command::new("icacls")
            .arg(dir)
            .args(["/inheritance:r", "/grant:r", &format!("{user}:(OI)(CI)F")])
            .output()?;
        if !acl.status.success() {
            return Err(std::io::Error::other(format!(
                "icacls on the staging folder failed: {}",
                String::from_utf8_lossy(&acl.stdout).trim()
            )));
        }
    }
    Ok(())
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
    let me = std::process::Command::new("/usr/bin/id")
        .arg("-un")
        .output()?;
    let me = format!("user:{}", String::from_utf8_lossy(&me.stdout).trim());
    let out = std::process::Command::new("/bin/ls")
        .arg("-led")
        .arg(dir)
        .output()?;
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

fn write_host_json(path: &Path, value: &HostJson) -> std::io::Result<()> {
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

#[cfg(unix)]
fn own_pgid() -> i32 {
    // SAFETY: getpgrp has no preconditions.
    unsafe { libc::getpgrp() }
}

#[cfg(not(unix))]
fn own_pgid() -> i32 {
    0
}

/// Identity of a process (group leader): its start time and executable, from `ps`. `None` when
/// it is not alive.
#[cfg(unix)]
pub(crate) fn process_identity(pid: i32) -> Option<String> {
    // One fixed locale and time zone: `lstart` follows LANG and TZ, and the app compares this text
    // from an environment that may differ (an app opened from Finder has no locale).
    let out = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-o", "comm=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!line.is_empty()).then_some(line)
}

#[cfg(not(unix))]
pub(crate) fn process_identity(_pid: i32) -> Option<String> {
    None
}

/// Kill process groups a previous host left behind. Called only after this host holds the
/// store lock (so the previous host is gone), never for our own group, and only for a group
/// whose leader still has exactly the identity recorded with it (start time + executable), so a
/// reused group id is never signalled. Returns what was killed and skipped, for the stall log.
#[cfg(unix)]
fn kill_leftovers(previous: &HostJson) -> serde_json::Value {
    let own = own_pgid();
    let mut groups: Vec<GroupRecord> = previous.engine_groups.clone();
    if previous.pid != std::process::id()
        && let Some(identity) = &previous.identity
    {
        groups.push(GroupRecord {
            pgid: previous.pgid,
            identity: identity.clone(),
        });
    }
    let (mut killed, mut skipped) = (Vec::new(), Vec::new());
    for group in groups {
        if group.pgid <= 1 || group.pgid == own {
            continue;
        }
        let now = process_identity(group.pgid);
        if now.as_deref() == Some(group.identity.as_str()) {
            // SAFETY: kill with a negative pid signals a process group; errors are ignored.
            unsafe {
                libc::kill(-group.pgid, libc::SIGKILL);
            }
            killed.push(json!({ "pgid": group.pgid, "identity": group.identity }));
        } else {
            skipped.push(json!({ "pgid": group.pgid, "recorded": group.identity, "now": now }));
        }
    }
    json!({ "killed": killed, "skipped": skipped })
}

#[cfg(not(unix))]
fn kill_leftovers(_previous: &HostJson) -> serde_json::Value {
    serde_json::Value::Null
}

/// Create the data dir private to this user, or make an existing one of this user's safe to
/// hold host.json (P5-N on lidge: under Ubuntu's default umask 0002, create_dir_all gave 0775 and
/// the host.json check refused a first start).
///
/// Unix: a missing data dir is created with mode 0700, and so is every missing folder above it
/// (DirBuilder applies the mode to each folder it creates). An existing data dir owned by this
/// user loses only its group/other write bits; read bits stay as the person set them. Nothing
/// is changed on a data dir owned by another account, nor on any folder above the data dir:
/// the host.json check then refuses as before.
fn prepare_data_dir(data_dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(data_dir)?;
        let meta = std::fs::metadata(data_dir)?;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if meta.uid() == me && meta.mode() & 0o022 != 0 {
            tracing::warn!("the data dir was writable by other users; that access was removed");
            std::fs::set_permissions(
                data_dir,
                std::fs::Permissions::from_mode(meta.mode() & 0o7777 & !0o022),
            )?;
        }
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(data_dir)?;
    Ok(())
}

/// Start the host: settle, serve, write `host.json`. The caller prints [Running::ready].
pub async fn start(cfg: HostConfig) -> Result<Running, StartError> {
    start_with_engine(cfg, None).await
}

/// Production follows v1 settings.ts:1217 and KeepAwake.ts:189-199.
pub async fn start_with_keep_awake(cfg: HostConfig) -> Result<Running, StartError> {
    start_inner(cfg, None, true).await
}

/// Like [start] with an explicit engine factory (tests).
pub async fn start_with_engine(
    cfg: HostConfig,
    engine: Option<Arc<dyn EngineFactory>>,
) -> Result<Running, StartError> {
    start_inner(cfg, engine, false).await
}

// v1 KeepAwake.ts:189-199: settings changes take effect during a run.
pub(crate) fn keep_awake_setting_watch(
    mut settings: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    production: bool,
) -> (
    tokio::sync::watch::Receiver<bool>,
    tokio::task::JoinHandle<()>,
) {
    let mut enabled = production && settings.borrow().keep_awake_while_agents_work;
    tracing::info!(
        enabled,
        "keep-awake {} by setting",
        if enabled { "enabled" } else { "disabled" }
    );
    let (tx, rx) = tokio::sync::watch::channel(enabled);
    let task = tokio::spawn(async move {
        while settings.changed().await.is_ok() {
            let setting = settings.borrow_and_update().keep_awake_while_agents_work;
            let new = production && setting;
            if new != enabled {
                enabled = new;
                tracing::info!(
                    enabled,
                    "keep-awake {} by setting",
                    if enabled { "enabled" } else { "disabled" }
                );
            }
            tx.send_replace(enabled);
        }
        // If the settings store drops while the host runs (currently only at teardown), this
        // bridge ends and drops the enabled sender; keep_awake::run then ends, stopping keep-awake.
    });
    (rx, task)
}

async fn start_inner(
    cfg: HostConfig,
    engine: Option<Arc<dyn EngineFactory>>,
    use_keep_awake_setting: bool,
) -> Result<Running, StartError> {
    // Before the store opens: it keeps a file open per thread it appends to.
    static RAISED: std::sync::Once = std::sync::Once::new();
    RAISED.call_once(|| {
        let (before, after) = raise_open_file_limit();
        tracing::info!(before, after, "open file limit");
    });
    let data_dir = cfg.data_dir.clone();
    prepare_data_dir(&data_dir).map_err(|e| format!("data dir {}: {e}", data_dir.display()))?;
    let host_json = data_dir.join("host.json");
    let ui_token = cfg.ui_token.clone().unwrap_or_else(crate::util::new_token);

    // The store lock comes first: a second host is refused here and signals or writes nothing.
    // host.json is read only afterwards (P5-S review): opening can wait for a lock a previous
    // host still held for a moment, and that host may have recorded engine groups meanwhile; the
    // record read after the lock is the one whose leftovers must be cleaned up.
    let (store, report) = match LaneAStore::open(&data_dir) {
        Ok(opened) => opened,
        Err(crate::store::StoreError::Locked) => {
            return Err(StartError::AlreadyRunning {
                data_dir,
                holder: read_host_json(&host_json).map(Box::new),
            });
        }
        Err(e) => return Err(format!("thread store: {e}").into()),
    };
    let previous = read_host_json(&host_json);
    let stall = StallRecorder::open(&data_dir).map_err(|e| format!("stall log: {e}"))?;
    let ticker = stall.spawn_ticker();
    if let Some(previous) = &previous {
        stall.note("leftover_groups", kill_leftovers(previous));
    }
    stall.note(
        "store_open",
        serde_json::to_value(&report).unwrap_or_default(),
    );
    let settled: Vec<goat2_contracts::ThreadId> = report
        .settled
        .iter()
        .map(|s| goat2_contracts::ThreadId::new(s.thread_id.clone()))
        .collect();
    // Thread search (lane P5-S): every write indexes its own lines; the start-up catch-up below
    // reads only threads the index is behind. An index that cannot open leaves search off.
    let lane_a: Arc<dyn crate::store::ThreadStore> = Arc::new(store);
    let search = match crate::search::SearchIndex::open(&data_dir) {
        Ok(index) => Some(index),
        Err(why) => {
            tracing::warn!(%why, "thread search off");
            None
        }
    };
    let store: Arc<dyn crate::store::ThreadStore> = match &search {
        Some(index) => Arc::new(crate::search::SearchingStore::new(
            lane_a.clone(),
            index.clone(),
        )),
        None => lane_a.clone(),
    };
    // Bumped only once this host holds the store lock (a refused start changes nothing).
    // The generation outlives host.json (removed on a clean exit): `<dataDir>/generation`.
    let generation_path = data_dir.join("generation");
    let stored = std::fs::read_to_string(&generation_path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let generation = stored.max(previous.as_ref().map_or(0, |p| p.generation)) + 1;
    std::fs::write(&generation_path, format!("{generation}\n"))
        .map_err(|e| format!("generation file: {e}"))?;
    let real_engine = engine.is_none() && matches!(cfg.engine, EngineChoice::Codex);
    let factories = match engine {
        Some(engine) => std::collections::BTreeMap::from([("codex".to_owned(), engine)]),
        None => built_in_factories(&cfg, &data_dir),
    };
    let default_cwd = std::env::var("HOME").unwrap_or_else(|_| "/".to_owned());
    let mut opts = HostOptions::new(data_dir.clone(), generation, ui_token.clone(), default_cwd);
    // GOAT2_MAX_RUNS: a fixed run cap (Part 1 demo, tests). Unset = admission by host pressure.
    opts.max_runs = max_runs_from_env()?;
    // GOAT2_AUTO_SETTLE_AFTER_SECS: the auto-settle quiet time (lane D's restart scenarios, P5-T).
    // Unset = HostOptions' v1 default (7 days); the sweep reads only HostOptions.
    if let Some(after) = auto_settle_after_from_env()? {
        opts.auto_settle_after = after;
    }
    opts.memory_auto_download = memory_auto_download_from_env(real_engine);
    // P3-U: the real computer use engine behind screen.app on macOS (the driver beside
    // goat2-host; approvals through the thread's needs-you requests). The fake engine's hosts
    // (tests) keep none, so app calls there answer computer_use_unavailable as before.
    let cua_desk = std::sync::Arc::new(crate::cua::desk::HostDesk::default());
    let mut cua_engine = None;
    let mut fake_preview_cua_stop: Option<(
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::sync::Arc<crate::cua::live_frames::LiveStateSignal>,
    )> = None;
    let fake_preview_enabled = std::env::var("GOAT2_TEST_FAKE_PREVIEW_FRAMES").as_deref()
        == Ok("1")
        && std::env::current_exe()
            .ok()
            .is_some_and(|exe| crate::cua::driver::enclosing_bundle(&exe).is_none());
    if fake_preview_enabled {
        let emergency_stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let private_mode = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            std::env::var("GOAT2_TEST_FAKE_PREVIEW_PRIVATE").as_deref() == Ok("1"),
        ));
        let signal = crate::cua::live_frames::LiveStateSignal::new();
        opts.preview_frames = Some(crate::cua::live_frames::FakeE2eFrameSource::build_hub(
            emergency_stopped.clone(),
            private_mode.clone(),
            signal.clone(),
        ));
        fake_preview_cua_stop = Some((emergency_stopped, signal));
    }
    if real_engine && crate::cua::status::serves() {
        let engine = std::sync::Arc::new(
            crate::cua::engine::CuaAppEngine::for_host(&data_dir, cua_desk.clone()).await,
        );
        if opts.preview_frames.is_none() {
            opts.preview_frames = Some(engine.build_live_frames_hub());
        }
        cua_engine = Some(engine.clone());
        opts.app_engine = Some(engine);
        opts.cua_desk = Some(cua_desk.clone());
    }
    // S2-16: headless server browser fallback (`apps/browser-helper`) when no Electron desktop
    // screen relay is attached. Real hosts auto-discover bundled or checkout helpers; fake-engine
    // test hosts only opt in when `GOAT2_BROWSER_HELPER_ENTRY` is explicitly set.
    let browser_helper_cfg = if real_engine {
        crate::screen::browser_helper::BrowserHelperConfig::discover()
    } else {
        crate::screen::browser_helper::BrowserHelperConfig::from_env()
    };
    if let Some(browser_cfg) = browser_helper_cfg {
        opts.browser_helper = Some(std::sync::Arc::new(
            crate::screen::browser_helper::BrowserHelperClient::new(browser_cfg),
        ));
    }
    let host = Host::open_with_factories(opts, store, factories, stall)
        .map_err(|e| format!("host: {e}"))?;
    if real_engine {
        host.usage_ledger().start_pricing_refresh();
    }
    cua_desk.attach(&host);
    if let (Some(engine), Some(rx)) = (&cua_engine, crate::api::WsHost::watch_settings(&host)) {
        engine.attach_settings(rx);
    }
    if let Some((stopped_flag, signal)) = fake_preview_cua_stop
        && let Some(mut rx) = crate::api::WsHost::watch_computer_use_state(&host)
    {
        tokio::spawn(async move {
            loop {
                stopped_flag.store(
                    rx.borrow().emergency_stopped,
                    std::sync::atomic::Ordering::Release,
                );
                signal.bump();
                if rx.changed().await.is_err() {
                    break;
                }
            }
        });
    }
    // G36 H3 part 2: the engine's permission guide goes through the attached desktop (the
    // screen relay's C5-44 frames, P3-S); the relay itself refuses when no capable desktop is
    // attached or the host does not serve the guide.
    if let (Some(engine), Some(relay)) = (&cua_engine, crate::api::WsHost::screen_relay(&host)) {
        engine.set_guide(std::sync::Arc::new(RelayGuide(relay)));
    }
    if let Some(index) = search {
        host.set_search(index.clone());
        crate::search::catch_up_at_start(index, host.store().clone()).await;
    }
    // ACP registry agents (v1 `acpRegistry`) beside the built-in drivers: catalog and installs
    // under the data dir. The fake engine stands in for Codex alone and has none.
    if real_engine {
        match crate::engine::acp::RegistrySource::new(&data_dir) {
            Ok(registry) => host.set_acp_registry(registry),
            // A fixed message from the HTTPS client builder: no path.
            Err(why) => tracing::warn!(%why, "ACP registry not available"),
        }
    }

    let (listener, port_guard) = bind_exclusive(cfg.port)?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let mcp_url = format!("http://127.0.0.1:{port}/mcp");
    host.set_mcp_url(mcp_url.clone());

    let instance = uuid::Uuid::new_v4().simple().to_string();
    let started_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let owner_id = match cfg.owner {
        HostOwner::App => cfg.owner_id.clone(),
        HostOwner::Service => None,
    };
    append_owner_generation(
        &data_dir,
        &OwnerGeneration {
            generation,
            owner: owner_tag(cfg.owner, owner_id.as_deref()),
            instance: instance.clone(),
            pid: std::process::id(),
            started_at_ms,
        },
    )
    .map_err(|e| format!("{OWNER_LOG}: {e}"))?;
    let base = HostJson {
        pid: std::process::id(),
        pgid: own_pgid(),
        port,
        generation,
        token: Some(ui_token.clone()),
        screen_relay_credential: crate::api::WsHost::screen_relay(&host)
            .map(|relay| relay.credential_for_host_json().to_owned()),
        instance: instance.clone(),
        owner: cfg.owner,
        version: version(),
        identity: process_identity(own_pgid()),
        engine_groups: Vec::new(),
        owner_id: owner_id.clone(),
        started_at_ms,
        data_dir: data_dir.display().to_string(),
    };
    write_host_json(&host_json, &base).map_err(|e| format!("host.json: {e}"))?;
    let snapshots = Arc::new(HostJsonSnapshots::new(host_json.clone(), base));
    {
        let snapshots = snapshots.clone();
        host.on_engine_groups(move |seq, groups| {
            // Identities are read with `ps` off the async runtime.
            let snapshots = snapshots.clone();
            std::thread::spawn(move || {
                let records: Vec<GroupRecord> = groups
                    .into_iter()
                    .filter_map(|pgid| {
                        Some(GroupRecord {
                            pgid,
                            identity: process_identity(pgid)?,
                        })
                    })
                    .collect();
                snapshots.write(seq, records);
            });
        });
    }

    host.start(&settled)
        .await
        .map_err(|e| format!("startup: {e}"))?;
    let (gateway_router, gateway_store) =
        crate::gateway::production(&host, ui_token.clone()).map_err(|e| format!("gateway: {e}"))?;
    host.scheduled_tasks()
        .start_webhook_consumer(&host, gateway_store);
    // Test remotes and the mesh debug routes (debug builds only, logged; R-D S10). Real remotes come from the mesh
    // in a later slice.
    let test_remotes = crate::remote_links::test_remotes_from_env()?;
    let mesh_test = crate::remote_links::test_switch();
    // Remote card links: the hub every includeRemote subscription reads (empty until a machine links).
    let links = crate::remote_links::RemoteLinks::new();
    for (machine, source) in test_remotes {
        links
            .add(machine, source, goat2_mesh::connect::DialRank::Direct)
            .map_err(|e| format!("{}: {e}", crate::remote_links::TEST_REMOTES_ENV))?;
    }
    let _ = host.inner.remote_links.set(links.clone());
    // The test-only overflow trigger: the same object registers this host's cards subscriptions and serves
    // POST /debug/overflow below.
    let overflow = mesh_test.then(|| {
        host.inner
            .overflow_trigger
            .get_or_init(|| Arc::new(crate::ws::OverflowTrigger::default()))
            .clone()
    });
    // This machine's paired phones (R-D phones slice 3b), sent to the node on every registration.
    let phones = host
        .inner
        .phones
        .get_or_init(|| Arc::new(crate::phones::Phones::load(&data_dir)))
        .clone();
    // This host's embedded Raft control plane (`goat2-control`): opt-in / resume-if-present so
    // standalone local hosts start with zero overhead, fail closed if superseded, and degrade to
    // `Failed` on startup error without blocking local host startup (review P2-2).
    let control_machine_id =
        goat2_fleet::identity::device_id(&data_dir, || uuid::Uuid::new_v4().to_string())
            .unwrap_or_else(|_| "local".to_owned());
    let control_plane = match Box::pin(crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::from_env(
            data_dir.clone(),
            control_machine_id.clone(),
        ),
    ))
    .await
    {
        Ok(cp) => cp,
        Err(err) => {
            tracing::error!(
                %err,
                "control plane failed to start; continuing host with fail-closed control-plane state"
            );
            crate::control_plane::ControlPlaneHandle::failed(err.to_string())
        }
    };
    let _ = host.inner.control_plane.set(control_plane.clone());
    // Hook authoritative drain-state registry into both live fleet wakeups and Pen PeerAccess.
    let drain_registry = crate::control::machine::drain_registry_for_host(&host);
    let drain_sched_touch = host.inner.sched.clone();
    let drain_listener_id =
        drain_registry.add_change_listener(Arc::new(move || drain_sched_touch.touch()));
    let drain_listener = DrainListenerGuard {
        registry: drain_registry.clone(),
        listener_id: drain_listener_id,
    };
    // Host-managed speech service (wired into both the loopback HTTP router and the paired-phone
    // Pen router so paired phones can reach `/ws/speech/{session_id}` and `/api/voice/*`).
    let speech = crate::speech::SpeechService::new(data_dir.clone(), ui_token.clone());
    // This host's Pen service goat2 (R-D S14): other machines of its mesh read its cards over Pen.
    let sched_touch = host.inner.sched.clone();
    let _ = host
        .inner
        .pen_service
        .set(crate::pen_service::spawn_managed(
            Arc::new(host.clone()),
            data_dir.clone(),
            crate::ws::WsOptions::default(),
            crate::pen_service::MeshParts {
                links,
                bindings: Arc::new(crate::pen_links::Bindings::load(&data_dir)),
                alerts: host.inner.identity_alerts.clone(),
                current: host.inner.pen_links.clone(),
                phones,
                on_change: Some(Arc::new(move || sched_touch.touch())),
                control_plane: Some(control_plane.clone()),
                drain_registry: Some(drain_registry),
                local_device_id: Some(control_machine_id),
                raft_reconnect_policy: crate::pen_service::RaftReconnectPolicy::default(),
                speech: Some(speech.clone()),
            },
        ));

    let lifecycle = crate::lifecycle::Lifecycle::new(snapshots.clone(), cfg.owner);
    let health = json!({
        "ok": true,
        "generation": generation,
        "pid": std::process::id(),
        "pgid": own_pgid(),
        "instance": instance,
        "version": version(),
        "ownerId": owner_id,
        "startedAtMs": started_at_ms,
        "dataDir": data_dir.display().to_string(),
    });
    let http_guard = crate::http_guard::HttpGuard::for_server(port);
    let ws_tickets = crate::auth::ws_ticket::WsTicketStore::default();
    let health_lifecycle = lifecycle.clone();
    let health_control_plane = control_plane.clone();
    let health_get_guard = http_guard.clone();
    let health_options_guard = http_guard.clone();
    let app = Router::new()
        .merge(gateway_router)
        .route(
            "/health",
            get(move |headers: axum::http::HeaderMap| {
                let mut health = health.clone();
                let detached = health_lifecycle.detached();
                let health_control_plane = health_control_plane.clone();
                let guard = health_get_guard.clone();
                async move {
                    use axum::response::IntoResponse;
                    health["owner"] = json!(if detached {
                        HostOwner::Service
                    } else {
                        HostOwner::App
                    });
                    let cp_health = match tokio::time::timeout(
                        std::time::Duration::from_millis(500),
                        health_control_plane.health_snapshot(),
                    )
                    .await
                    {
                        Ok(snapshot) => snapshot,
                        Err(_) => crate::control_plane::ControlPlaneHealth::failed(
                            "health snapshot timed out".to_owned(),
                        ),
                    };
                    health["controlPlane"] = json!(cp_health);
                    let mut resp = axum::Json(health).into_response();
                    attach_origin_cors(&guard, &headers, &mut resp);
                    resp
                }
            })
            .options(move |headers: axum::http::HeaderMap| {
                let guard = health_options_guard.clone();
                async move {
                    cors_preflight_response(
                        &guard,
                        &headers,
                        "GET, OPTIONS",
                        "authorization, content-type",
                    )
                }
            }),
        )
        .merge(crate::auth::ws_ticket::router(
            ui_token.clone(),
            ws_tickets.clone(),
        ))
        .merge(crate::ws::router_with_tickets(
            Arc::new(host.clone()),
            ws_tickets.clone(),
        ))
        .merge(crate::speech::router_with_tickets_and_guard(
            speech.clone(),
            ws_tickets,
            http_guard.clone(),
        ))
        .merge(crate::mcp::router_with_challenge_store(
            Arc::new(host.clone()),
            http_guard.challenges(),
            http_guard.config().require_mcp_runtime_challenge,
        ))
        .merge(crate::lifecycle::router(host.clone(), lifecycle.clone()))
        .merge(crate::remote_update_dispatch::router(host.clone()))
        .merge(fleet_control_router(
            host.clone(),
            ui_token.clone(),
            http_guard.clone(),
        ))
        .merge(crate::assets::router(host.inner.assets.clone()))
        .merge(crate::assets::upload_router(host.inner.uploads.clone()))
        .merge(code_cell_scripts_router(host.clone(), http_guard.clone()));
    let app = match (host.inner.remote_links.get(), overflow) {
        (Some(links), Some(overflow)) => app.merge(crate::remote_links::debug_router(
            links.clone(),
            crate::api::WsHost::ui_token(&host),
            overflow,
        )),
        _ => app,
    }
    .layer(axum::middleware::from_fn_with_state(
        http_guard,
        crate::http_guard::middleware,
    ));
    let server = tokio::spawn(async move {
        if let Err(err) = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        {
            tracing::error!(%err, "server stopped");
        }
    });
    let mut runs = host.watch_active_runs();
    let (activity_tx, activity_rx) = tokio::sync::watch::channel(*runs.borrow() > 0);
    let (enabled_rx, settings_bridge) =
        keep_awake_setting_watch(host.inner.settings.watch(), use_keep_awake_setting);
    let (keep_awake_stop, stop_rx) = tokio::sync::watch::channel(false);
    let keep_awake = tokio::spawn(async move {
        let bridge = tokio::spawn(async move {
            while runs.changed().await.is_ok() {
                activity_tx.send_if_modified(|old| {
                    let new = *runs.borrow_and_update() > 0;
                    if *old == new {
                        false
                    } else {
                        *old = new;
                        true
                    }
                });
            }
        });
        crate::keep_awake::run(enabled_rx, activity_rx, stop_rx).await;
        settings_bridge.abort();
        let _ = settings_bridge.await;
        bridge.abort();
        let _ = bridge.await;
    });
    Ok(Running {
        host,
        ready: Ready {
            ws_url: format!("ws://127.0.0.1:{port}/ws"),
            mcp_url,
            port,
            generation,
        },
        ui_token,
        data_dir,
        instance,
        server,
        ticker,
        keep_awake_stop,
        keep_awake,
        port_guard,
        snapshots,
        _drain_listener: drain_listener,
        lifecycle,
        speech,
    })
}

fn attach_origin_cors(
    guard: &crate::http_guard::HttpGuard,
    headers: &axum::http::HeaderMap,
    response: &mut axum::response::Response,
) {
    use axum::http::{HeaderValue, header};
    // Validate `Origin` against the exact local/desktop allowlist before echoing CORS headers.
    if let Some(origin) = guard.allowed_origin_header(headers) {
        response
            .headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Origin"));
    }
}

fn cors_preflight_response(
    guard: &crate::http_guard::HttpGuard,
    headers: &axum::http::HeaderMap,
    allow_methods: &'static str,
    allow_headers: &'static str,
) -> axum::response::Response {
    use axum::http::{HeaderValue, StatusCode, header};
    use axum::response::IntoResponse;
    if headers.contains_key(header::ORIGIN) && guard.allowed_origin_header(headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    attach_origin_cors(guard, headers, &mut response);
    let h = response.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(allow_methods),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(allow_headers),
    );
    h.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    response
}

/// Authenticated endpoint serving ephemeral, line-preserving redacted code cell scripts
/// referenced by `RequestOpened.code_cell_approval.script_blob_id` (`D-2026-12-01-R` §9.5 #3).
/// Returns 401 without valid UI bearer token, 200 `{ "script": "..." }` while the approval is
/// open, and 404 immediately once the approval resolves/cancels/expires.
pub(crate) fn code_cell_scripts_router(
    host: Host,
    http_guard: crate::http_guard::HttpGuard,
) -> Router {
    use axum::extract::{Path as UrlPath, State};
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
    use axum::response::{IntoResponse, Response};

    #[derive(Clone)]
    struct ScriptState {
        host: Host,
        http_guard: crate::http_guard::HttpGuard,
    }

    async fn preflight(State(state): State<ScriptState>, headers: HeaderMap) -> Response {
        cors_preflight_response(&state.http_guard, &headers, "GET, OPTIONS", "authorization")
    }

    async fn get_script(
        State(state): State<ScriptState>,
        UrlPath((thread_id, blob_id)): UrlPath<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        let expected = crate::api::WsHost::ui_token(&state.host);
        let authed = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .is_some_and(|presented| crate::util::token_eq(presented, &expected));
        if !authed {
            let mut resp = StatusCode::UNAUTHORIZED.into_response();
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            return resp;
        }
        let mut resp = match state.host.inner.ephemeral_scripts.get(&thread_id, &blob_id) {
            Some(script) => (
                StatusCode::OK,
                [
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                    (header::PRAGMA, HeaderValue::from_static("no-cache")),
                    (
                        header::X_CONTENT_TYPE_OPTIONS,
                        HeaderValue::from_static("nosniff"),
                    ),
                ],
                axum::Json(json!({ "script": script })),
            )
                .into_response(),
            None => (
                StatusCode::NOT_FOUND,
                [
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                    (
                        header::X_CONTENT_TYPE_OPTIONS,
                        HeaderValue::from_static("nosniff"),
                    ),
                ],
                axum::Json(json!({ "error": "script_not_found" })),
            )
                .into_response(),
        };
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        resp
    }

    Router::new()
        .route(
            "/api/threads/{thread_id}/code-cell-scripts/{blob_id}",
            get(get_script).options(preflight),
        )
        .with_state(ScriptState { host, http_guard })
}

const FLEET_MUTATION_MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct FleetControlState {
    host: Host,
    ui_token: String,
    http_guard: crate::http_guard::HttpGuard,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FleetDrainMutationBody {
    node_id: String,
}

fn fleet_auth_ok(headers: &axum::http::HeaderMap, ui_token: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|given| crate::util::token_eq(given, ui_token))
}

fn surface_to_http(res: crate::api::SurfaceResult) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    match res {
        crate::api::SurfaceResult::Ok { value, .. } => (
            StatusCode::OK,
            axum::Json(json!({ "status": "ok", "value": value })),
        )
            .into_response(),
        crate::api::SurfaceResult::Error { error } => {
            let status = match error.code {
                crate::api::ErrorCode::InvalidRequest => StatusCode::BAD_REQUEST,
                crate::api::ErrorCode::NotFound => StatusCode::NOT_FOUND,
                crate::api::ErrorCode::PermissionDenied => StatusCode::FORBIDDEN,
                crate::api::ErrorCode::Conflict | crate::api::ErrorCode::FailedPrecondition => {
                    StatusCode::CONFLICT
                }
                crate::api::ErrorCode::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (
                status,
                axum::Json(json!({ "status": "error", "error": error })),
            )
                .into_response()
        }
        crate::api::SurfaceResult::NeedsHuman { handoff, next, .. } => (
            StatusCode::CONFLICT,
            axum::Json(json!({ "status": "needs_human", "handoff": handoff, "next": next })),
        )
            .into_response(),
    }
}

fn fleet_control_router(
    host: Host,
    ui_token: String,
    http_guard: crate::http_guard::HttpGuard,
) -> Router {
    use axum::body::Body;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode, header};
    use axum::response::IntoResponse;
    use axum::routing::post;

    async fn preflight_get(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
    ) -> axum::response::Response {
        cors_preflight_response(
            &state.http_guard,
            &headers,
            "GET, OPTIONS",
            "authorization, content-type",
        )
    }

    async fn preflight_post(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
    ) -> axum::response::Response {
        cors_preflight_response(
            &state.http_guard,
            &headers,
            "POST, OPTIONS",
            "authorization, content-type",
        )
    }

    async fn get_drain_state(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
    ) -> axum::response::Response {
        let mut resp = if !fleet_auth_ok(&headers, &state.ui_token) {
            StatusCode::UNAUTHORIZED.into_response()
        } else {
            let registry = crate::control::machine::drain_registry_for_host(&state.host);
            let states: std::collections::BTreeMap<String, &str> = registry
                .snapshot()
                .into_iter()
                .map(|(k, v)| (k, v.as_str()))
                .collect();
            (
                StatusCode::OK,
                axum::Json(json!({
                    "drainStates": states,
                    "corrupt": registry.is_corrupt(),
                    "corruptReason": registry.corrupt_reason(),
                })),
            )
                .into_response()
        };
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        resp
    }

    async fn handle_fleet_mutation(
        state: &FleetControlState,
        headers: &HeaderMap,
        body: Body,
        mutate: impl FnOnce(&Host, &str) -> crate::api::SurfaceResult,
    ) -> axum::response::Response {
        // Authenticate BEFORE reading or parsing the request body so unauthenticated
        // callers never trigger 400/415/422 parser errors or body buffering.
        let mut resp = if !fleet_auth_ok(headers, &state.ui_token) {
            StatusCode::UNAUTHORIZED.into_response()
        } else if headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<usize>().ok())
            .is_some_and(|len| len > FLEET_MUTATION_MAX_BODY_BYTES)
        {
            (
                StatusCode::PAYLOAD_TOO_LARGE,
                axum::Json(json!({
                    "status": "error",
                    "error": {
                        "code": "invalid_request",
                        "reason": "payload_too_large",
                        "message": "request body exceeds size limit",
                        "retryable": false,
                    }
                })),
            )
                .into_response()
        } else {
            match axum::body::to_bytes(body, FLEET_MUTATION_MAX_BODY_BYTES).await {
                Err(_) => (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    axum::Json(json!({
                        "status": "error",
                        "error": {
                            "code": "invalid_request",
                            "reason": "payload_too_large",
                            "message": "request body exceeds size limit",
                            "retryable": false,
                        }
                    })),
                )
                    .into_response(),
                Ok(bytes) => match serde_json::from_slice::<FleetDrainMutationBody>(&bytes) {
                    Ok(parsed) => surface_to_http(mutate(&state.host, &parsed.node_id)),
                    Err(_) => (
                        StatusCode::BAD_REQUEST,
                        axum::Json(json!({
                            "status": "error",
                            "error": {
                                "code": "invalid_request",
                                "reason": "invalid_json",
                                "message": "request body must be valid JSON",
                                "retryable": false,
                            }
                        })),
                    )
                        .into_response(),
                },
            }
        };
        attach_origin_cors(&state.http_guard, headers, &mut resp);
        resp
    }

    async fn post_cordon(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        handle_fleet_mutation(&state, &headers, body, |host, node_id| {
            crate::control::machine::cordon_machine(host, node_id)
        })
        .await
    }

    async fn post_uncordon(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        handle_fleet_mutation(&state, &headers, body, |host, node_id| {
            crate::control::machine::uncordon_machine(host, node_id)
        })
        .await
    }

    async fn post_drain(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        handle_fleet_mutation(&state, &headers, body, |host, node_id| {
            crate::control::machine::drain_machine(host, node_id, None)
        })
        .await
    }

    async fn post_complete_drain(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        handle_fleet_mutation(&state, &headers, body, |host, node_id| {
            crate::control::machine::complete_drain_machine(host, node_id, None)
        })
        .await
    }

    Router::new()
        .route(
            "/api/fleet/drain-state",
            get(get_drain_state).options(preflight_get),
        )
        .route(
            "/api/fleet/cordon",
            post(post_cordon).options(preflight_post),
        )
        .route(
            "/api/fleet/uncordon",
            post(post_uncordon).options(preflight_post),
        )
        .route("/api/fleet/drain", post(post_drain).options(preflight_post))
        .route(
            "/api/fleet/complete-drain",
            post(post_complete_drain).options(preflight_post),
        )
        .with_state(FleetControlState {
            host,
            ui_token,
            http_guard,
        })
}

/// One HTTP/1.0 request to 127.0.0.1 (std only, 2 s timeouts): status code and JSON body.
fn local_request(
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
pub(crate) fn get_health(port: u16) -> Option<serde_json::Value> {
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
pub(crate) fn process_gone(pid: u32) -> Option<bool> {
    #[cfg(unix)]
    {
        // SAFETY: kill with signal 0 only checks that the pid exists.
        let rc = unsafe { libc::kill(pid as i32, 0) };
        if rc != 0 {
            return Some(std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH));
        }
        // Exited but not yet reaped by its parent (a zombie, state Z): it has exited.
        let stat = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        Some(
            String::from_utf8_lossy(&stat.stdout)
                .trim()
                .starts_with('Z'),
        )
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
pub(crate) fn service_busy_threads(data_dir: &Path) -> Result<u64, String> {
    let record = read_host_json(&data_dir.join("host.json")).ok_or("no readable host record")?;
    if record.owner != HostOwner::Service || record.data_dir != data_dir.to_string_lossy() {
        return Err("host is not the service for this data directory".into());
    }
    let mut conn = LocalConn::open(record.port, std::time::Duration::from_secs(2))
        .ok_or("service is not answering")?;
    let valid = matches!(conn.request("GET", "/health", None),
        Some((200, ref h)) if h["instance"].as_str() == Some(record.instance.as_str())
            && h["pid"].as_u64() == Some(u64::from(record.pid))
            && h["owner"].as_str() == Some("service")
            && h["dataDir"].as_str() == data_dir.to_str());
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
pub(crate) fn service_stopping(
    data_dir: &Path,
    pid: u32,
    timeout: std::time::Duration,
) -> Result<bool, String> {
    let record = read_host_json(&data_dir.join("host.json")).ok_or("no readable host record")?;
    if record.pid != pid
        || record.instance.is_empty()
        || record.owner != HostOwner::Service
        || record.data_dir != data_dir.to_string_lossy()
    {
        return Err("host record does not match the expected service".into());
    }
    let mut conn = LocalConn::open(record.port, timeout).ok_or("service is not answering")?;
    let verified = matches!(conn.request("GET", "/health", None),
        Some((200, ref h)) if h["instance"].as_str() == Some(record.instance.as_str())
            && h["pid"].as_u64() == Some(u64::from(pid))
            && h["owner"].as_str() == Some("service")
            && h["dataDir"].as_str() == data_dir.to_str());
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
pub(crate) fn ensure_host_absent(data_dir: &Path) -> Result<(), String> {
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
    if process_gone(record.pid) == Some(true) {
        Ok(())
    } else {
        Err("host record names a process that may still be running".into())
    }
}

/// Stop only the service identified by the scheduler, using the authenticated stop path.
pub(crate) fn request_stop_expecting(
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
            || record.data_dir != data_dir.to_string_lossy())
    {
        return Err(
            "host record does not match the scheduled service; not stopping anything".into(),
        );
    }
    let not_answering = || {
        if process_gone(record.pid) == Some(true) {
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
            && (expected_pid.is_none() || (h["owner"].as_str() == Some("service") && h["dataDir"].as_str() == data_dir.to_str()))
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
            if process_gone(record.pid) == Some(true) {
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
pub(crate) fn service_host(data_dir: &Path, timeout: std::time::Duration) -> serde_json::Value {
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
        && h["owner"].as_str() == Some(owner) && h["dataDir"].as_str() == data_dir.to_str()
        && record.data_dir == data_dir.to_string_lossy());
    let version = if answering {
        health
            .as_ref()
            .and_then(|(_, body)| body["version"].as_str())
    } else {
        None
    };
    json!({"running": answering, "owner": owner, "pid": record.pid, "dataDir": record.data_dir, "version": version})
}

/// Driver kind (v1 ProviderDriverKind slug) -> factory; each gets a default instance named after
/// it. The fake engine stands in for Codex alone.
fn built_in_factories(
    cfg: &HostConfig,
    data_dir: &std::path::Path,
) -> std::collections::BTreeMap<String, Arc<dyn EngineFactory>> {
    let mut factories: std::collections::BTreeMap<String, Arc<dyn EngineFactory>> =
        std::collections::BTreeMap::new();
    match cfg.engine {
        EngineChoice::Codex => {
            factories.insert(
                "codex".to_owned(),
                Arc::new(codex_factory(data_dir, cfg.codex_bin.as_deref())),
            );
            factories.insert(
                goat2_engine_claude::engine::DRIVER.to_owned(),
                Arc::new(claude_factory(data_dir, cfg.claude_bin.as_deref())),
            );
            for (driver, factory) in crate::engine::acp::acp_factories(
                data_dir,
                cfg.grok_bin.as_deref(),
                cfg.fx_bin.as_deref(),
                cfg.antigravity_bin.as_deref(),
            ) {
                factories.insert(driver, Arc::new(factory));
            }
            // SDK engines (lane P2-S): Pi and OmO always; Cursor, OpenCode and Muse when the
            // engine helper is configured (GOAT2_ENGINE_HELPER_ENTRY, set by the Dev app).
            factories.extend(crate::engine::sdk::sdk_factories(
                data_dir,
                goat2_engine_sdk::HelperLaunch::from_env(),
            ));
        }
        EngineChoice::Fake => {
            factories.insert(
                "codex".to_owned(),
                Arc::new(FakeEngine::new(FakeScript {
                    turn_ms: 400,
                    ..FakeScript::default()
                })),
            );
        }
    }
    factories
}

/// The computer use engine's permission guide over the screen relay (G36 H3 part 2).
struct RelayGuide(std::sync::Arc<crate::screen::relay::TabRelay>);

#[async_trait::async_trait]
impl crate::cua::engine::PermissionGuide for RelayGuide {
    async fn show(
        &self,
        _thread: &goat2_contracts::ThreadId,
        permission: &'static str,
        app: &std::path::Path,
        name: &'static str,
        deadline: tokio::time::Instant,
    ) -> Option<String> {
        use goat2_contracts::screen_relay::{
            PermissionGuideBundlePath, PermissionGuideName, PermissionGuidePermission,
            PermissionGuideTarget,
        };
        let permission = match permission {
            "accessibility" => PermissionGuidePermission::Accessibility,
            "screen_recording" => PermissionGuidePermission::ScreenRecording,
            _ => return None,
        };
        let target = PermissionGuideTarget {
            bundle_path: PermissionGuideBundlePath::new(app.to_str()?.to_owned())?,
            name: PermissionGuideName::new(name)?,
        };
        self.0
            .show_permission_guide(permission, target, deadline)
            .await
            .open_id()
            .map(String::from)
    }

    async fn close(&self, id: &str) {
        self.0.close_permission_guide(id);
    }
}

/// `GOAT2_MAX_RUNS` parsed: unset or empty = None; otherwise 1..=MAX_CONCURRENT_RUNS.
fn max_runs_from_env() -> Result<Option<usize>, String> {
    parse_max_runs(std::env::var("GOAT2_MAX_RUNS").ok().as_deref())
}

fn memory_auto_download_from_env(real_engine: bool) -> bool {
    parse_memory_auto_download(
        real_engine,
        std::env::var("GOAT2_MEMORY_AUTO_DOWNLOAD").ok().as_deref(),
        std::env::var("GOAT2_OFFLINE").ok().as_deref(),
    )
}

fn parse_memory_auto_download(
    real_engine: bool,
    explicit: Option<&str>,
    offline: Option<&str>,
) -> bool {
    if let Some(val) = explicit {
        let normalized = val.trim().to_ascii_lowercase();
        if matches!(normalized.as_str(), "0" | "false" | "off" | "no") {
            return false;
        }
        if matches!(normalized.as_str(), "1" | "true" | "on" | "yes") {
            return true;
        }
    }
    if let Some(val) = offline
        && matches!(
            val.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    {
        return false;
    }
    real_engine
}

fn parse_max_runs(value: Option<&str>) -> Result<Option<usize>, String> {
    let max = goat2_contracts::limits::MAX_CONCURRENT_RUNS;
    match value.map(str::trim) {
        None | Some("") => Ok(None),
        Some(v) => match v.parse::<usize>() {
            Ok(n) if (1..=max).contains(&n) => Ok(Some(n)),
            _ => Err(format!("GOAT2_MAX_RUNS: expected 1..={max}")),
        },
    }
}

/// `GOAT2_AUTO_SETTLE_AFTER_SECS` parsed: unset or empty = None (keep the default); `off` =
/// Some(None) (automatic settlement off); a positive whole number of seconds = that quiet time.
fn auto_settle_after_from_env() -> Result<Option<Option<std::time::Duration>>, String> {
    parse_auto_settle_after(std::env::var_os("GOAT2_AUTO_SETTLE_AFTER_SECS").as_deref())
}

/// A non-UTF-8 value is refused too (never read as unset).
fn parse_auto_settle_after(
    raw: Option<&std::ffi::OsStr>,
) -> Result<Option<Option<std::time::Duration>>, String> {
    let refuse =
        || "GOAT2_AUTO_SETTLE_AFTER_SECS: expected a positive number of seconds or off".to_owned();
    let value = match raw {
        None => return Ok(None),
        Some(raw) => raw.to_str().ok_or_else(refuse)?,
    };
    match value.trim() {
        "" => Ok(None),
        "off" => Ok(Some(None)),
        v => match v.parse::<u64>() {
            Ok(secs) if secs > 0 => Ok(Some(Some(std::time::Duration::from_secs(secs)))),
            _ => Err(refuse()),
        },
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn service_environment_configuration_errors_never_echo_values() {
        let secret = "config-secret-canary";
        let max = super::parse_max_runs(Some(secret)).unwrap_err();
        let settle =
            super::parse_auto_settle_after(Some(std::ffi::OsStr::new(secret))).unwrap_err();
        assert!(max.contains("GOAT2_MAX_RUNS") && !max.contains(secret));
        assert!(settle.contains("GOAT2_AUTO_SETTLE_AFTER_SECS") && !settle.contains(secret));
    }

    /// host.json's secrets never reach Debug output, directly or through StartError.
    #[test]
    fn host_json_debug_redacts_the_token_and_the_relay_credential() {
        let record = HostJson {
            token: Some("TOKEN-SENTINEL".into()),
            screen_relay_credential: Some("RELAY-SENTINEL".into()),
            ..HostJson::default()
        };
        let error = StartError::AlreadyRunning {
            data_dir: "/d".into(),
            holder: Some(Box::new(record.clone())),
        };
        for printed in [
            format!("{record:?}"),
            format!("{error:?}"),
            error.to_string(),
        ] {
            assert!(!printed.contains("SENTINEL"), "{printed}");
        }
    }
    use super::test_support::fake_cfg;
    use super::*;

    /// G36 H3 part 2: with no capable desktop attached the relay sends no guide, so the
    /// adapter answers None and the engine shows nothing.
    #[tokio::test]
    async fn the_relay_guide_shows_nothing_without_a_desktop() {
        use crate::cua::engine::PermissionGuide;
        let guide = RelayGuide(std::sync::Arc::new(crate::screen::relay::TabRelay::new()));
        let shown = guide
            .show(
                &goat2_contracts::ThreadId::new("t"),
                "accessibility",
                std::path::Path::new(
                    "/Applications/GOAT 2 (Dev).app/Contents/Helpers/GOAT 2 Computer Use (Dev).app",
                ),
                "GOAT 2 Computer Use (Dev)",
                tokio::time::Instant::now() + std::time::Duration::from_secs(2),
            )
            .await;
        assert_eq!(shown, None);
        assert_eq!(
            guide
                .show(
                    &goat2_contracts::ThreadId::new("t"),
                    "microphone",
                    std::path::Path::new("/x.app"),
                    "GOAT 2 Computer Use (Dev)",
                    tokio::time::Instant::now() + std::time::Duration::from_secs(2),
                )
                .await,
            None
        );
        guide.close("unknown-id").await;
    }

    /// The raise never lowers the soft limit, stays within the hard limit and the cap, and a
    /// second call changes nothing. (Other tests in this process raise it too: host starts and
    /// require_open_files, so the first reading is only a lower bound.)
    #[cfg(unix)]
    #[test]
    fn raising_the_open_file_limit_never_lowers_it_and_is_idempotent() {
        let (soft, hard) = open_file_limits().unwrap();
        let (before, after) = raise_open_file_limit();
        assert!(before >= soft, "{before} below the earlier reading {soft}");
        assert!(after >= before, "lowered from {before} to {after}");
        assert!(after <= hard, "{after} over the hard limit {hard}");
        assert!(
            after <= open_file_cap().max(before),
            "{after} over the cap {}",
            open_file_cap()
        );
        assert_eq!(open_file_limits().unwrap(), (after, hard));
        assert_eq!(raise_open_file_limit(), (after, after));
        assert_eq!(open_file_limits().unwrap(), (after, hard));
    }

    #[test]
    fn max_runs_env_is_validated() {
        assert_eq!(parse_max_runs(None), Ok(None));
        assert_eq!(parse_max_runs(Some("")), Ok(None));
        assert_eq!(parse_max_runs(Some("2")), Ok(Some(2)));
        assert_eq!(parse_max_runs(Some("4")), Ok(Some(4)));
        assert!(parse_max_runs(Some("0")).is_err());
        assert!(parse_max_runs(Some("5")).is_err());
        assert!(parse_max_runs(Some("65")).is_err());
        assert!(parse_max_runs(Some("two")).is_err());
    }

    #[test]
    fn memory_auto_download_gates_on_real_engine_and_explicit_env_overrides() {
        // Default: fake/test engines never auto-download; real production hosts do.
        assert!(!super::parse_memory_auto_download(false, None, None));
        assert!(super::parse_memory_auto_download(true, None, None));
        // Offline env disables auto-download even on real production hosts.
        assert!(!super::parse_memory_auto_download(true, None, Some("1")));
        assert!(!super::parse_memory_auto_download(true, None, Some("true")));
        // Explicit GOAT2_MEMORY_AUTO_DOWNLOAD overrides defaults.
        assert!(!super::parse_memory_auto_download(true, Some("0"), None));
        assert!(!super::parse_memory_auto_download(true, Some("off"), None));
        assert!(super::parse_memory_auto_download(false, Some("1"), None));
        assert!(super::parse_memory_auto_download(
            false,
            Some("true"),
            Some("1")
        ));
    }

    #[test]
    fn auto_settle_after_env_is_validated() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::time::Duration;
        let parse = |v: &str| super::parse_auto_settle_after(Some(OsStr::new(v)));
        assert_eq!(super::parse_auto_settle_after(None), Ok(None));
        assert_eq!(parse(" "), Ok(None));
        assert_eq!(parse("off"), Ok(Some(None)));
        assert_eq!(parse("90"), Ok(Some(Some(Duration::from_secs(90)))));
        for bad in ["0", "-1", "1.5", "7d", "OFF"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        // Not UTF-8: refused, never read as unset.
        assert!(super::parse_auto_settle_after(Some(OsStr::from_bytes(b"9\xff"))).is_err());
    }

    use std::os::unix::process::CommandExt;

    /// A process group whose leader's command name (the `comm` in [process_identity]) is `name`,
    /// alive until killed (about 30 s at most). Panics if the leader does not stay alive.
    ///
    /// Linux: a shell script named `name` that sleeps about 30 s, one second at a time (the
    /// kernel names a script's process after the script).
    /// Never a symlink to /bin/sleep there: uutils coreutils (Ubuntu 26.04's /bin/sleep, one multicall
    /// binary) picks the utility from the name it was run by and exits at once ("Requested utility
    /// `codex` does not match executable name"). Never `exec sleep` either: that renames the leader.
    /// macOS: ps names a script's process after its interpreter (/bin/sh), so the leader is
    /// /bin/sleep run through a symlink named `name` (ps shows that link's path).
    fn group_named(dir: &Path, name: &str) -> std::process::Child {
        let path = dir.join(name);
        #[cfg(target_os = "linux")]
        let mut command = {
            use std::os::unix::fs::PermissionsExt;
            // About 30 s, like the macOS leader's sleep 30: a test that panics before its own
            // cleanup leaves no group behind for good.
            std::fs::write(
                &path,
                "#!/bin/sh\ni=0\nwhile [ $i -lt 30 ]; do sleep 1; i=$((i + 1)); done\n",
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::process::Command::new(&path)
        };
        #[cfg(not(target_os = "linux"))]
        let mut command = {
            std::os::unix::fs::symlink("/bin/sleep", &path).unwrap();
            let mut command = std::process::Command::new(&path);
            command.arg("30");
            command
        };
        command.process_group(0);
        // A script just written can be briefly busy (ETXTBSY) while a process another test forked
        // at that moment still holds the write descriptor; try again a few times.
        let mut tries = 0;
        let mut child = loop {
            match command.spawn() {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 50 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                spawned => break spawned.unwrap(),
            }
        };
        // Tests that expect the group to survive (or to be killed) mean nothing if it already
        // exited on its own.
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            child.try_wait().unwrap().is_none(),
            "{name} ({}) exited right after spawning",
            path.display()
        );
        child
    }

    fn alive(child: &mut std::process::Child) -> bool {
        child.try_wait().unwrap().is_none()
    }

    /// Opening the store can wait for a lock the previous host still held for a moment; engine
    /// groups that host recorded meanwhile are still cleaned up (host.json is read after the lock).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_host_that_waited_for_the_store_lock_kills_the_leftovers_recorded_meanwhile() {
        let dir = super::test_support::private_tempdir();
        let (held, _) = LaneAStore::open(dir.path()).unwrap();
        let mut codex = group_named(dir.path(), "codex");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let data = dir.path().to_path_buf();
        let starting = tokio::spawn(async move { start(fake_cfg(&data, 0)).await });
        // The new host is waiting for the lock; the old one records its engine group, then goes.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let record = HostJson {
            pid: 1,
            pgid: 1,
            engine_groups: vec![GroupRecord {
                pgid: codex.id() as i32,
                identity: process_identity(codex.id() as i32).unwrap(),
            }],
            ..HostJson::default()
        };
        std::fs::write(
            dir.path().join("host.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        drop(held);
        let running = starting.await.unwrap().unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(
            !alive(&mut codex),
            "the group recorded while the host waited is killed"
        );
        running.shutdown().await;
    }

    #[test]
    fn leftover_groups_are_killed_only_when_the_leader_identity_matches() {
        let dir = super::test_support::private_tempdir();
        let mut codex = group_named(dir.path(), "codex");
        let mut other = group_named(dir.path(), "sleepy");
        std::thread::sleep(std::time::Duration::from_millis(100));
        let record = |child: &std::process::Child| GroupRecord {
            pgid: child.id() as i32,
            identity: process_identity(child.id() as i32).unwrap(),
        };
        // `other` stands for a reused group id: same pgid and start time, but the leader recorded
        // was a `codex` engine. Only the command name tells them apart.
        let mut reused = record(&other);
        let now = reused.identity.clone();
        reused.identity = now.replace("sleepy", "codex");
        assert_ne!(reused.identity, now, "the identity names the leader: {now}");
        let previous = HostJson {
            pid: 1,
            pgid: 1,
            engine_groups: vec![record(&codex), reused],
            ..HostJson::default()
        };
        let report = kill_leftovers(&previous);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!alive(&mut codex), "recorded engine group killed: {report}");
        assert!(
            alive(&mut other),
            "a group whose identity changed is left alone: {report}"
        );
        let _ = other.kill();
    }

    #[test]
    fn a_late_older_snapshot_never_replaces_a_newer_one() {
        let dir = super::test_support::private_tempdir();
        let path = dir.path().join("host.json");
        let snapshots = HostJsonSnapshots::new(path.clone(), HostJson::default());
        let group = |pgid| GroupRecord {
            pgid,
            identity: format!("leader {pgid}"),
        };
        let (older, newer) = (1, 2);
        // The newer snapshot (two live engines) is written first; the older one (one engine)
        // finishes late and must not replace it.
        assert!(snapshots.write(newer, vec![group(10), group(11)]));
        assert!(!snapshots.write(older, vec![group(10)]));
        let on_disk = read_host_json(&path).unwrap();
        assert_eq!(on_disk.engine_groups, vec![group(10), group(11)]);
    }

    #[test]
    fn a_failed_write_does_not_count_as_written() {
        let dir = super::test_support::private_tempdir();
        let data = dir.path().join("data");
        let path = data.join("host.json");
        let snapshots = HostJsonSnapshots::new(path.clone(), HostJson::default());
        let group = |pgid| GroupRecord {
            pgid,
            identity: format!("leader {pgid}"),
        };
        // The data dir is missing: snapshot 2 cannot be written.
        assert!(!snapshots.write(2, vec![group(10), group(11)]));
        // Snapshot 1 is still newer than anything on disk, so it is written once it can be.
        prepare_data_dir(&data).unwrap();
        assert!(snapshots.write(1, vec![group(10)]));
        assert_eq!(
            read_host_json(&path).unwrap().engine_groups,
            vec![group(10)]
        );
    }

    #[test]
    fn the_real_engine_registers_codex_claude_and_the_acp_drivers() {
        let dir = super::test_support::private_tempdir();
        let cfg = |engine| HostConfig {
            data_dir: dir.path().to_path_buf(),
            port: 0,
            ui_token: None,
            engine,
            codex_bin: None,
            claude_bin: None,
            grok_bin: None,
            fx_bin: None,
            antigravity_bin: None,
            exit_on_stdin_close: false,
            owner: Default::default(),
            owner_id: None,
        };
        let real = super::built_in_factories(&cfg(EngineChoice::Codex), dir.path());
        // Codex, Claude, the ACP engines and the SDK engines that need no helper (Pi, OmO) always register;
        // Cursor, OpenCode and Muse only when GOAT2_ENGINE_HELPER_ENTRY is set (engine::sdk tests
        // cover both cases without reading this process's environment).
        let helper = std::env::var_os("GOAT2_ENGINE_HELPER_ENTRY").is_some();
        let mut expected = vec![
            "antigravity",
            "claudeAgent",
            "codex",
            "fx",
            "grok",
            "omo",
            "pi",
        ];
        if helper {
            expected.extend(["cursor", "muse", "opencode"]);
            expected.sort();
        }
        assert_eq!(
            real.keys().map(String::as_str).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            real["claudeAgent"].capabilities(),
            goat2_engine_claude::claude_capabilities()
        );
        use goat2_engine_acp::AcpFlavor;
        use goat2_engine_acp::agents::{antigravity::Antigravity, fx::Fx, grok::Grok};
        assert_eq!(real["grok"].capabilities(), Grok::default().capabilities());
        assert_eq!(real["fx"].capabilities(), Fx::default().capabilities());
        assert_eq!(
            real["antigravity"].capabilities(),
            Antigravity::default().capabilities()
        );
        assert!(dir.path().join("claude-home").is_dir());
        assert!(
            crate::engine::acp::antigravity_profile(dir.path())
                .join("antigravity-acp/settings.json")
                .is_file()
        );
        let fake = super::built_in_factories(&cfg(EngineChoice::Fake), dir.path());
        assert_eq!(fake.keys().collect::<Vec<_>>(), vec!["codex"]);
    }

    #[tokio::test]
    async fn a_second_host_is_refused_before_it_signals_anything() {
        let dir = super::test_support::private_tempdir();
        let cfg = |owner| HostConfig {
            data_dir: dir.path().to_path_buf(),
            port: 0,
            ui_token: Some("t".into()),
            engine: EngineChoice::Fake,
            codex_bin: None,
            claude_bin: None,
            grok_bin: None,
            fx_bin: None,
            antigravity_bin: None,
            exit_on_stdin_close: false,
            owner,
            owner_id: None,
        };
        let first = start(cfg(HostOwner::App)).await.unwrap();
        // The running host's engine group, as host.json would record it.
        let mut engine = group_named(dir.path(), "codex");
        std::thread::sleep(std::time::Duration::from_millis(100));
        let mut recorded = read_host_json(&dir.path().join("host.json")).unwrap();
        recorded.engine_groups = vec![GroupRecord {
            pgid: engine.id() as i32,
            identity: process_identity(engine.id() as i32).unwrap(),
        }];
        write_host_json(&dir.path().join("host.json"), &recorded).unwrap();
        // GOAT v1's thread store split (ADR-0024 "Before"): a headless `serve` beside the app's
        // server started a second store. Here it is refused and changes nothing.
        let second = start(cfg(HostOwner::Service)).await;
        // A SIGKILL lands asynchronously; give it time before looking.
        std::thread::sleep(std::time::Duration::from_millis(150));
        match &second {
            Err(StartError::AlreadyRunning {
                holder: Some(holder),
                ..
            }) => assert_eq!(holder.pid, std::process::id()),
            other => panic!("expected AlreadyRunning, got {:?}", other.as_ref().err()),
        }
        assert!(alive(&mut engine), "the running host's engine is untouched");
        let on_disk = read_host_json(&dir.path().join("host.json")).unwrap();
        assert_eq!(
            on_disk.instance, first.instance,
            "host.json still names the first host"
        );
        assert_eq!(on_disk.owner, HostOwner::App);
        let health = reqwest::get(format!("http://127.0.0.1:{}/health", first.ready.port))
            .await
            .unwrap();
        assert_eq!(health.status(), 200);
        let health: serde_json::Value = health.json().await.unwrap();
        assert_eq!(health["instance"], first.instance.as_str());
        let _ = engine.kill();
        first.shutdown().await;
    }

    // Final review 72d03cd886 finding 5: the owner log stays 0600 and bounded when it is trimmed,
    // also over a leftover temp file with a wider mode.
    #[test]
    fn a_trimmed_owner_log_stays_private_and_bounded() {
        use std::os::unix::fs::PermissionsExt;
        let dir = super::test_support::private_tempdir();
        let entry = |generation| OwnerGeneration {
            generation,
            owner: "app:install-a".into(),
            instance: "i".repeat(32),
            pid: 1,
            started_at_ms: 0,
        };
        let mut big = String::new();
        for generation in 0..1_000 {
            big.push_str(&serde_json::to_string(&entry(generation)).unwrap());
            big.push('\n');
        }
        std::fs::write(dir.path().join(OWNER_LOG), big).unwrap();
        let tmp = dir.path().join(format!("{OWNER_LOG}.tmp"));
        std::fs::write(&tmp, "").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
        append_owner_generation(dir.path(), &entry(1_000)).unwrap();
        let path = dir.path().join(OWNER_LOG);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let lines = std::fs::read_to_string(&path).unwrap().lines().count();
        assert_eq!(lines, 201, "the newest 200 lines plus this start");
        assert_eq!(last_owner_generation(dir.path()).unwrap().generation, 1_000);
    }

    // Lane R-L slice 1b: the ownership proof the app checks before replacing a host (v1 owner
    // log + runtime record): the owner log's last line, host.json and /health name the same start
    // and the app install that started it; a second start appends its own line.
    #[tokio::test]
    async fn owner_log_host_json_and_health_name_the_app_that_started_the_host() {
        let dir = super::test_support::private_tempdir();
        let mut cfg = fake_cfg(dir.path(), 0);
        cfg.owner_id = Some("install-1".into());
        let first = start(cfg).await.unwrap();
        let entry = last_owner_generation(dir.path()).unwrap();
        assert_eq!(entry.owner, "app:install-1");
        assert_eq!(entry.instance, first.instance);
        assert_eq!(entry.pid, std::process::id());
        let record = read_host_json(&dir.path().join("host.json")).unwrap();
        assert_eq!(record.owner_id.as_deref(), Some("install-1"));
        assert_eq!(record.generation, entry.generation);
        assert_eq!(record.started_at_ms, entry.started_at_ms);
        assert_eq!(record.data_dir, dir.path().display().to_string());
        let health: serde_json::Value =
            reqwest::get(format!("http://127.0.0.1:{}/health", first.ready.port))
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
        assert_eq!(health["ownerId"], "install-1");
        assert_eq!(health["instance"], first.instance.as_str());
        assert_eq!(health["dataDir"], dir.path().display().to_string());
        assert_eq!(health["startedAtMs"], entry.started_at_ms);
        assert_eq!(health["pgid"], record.pgid);
        first.shutdown().await;
        let second = start(fake_cfg(dir.path(), 0)).await.unwrap();
        let entry = last_owner_generation(dir.path()).unwrap();
        assert_eq!(entry.owner, "app", "a host started without an owner id");
        assert_eq!(entry.instance, second.instance);
        assert_eq!(
            std::fs::read_to_string(dir.path().join(OWNER_LOG))
                .unwrap()
                .lines()
                .count(),
            2
        );
        second.shutdown().await;
    }

    #[tokio::test]
    async fn status_is_running_only_when_the_host_json_server_answers_as_itself() {
        let dir = super::test_support::private_tempdir();
        assert_eq!(status(dir.path())["running"], false);
        let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
        let st = tokio::task::spawn_blocking({
            let dir = dir.path().to_path_buf();
            move || status(&dir)
        })
        .await
        .unwrap();
        assert_eq!(st["running"], true, "{st}");
        assert_eq!(st["owner"], "app");
        let record = read_host_json(&dir.path().join("host.json")).unwrap();
        assert_eq!(record.token.as_deref(), Some(running.ui_token.as_str()));
        assert_eq!(record.version, version());
        // A record whose port is answered by a different server (another data dir's host).
        let other_dir = super::test_support::private_tempdir();
        let other = start(fake_cfg(other_dir.path(), 0)).await.unwrap();
        let stale = HostJson {
            port: other.ready.port,
            ..record
        };
        write_host_json(&dir.path().join("host.json"), &stale).unwrap();
        let st = tokio::task::spawn_blocking({
            let dir = dir.path().to_path_buf();
            move || status(&dir)
        })
        .await
        .unwrap();
        assert_eq!(st["running"], false, "{st}");
        assert_eq!(st["reason"], "another server answers on the port");
        other.shutdown().await;
        running.shutdown().await;
    }

    #[tokio::test]
    async fn lifecycle_needs_the_token_detach_becomes_service_and_stop_is_signalled() {
        let dir = super::test_support::private_tempdir();
        let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
        let base = format!("http://127.0.0.1:{}", running.ready.port);
        let client = reqwest::Client::new();
        let anon = client
            .get(format!("{base}/lifecycle"))
            .send()
            .await
            .unwrap();
        assert_eq!(anon.status(), 401);
        let wrong = client
            .post(format!("{base}/lifecycle/stop"))
            .bearer_auth("nope")
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), 401);
        let st: serde_json::Value = client
            .get(format!("{base}/lifecycle"))
            .bearer_auth(&running.ui_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            st,
            json!({ "busyThreads": 0, "detached": false, "stopping": false })
        );
        let detach = client
            .post(format!("{base}/lifecycle/detach"))
            .bearer_auth(&running.ui_token)
            .send()
            .await
            .unwrap();
        assert_eq!(detach.status(), 200);
        assert!(running.lifecycle.detached());
        let record = read_host_json(&dir.path().join("host.json")).unwrap();
        assert_eq!(record.owner, HostOwner::Service);
        assert_eq!(record.instance, running.instance, "same server, new owner");
        let health: serde_json::Value = client
            .get(format!("{base}/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["owner"], "service");
        let data = dir.path().to_owned();
        assert!(
            !tokio::task::spawn_blocking(move || service_stopping(
                &data,
                std::process::id(),
                std::time::Duration::from_secs(2)
            ))
            .await
            .unwrap()
            .unwrap()
        );
        let data = dir.path().to_owned();
        assert!(
            tokio::task::spawn_blocking(move || service_stopping(
                &data,
                std::process::id().wrapping_add(1),
                std::time::Duration::from_secs(2)
            ))
            .await
            .unwrap()
            .is_err()
        );
        let stop = client
            .post(format!("{base}/lifecycle/stop"))
            .bearer_auth(&running.ui_token)
            .send()
            .await
            .unwrap();
        assert_eq!(stop.status(), 200);
        let data = dir.path().to_owned();
        assert!(
            tokio::task::spawn_blocking(move || service_stopping(
                &data,
                std::process::id(),
                std::time::Duration::from_secs(2)
            ))
            .await
            .unwrap()
            .unwrap()
        );
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            running.lifecycle.stopped(),
        )
        .await
        .expect("stop is signalled");
        running.shutdown().await;
    }

    // Review r1 finding 2: a planted host.json.tmp with mode 0644 must not carry the token out.
    #[cfg(unix)]
    #[test]
    fn host_json_is_private_even_over_a_planted_temp_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = super::test_support::private_tempdir();
        let path = dir.path().join("host.json");
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, b"planted").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
        let record = HostJson {
            token: Some("secret".into()),
            ..HostJson::default()
        };
        write_host_json(&path, &record).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            read_host_json(&path).unwrap().token.as_deref(),
            Some("secret")
        );
    }

    // Final review 570fbc8bc4 finding 5: stop sends the token only to the server host.json names,
    // after it answered as that record, and waits for that same instance.
    #[tokio::test]
    async fn stop_sends_its_token_only_to_the_recorded_instance() {
        let dir = super::test_support::private_tempdir();
        // (The success path runs the real binary: tests/stop_cli.rs.)
        // A record whose port is answered by another server: nothing is sent, it keeps running.
        let other_dir = super::test_support::private_tempdir();
        let other = start(fake_cfg(other_dir.path(), 0)).await.unwrap();
        let stale = HostJson {
            pid: std::process::id(),
            port: other.ready.port,
            instance: "not-the-one-answering".into(),
            token: Some(other.ui_token.clone()),
            ..HostJson::default()
        };
        write_host_json(&dir.path().join("host.json"), &stale).unwrap();
        let data = dir.path().to_path_buf();
        let refused = tokio::task::spawn_blocking(move || request_stop(&data))
            .await
            .unwrap();
        // Its pid (this test process) lives: an error (exit 1), not a quiet "not running".
        assert!(refused.is_err(), "{refused:?}");
        let stop_seen = tokio::time::timeout(
            std::time::Duration::from_millis(300),
            other.lifecycle.stopped(),
        )
        .await;
        assert!(stop_seen.is_err(), "the other server got no stop request");
        other.shutdown().await;
    }

    // Final review 30e7866181 finding 7 / a20d497715 finding 5: the token is staged in a new folder
    // only this user can enter (never a reused one), then renamed; nothing is left behind.
    #[cfg(unix)]
    #[test]
    fn host_json_is_staged_in_a_fresh_private_folder() {
        use std::os::unix::fs::PermissionsExt;
        let dir = super::test_support::private_tempdir();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = dir.path().join("host.json");
        let record = HostJson {
            token: Some("secret".into()),
            ..HostJson::default()
        };
        for _ in 0..3 {
            write_host_json(&path, &record).unwrap();
        }
        assert_eq!(
            read_host_json(&path).unwrap().token.as_deref(),
            Some("secret")
        );
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "host.json")
            .collect();
        assert!(left.is_empty(), "staging folders left: {left:?}");
        // The folder is private from its creation: mode 0700 before anything is written in it.
        let staged = private_staging_dir(&path).unwrap();
        let mode = std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        std::fs::remove_dir(&staged).unwrap();
    }

    // Final review a20d497715 finding 1: the host decides between detach and the app's stop.
    #[tokio::test]
    async fn the_host_arbitrates_detach_against_the_apps_stop() {
        let client = reqwest::Client::new();
        let post = |base: String, path: &'static str, token: String| {
            let client = client.clone();
            async move {
                client
                    .post(format!("{base}{path}"))
                    .bearer_auth(token)
                    .send()
                    .await
                    .unwrap()
                    .status()
                    .as_u16()
            }
        };
        // Detached first: the app's stop is refused and nothing stops.
        let dir = super::test_support::private_tempdir();
        let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
        let base = format!("http://127.0.0.1:{}", running.ready.port);
        let token = running.ui_token.clone();
        assert_eq!(
            post(base.clone(), "/lifecycle/detach", token.clone()).await,
            200
        );
        assert_eq!(
            post(base.clone(), "/lifecycle/stop-if-owned", token.clone()).await,
            409
        );
        let stop_seen = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            running.lifecycle.stopped(),
        )
        .await;
        assert!(
            stop_seen.is_err(),
            "a detached host is not stopped by the app"
        );
        // An explicit stop (the CLI) still ends it.
        assert_eq!(post(base, "/lifecycle/stop", token).await, 200);
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            running.lifecycle.stopped(),
        )
        .await
        .unwrap();
        running.shutdown().await;
        // The app's stop first: a late detach is refused.
        let dir = super::test_support::private_tempdir();
        let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
        let base = format!("http://127.0.0.1:{}", running.ready.port);
        let token = running.ui_token.clone();
        assert_eq!(
            post(base.clone(), "/lifecycle/stop-if-owned", token.clone()).await,
            200
        );
        assert_eq!(post(base, "/lifecycle/detach", token).await, 409);
        assert!(!running.lifecycle.detached());
        running.shutdown().await;
    }

    // Final review a65106bb77 finding 7: the token is staged only in a data dir this user alone can
    // change.
    #[test]
    fn host_json_is_refused_in_a_data_dir_others_can_change() {
        use std::os::unix::fs::PermissionsExt;
        let dir = super::test_support::private_tempdir();
        let path = dir.path().join("host.json");
        let record = HostJson {
            token: Some("secret".into()),
            ..HostJson::default()
        };
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(write_host_json(&path, &record).is_err());
        assert!(!path.exists());
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        write_host_json(&path, &record).unwrap();
    }

    // P5-N (lidge, umask 0002): an existing data dir of this user's that others may write to is
    // tightened at start (write bits only), and host.json is then written.
    #[test]
    fn an_existing_group_writable_data_dir_of_mine_is_tightened_then_holds_host_json() {
        use std::os::unix::fs::PermissionsExt;
        let top = super::test_support::private_tempdir();
        let data = top.path().join("data");
        std::fs::create_dir(&data).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o775)).unwrap();
        prepare_data_dir(&data).unwrap();
        let mode = std::fs::metadata(&data).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "only the group/other write bits go");
        let record = HostJson {
            token: Some("secret".into()),
            ..HostJson::default()
        };
        write_host_json(&data.join("host.json"), &record).unwrap();
    }

    // A missing data dir (and the missing folders above it) is created 0700, whatever the umask.
    #[test]
    fn a_new_data_dir_is_created_private() {
        use std::os::unix::fs::PermissionsExt;
        let top = super::test_support::private_tempdir();
        let data = top.path().join("above").join("data");
        prepare_data_dir(&data).unwrap();
        for dir in [top.path().join("above"), data.clone()] {
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", dir.display());
        }
        write_host_json(
            &data.join("host.json"),
            &HostJson {
                token: Some("secret".into()),
                ..HostJson::default()
            },
        )
        .unwrap();
    }

    // Final review 317a85e9ec finding 2: a data dir whose ACL lets others add or delete entries is
    // refused like a group-writable one.
    #[cfg(target_os = "macos")]
    #[test]
    fn host_json_is_refused_where_an_acl_lets_others_change_the_data_dir() {
        let dir = super::test_support::private_tempdir();
        let ok = std::process::Command::new("/bin/chmod")
            .args(["+a", "group:everyone allow add_file,delete_child"])
            .arg(dir.path())
            .status()
            .unwrap();
        assert!(ok.success());
        let path = dir.path().join("host.json");
        let record = HostJson {
            token: Some("secret".into()),
            ..HostJson::default()
        };
        assert!(write_host_json(&path, &record).is_err());
        assert!(!path.exists());
        // A read-only entry for others is not a change right.
        let _ = std::process::Command::new("/bin/chmod")
            .arg("-N")
            .arg(dir.path())
            .status();
        let _ = std::process::Command::new("/bin/chmod")
            .args(["+a", "group:everyone allow list,search"])
            .arg(dir.path())
            .status();
        write_host_json(&path, &record).unwrap();
    }

    // Final review f8e1ffddc3 finding 1: an inherited write ACL counts, and a symlinked data dir is
    // checked at its target.
    #[cfg(target_os = "macos")]
    #[test]
    fn inherited_acls_and_symlinked_data_dirs_are_checked_at_the_real_folder() {
        let top = super::test_support::private_tempdir();
        let ok = std::process::Command::new("/bin/chmod")
            .args([
                "+a",
                "group:everyone allow add_file,delete_child,directory_inherit",
            ])
            .arg(top.path())
            .status()
            .unwrap();
        assert!(ok.success());
        let data = top.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let listing = std::process::Command::new("/bin/ls")
            .arg("-led")
            .arg(&data)
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&listing.stdout).contains("inherited allow"),
            "setup: the data dir inherits the entry"
        );
        let record = HostJson {
            token: Some("secret".into()),
            ..HostJson::default()
        };
        assert!(write_host_json(&data.join("host.json"), &record).is_err());
        // A symlink to a folder with a direct write ACL: refused like the folder itself.
        let real = super::test_support::private_tempdir();
        let ok = std::process::Command::new("/bin/chmod")
            .args(["+a", "group:everyone allow add_file,delete_child"])
            .arg(real.path())
            .status()
            .unwrap();
        assert!(ok.success());
        let links = super::test_support::private_tempdir();
        let link = links.path().join("data");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        assert!(write_host_json(&link.join("host.json"), &record).is_err());
        assert!(!real.path().join("host.json").exists());
    }

    // Final review cdfd3e8de3 finding 3: a host.json that cannot be read is an error, not "nothing to
    // stop".
    #[test]
    fn service_stop_refuses_wrong_pid_owner_or_data_dir() {
        let dir = super::test_support::private_tempdir();
        let path = dir.path().join("host.json");
        let mut record = HostJson {
            pid: 42,
            owner: HostOwner::Service,
            data_dir: dir.path().to_string_lossy().into_owned(),
            ..HostJson::default()
        };
        for (pid, owner, data) in [
            (43, HostOwner::Service, record.data_dir.clone()),
            (42, HostOwner::App, record.data_dir.clone()),
            (42, HostOwner::Service, "foreign".to_owned()),
        ] {
            record.pid = pid;
            record.owner = owner;
            record.data_dir = data;
            std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
            assert!(
                request_stop_expecting(dir.path(), 42, std::time::Duration::from_secs(1))
                    .unwrap_err()
                    .contains("does not match")
            );
        }
    }

    #[test]
    fn stop_reports_an_unreadable_host_json() {
        let dir = super::test_support::private_tempdir();
        assert_eq!(request_stop(dir.path()).unwrap()["stopped"], false);
        std::fs::write(dir.path().join("host.json"), b"{").unwrap();
        assert!(request_stop(dir.path()).is_err());
    }

    // Final review finding 4: macOS ACLs are not the mode. A data dir whose ACL makes new files
    // readable by everyone must still give host.json no ACL entry at all.
    #[cfg(target_os = "macos")]
    #[test]
    fn host_json_drops_inherited_acl_entries_on_macos() {
        let dir = super::test_support::private_tempdir();
        let ok = std::process::Command::new("/bin/chmod")
            .args(["+a", "group:everyone allow read,file_inherit"])
            .arg(dir.path())
            .status()
            .unwrap();
        assert!(ok.success());
        let acl = |p: &Path| {
            let out = std::process::Command::new("/bin/ls")
                .arg("-le")
                .arg(p)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        // The setup works: a plain new file inherits the entry.
        let plain = dir.path().join("plain");
        std::fs::write(&plain, b"x").unwrap();
        assert!(acl(&plain).contains("everyone"), "{}", acl(&plain));
        let path = dir.path().join("host.json");
        let record = HostJson {
            token: Some("secret".into()),
            ..HostJson::default()
        };
        write_host_json(&path, &record).unwrap();
        assert!(!acl(&path).contains("everyone"), "{}", acl(&path));
    }

    // Final review finding 9: a server that trickles its answer cannot stretch the 2 s budget.
    #[test]
    fn a_local_request_has_one_deadline() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let _ = s.read(&mut buf);
            // One byte every 500 ms: every read is fast, the whole answer is slow.
            for b in b"HTTP/1.0 200 OK\r\n\r\n{}" {
                if s.write_all(&[*b]).is_err() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
        let started = std::time::Instant::now();
        assert!(local_request(port, "GET", "/health", None).is_none());
        assert!(started.elapsed() < std::time::Duration::from_millis(2_600));
    }

    // Review r1 finding 5: an engine-group snapshot finishing after shutdown must not recreate
    // host.json.
    #[test]
    fn no_snapshot_is_written_after_close() {
        let dir = super::test_support::private_tempdir();
        let path = dir.path().join("host.json");
        let base = HostJson {
            instance: "me".into(),
            ..HostJson::default()
        };
        let snapshots = HostJsonSnapshots::new(path.clone(), base);
        assert!(snapshots.write(1, Vec::new()));
        snapshots.close();
        assert!(!path.exists());
        assert!(!snapshots.write(2, Vec::new()), "late snapshot dropped");
        assert!(!path.exists());
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// A temp folder only this user can change, whatever the umask: tempfile's folders follow
    /// it (0775 under Ubuntu's default 0002), and host.json refuses a group-writable data dir.
    pub(crate) fn private_tempdir() -> tempfile::TempDir {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tempfile::Builder::new()
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()
                .unwrap()
        }
        #[cfg(not(unix))]
        tempfile::tempdir().unwrap()
    }

    pub(super) fn fake_cfg(dir: &Path, port: u16) -> HostConfig {
        HostConfig {
            data_dir: dir.to_path_buf(),
            port,
            ui_token: None,
            engine: EngineChoice::Fake,
            codex_bin: None,
            claude_bin: None,
            grok_bin: None,
            fx_bin: None,
            antigravity_bin: None,
            exit_on_stdin_close: false,
            owner: HostOwner::App,
            owner_id: None,
        }
    }

    /// A listener as Node or tokio opens it: SO_REUSEADDR on.
    pub(super) fn reuse_listen(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
        let socket = match addr {
            SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
            SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
        };
        #[cfg(unix)]
        socket.set_reuseaddr(true)?;
        socket.bind(addr)?;
        socket.listen(16)
    }
}

/// Port contract tests, on every OS (Windows: loopback exclusive, wildcard coexistence allowed).
#[cfg(test)]
mod port_tests {
    use super::test_support::{fake_cfg, reuse_listen};
    use super::*;
    use std::net::Ipv6Addr;

    // GOAT v1 "two servers on one port" (2026-11-18): a server already on *:PORT must keep the
    // host off PORT instead of the host listening on 127.0.0.1:PORT beside it.
    #[tokio::test]
    async fn a_server_already_on_the_port_keeps_the_host_off_it() {
        for wildcard in [
            SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
            #[cfg(unix)]
            SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
        ] {
            let Ok(other) = reuse_listen(wildcard) else {
                continue; // no IPv6 here
            };
            let port = other.local_addr().unwrap().port();
            let dir = super::test_support::private_tempdir();
            match start(fake_cfg(dir.path(), port)).await {
                Err(StartError::Failed(e)) => assert!(e.contains("already used"), "{e}"),
                Err(e) => panic!("{wildcard}: {e}"),
                Ok(running) => {
                    running.shutdown().await;
                    panic!("{wildcard}: the host listened beside another server on port {port}");
                }
            }
            assert!(
                read_host_json(&dir.path().join("host.json")).is_none(),
                "a host that did not serve writes no host.json"
            );
        }
    }

    // The other direction: while the host runs, a stray server cannot take its loopback port, nor
    // the wildcard address that captured v1's clients; and whatever else binds (Linux lets [::1]
    // and [::] in beside bound-only guards), 127.0.0.1 clients keep reaching this host.
    #[tokio::test]
    async fn while_the_host_runs_no_other_server_listens_on_its_port() {
        let dir = super::test_support::private_tempdir();
        let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
        let port = running.ready.port;
        // Loopback everywhere; the wildcard on unix only (Windows lets a wildcard bind in beside
        // the exclusive loopback listener, which cannot capture loopback clients).
        let mut refused: Vec<std::net::IpAddr> = vec![Ipv4Addr::LOCALHOST.into()];
        if cfg!(unix) {
            refused.push(Ipv4Addr::UNSPECIFIED.into());
        }
        for ip in refused {
            let addr = SocketAddr::new(ip, port);
            match reuse_listen(addr) {
                Ok(_) => panic!("a second server listened on {addr} beside the host"),
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {}
                // Winsock refuses a bind on an exclusive address with WSAEACCES.
                Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied => {}
                Err(e) => panic!("{addr}: {e}"),
            }
        }
        let mut others = Vec::new();
        for ip in [Ipv6Addr::UNSPECIFIED, Ipv6Addr::LOCALHOST] {
            // Refused on macOS; allowed on Linux. Either way it must not capture 127.0.0.1.
            if let Ok(other) = reuse_listen(SocketAddr::new(ip.into(), port)) {
                others.push(other);
            }
        }
        for _ in 0..5 {
            let health: serde_json::Value = reqwest::get(format!("http://127.0.0.1:{port}/health"))
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(health["instance"], running.instance.as_str());
        }
        drop(others);
        let instance = running.instance.as_str().to_owned();
        running.shutdown().await;
        released_by_this_host(port, &instance).await;
    }

    /// After shutdown nothing of this host listens on `port`. The bind is retried until a
    /// deadline: the port counts as released only when the bind succeeds, or when an HTTP server
    /// that is not this host instance answers on it (under load another test in this binary can
    /// bind port 0 and be handed the freed port). A timeout or a refused connection proves
    /// nothing (a silent listener or a bound-only guard of this host looks the same, and another
    /// test's short client socket lets go quickly), so it is retried; at the deadline it fails.
    async fn released_by_this_host(port: u16, instance: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(500))
            .build()
            .unwrap();
        loop {
            let why = match reuse_listen(SocketAddr::from((Ipv4Addr::LOCALHOST, port))) {
                Ok(listener) => return drop(listener),
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                    match client
                        .get(format!("http://127.0.0.1:{port}/health"))
                        .send()
                        .await
                    {
                        Ok(response) => match response.json::<serde_json::Value>().await {
                            Ok(h) if h["instance"] == instance => {
                                "this host still answers /health".to_owned()
                            }
                            // Another host instance, or an HTTP server that is not a host.
                            _ => return,
                        },
                        Err(e) => format!("in use, /health gave no answer: {e}"),
                    }
                }
                Err(e) => panic!("127.0.0.1:{port}: {e}"),
            };
            assert!(
                std::time::Instant::now() < deadline,
                "127.0.0.1:{port} not released after shutdown: {why}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    /// A local non-loopback address (no packet is sent), if this machine has one.
    fn lan_ip() -> Option<std::net::IpAddr> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        let ip = socket.local_addr().ok()?.ip();
        (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
    }

    // Review r1 finding 1: on macOS a server can still bind a LAN address at the host's port. It
    // never receives loopback connections: 127.0.0.1:PORT keeps reaching this host.
    #[tokio::test]
    async fn a_server_on_a_lan_address_at_the_port_never_gets_loopback_clients() {
        let Some(ip) = lan_ip() else { return };
        let dir = super::test_support::private_tempdir();
        let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
        let port = running.ready.port;
        let other = reuse_listen(SocketAddr::new(ip, port));
        for _ in 0..5 {
            let health: serde_json::Value = reqwest::get(format!("http://127.0.0.1:{port}/health"))
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(health["instance"], running.instance.as_str());
        }
        drop(other);
        running.shutdown().await;
    }
}
/// `goat2-host stop` decides "gone" from the process itself on every OS (Windows included: a
/// stale host.json left by an exited process is not an error).
#[cfg(test)]
mod stop_tests {
    use super::*;

    #[test]
    fn service_update_absence_refuses_unreadable_and_live_host_records() {
        let dir = tempfile::tempdir().unwrap();
        assert!(ensure_host_absent(dir.path()).is_ok());
        let path = dir.path().join("host.json");
        std::fs::write(&path, b"{").unwrap();
        assert!(ensure_host_absent(dir.path()).is_err());
        let record = HostJson {
            pid: std::process::id(),
            ..Default::default()
        };
        std::fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(ensure_host_absent(dir.path()).is_err());
        std::fs::remove_file(dir.path().join("host.json")).unwrap();
        let held = std::fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join("store.lock"))
            .unwrap();
        held.try_lock().unwrap();
        assert!(ensure_host_absent(dir.path()).is_err());
        held.unlock().unwrap();
    }

    #[test]
    fn process_gone_tells_a_live_process_from_an_exited_one() {
        assert_eq!(process_gone(std::process::id()), Some(false));
        #[cfg(unix)]
        let mut child = std::process::Command::new("true").spawn().unwrap();
        #[cfg(windows)]
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        // Exited but not reaped yet (a zombie): already gone for stop (review 317a85e9ec, 3).
        #[cfg(unix)]
        {
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert_eq!(process_gone(pid), Some(true), "an unreaped exited child");
        }
        child.wait().unwrap();
        assert_eq!(process_gone(pid), Some(true));
    }
}

#[cfg(test)]
mod fleet_cors_tests {
    use super::test_support::{fake_cfg, private_tempdir};
    use super::*;

    fn assert_cors_origin_headers(resp: &reqwest::Response, expected_origin: &str, ctx: &str) {
        assert_eq!(
            resp.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some(expected_origin),
            "{ctx}: expected Access-Control-Allow-Origin={expected_origin}"
        );
        assert_eq!(
            resp.headers().get("vary").and_then(|v| v.to_str().ok()),
            Some("Origin"),
            "{ctx}: expected Vary: Origin"
        );
    }

    #[tokio::test]
    async fn health_and_fleet_cors_preflight_and_response_headers() {
        let dir = private_tempdir();
        let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
        let port = running.ready.port;
        let base = format!("http://127.0.0.1:{port}");
        let token = running.ui_token.clone();
        let client = reqwest::Client::new();
        let evil_origin = "https://evil.example";

        let mut allowed_origins = vec![
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
            "goat2://app".to_owned(),
        ];
        if cfg!(debug_assertions) {
            allowed_origins.push("http://localhost:5733".to_owned());
        }

        // 1. OPTIONS preflight on /health and all /api/fleet/* routes.
        let routes = [
            ("/health", "GET, OPTIONS", "GET"),
            ("/api/fleet/drain-state", "GET, OPTIONS", "GET"),
            ("/api/fleet/cordon", "POST, OPTIONS", "POST"),
            ("/api/fleet/uncordon", "POST, OPTIONS", "POST"),
            ("/api/fleet/drain", "POST, OPTIONS", "POST"),
            ("/api/fleet/complete-drain", "POST, OPTIONS", "POST"),
        ];
        for (path, expected_methods, req_method) in routes {
            let url = format!("{base}{path}");
            for origin in &allowed_origins {
                let resp = client
                    .request(reqwest::Method::OPTIONS, &url)
                    .header("Origin", origin)
                    .header("Sec-Fetch-Site", "cross-site")
                    .header("Access-Control-Request-Method", req_method)
                    .header(
                        "Access-Control-Request-Headers",
                        "authorization, content-type",
                    )
                    .send()
                    .await
                    .unwrap();
                assert_eq!(
                    resp.status(),
                    reqwest::StatusCode::NO_CONTENT,
                    "OPTIONS {path} for allowed origin {origin} must return 204"
                );
                assert_cors_origin_headers(&resp, origin, &format!("OPTIONS {path}"));
                assert_eq!(
                    resp.headers()
                        .get("access-control-allow-methods")
                        .and_then(|v| v.to_str().ok()),
                    Some(expected_methods),
                    "OPTIONS {path} allow-methods mismatch"
                );
                let allow_headers = resp
                    .headers()
                    .get("access-control-allow-headers")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                assert!(
                    allow_headers.contains("authorization")
                        && allow_headers.contains("content-type"),
                    "OPTIONS {path} allow-headers must include authorization and content-type: {allow_headers}"
                );
                assert_eq!(
                    resp.headers()
                        .get("access-control-max-age")
                        .and_then(|v| v.to_str().ok()),
                    Some("600"),
                    "OPTIONS {path} max-age mismatch"
                );
            }

            let evil = client
                .request(reqwest::Method::OPTIONS, &url)
                .header("Origin", evil_origin)
                .send()
                .await
                .unwrap();
            assert_eq!(
                evil.status(),
                reqwest::StatusCode::FORBIDDEN,
                "OPTIONS {path} with disallowed origin must return 403"
            );
            assert!(
                evil.headers().get("access-control-allow-origin").is_none(),
                "OPTIONS {path} with disallowed origin must omit Access-Control-Allow-Origin"
            );
        }

        let origin = &allowed_origins[0];

        // 2. GET /health: allowed origin -> 200 + CORS, disallowed origin -> 403 + no ACAO,
        //    no origin -> 200 + no ACAO.
        let health_ok = client
            .get(format!("{base}/health"))
            .header("Origin", origin)
            .send()
            .await
            .unwrap();
        assert_eq!(health_ok.status(), reqwest::StatusCode::OK);
        assert_cors_origin_headers(&health_ok, origin, "GET /health");

        let health_evil = client
            .get(format!("{base}/health"))
            .header("Origin", evil_origin)
            .send()
            .await
            .unwrap();
        assert_eq!(health_evil.status(), reqwest::StatusCode::FORBIDDEN);
        assert!(
            health_evil
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );

        let health_plain = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(health_plain.status(), reqwest::StatusCode::OK);
        assert!(
            health_plain
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );

        // 3. GET /api/fleet/drain-state: both 200 and 401 carry CORS headers for allowed origins.
        let drain_state_ok = client
            .get(format!("{base}/api/fleet/drain-state"))
            .bearer_auth(&token)
            .header("Origin", origin)
            .send()
            .await
            .unwrap();
        assert_eq!(drain_state_ok.status(), reqwest::StatusCode::OK);
        assert_cors_origin_headers(&drain_state_ok, origin, "GET /api/fleet/drain-state 200");

        let drain_state_unauth = client
            .get(format!("{base}/api/fleet/drain-state"))
            .header("Origin", origin)
            .send()
            .await
            .unwrap();
        assert_eq!(
            drain_state_unauth.status(),
            reqwest::StatusCode::UNAUTHORIZED
        );
        assert_cors_origin_headers(
            &drain_state_unauth,
            origin,
            "GET /api/fleet/drain-state 401",
        );

        // 4. POST /api/fleet/*: 200, 409 (surface_to_http error), and 401 all carry CORS headers.
        let cordon_ok = client
            .post(format!("{base}/api/fleet/cordon"))
            .bearer_auth(&token)
            .header("Origin", origin)
            .json(&json!({ "nodeId": "node-cors-1" }))
            .send()
            .await
            .unwrap();
        assert_eq!(cordon_ok.status(), reqwest::StatusCode::OK);
        assert_cors_origin_headers(&cordon_ok, origin, "POST /api/fleet/cordon 200");

        let drain_ok = client
            .post(format!("{base}/api/fleet/drain"))
            .bearer_auth(&token)
            .header("Origin", origin)
            .json(&json!({ "nodeId": "node-cors-1" }))
            .send()
            .await
            .unwrap();
        assert_eq!(drain_ok.status(), reqwest::StatusCode::OK);
        assert_cors_origin_headers(&drain_ok, origin, "POST /api/fleet/drain 200");

        // Remote node with unknown active runs fails closed with 409 Conflict — must still carry CORS headers.
        let complete_conflict = client
            .post(format!("{base}/api/fleet/complete-drain"))
            .bearer_auth(&token)
            .header("Origin", origin)
            .json(&json!({ "nodeId": "node-cors-1" }))
            .send()
            .await
            .unwrap();
        assert_eq!(complete_conflict.status(), reqwest::StatusCode::CONFLICT);
        assert_cors_origin_headers(
            &complete_conflict,
            origin,
            "POST /api/fleet/complete-drain 409",
        );

        let uncordon_ok = client
            .post(format!("{base}/api/fleet/uncordon"))
            .bearer_auth(&token)
            .header("Origin", origin)
            .json(&json!({ "nodeId": "node-cors-1" }))
            .send()
            .await
            .unwrap();
        assert_eq!(uncordon_ok.status(), reqwest::StatusCode::OK);
        assert_cors_origin_headers(&uncordon_ok, origin, "POST /api/fleet/uncordon 200");

        // Also exercise 200 OK on complete-drain for the local machine (0 active runs).
        if let Some(local) = crate::api::WsHost::this_machine(&running.host) {
            let registry = crate::control::machine::drain_registry_for_host(&running.host);
            registry.begin_drain(&local.node_id, 1).unwrap();
            let complete_ok = client
                .post(format!("{base}/api/fleet/complete-drain"))
                .bearer_auth(&token)
                .header("Origin", origin)
                .json(&json!({ "nodeId": local.node_id }))
                .send()
                .await
                .unwrap();
            assert_eq!(complete_ok.status(), reqwest::StatusCode::OK);
            assert_cors_origin_headers(&complete_ok, origin, "POST /api/fleet/complete-drain 200");
        }

        // Unauthenticated POST with valid JSON returns 401 + CORS headers.
        for path in [
            "/api/fleet/cordon",
            "/api/fleet/uncordon",
            "/api/fleet/drain",
            "/api/fleet/complete-drain",
        ] {
            let unauth = client
                .post(format!("{base}{path}"))
                .header("Origin", origin)
                .json(&json!({ "nodeId": "node-cors-1" }))
                .send()
                .await
                .unwrap();
            assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
            assert_cors_origin_headers(&unauth, origin, &format!("POST {path} 401"));
        }

        // 5. Standalone fleet_control_router (without http_guard::middleware) still rejects
        //    disallowed Origin on OPTIONS with 403 and omits ACAO.
        let standalone_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let standalone_port = standalone_listener.local_addr().unwrap().port();
        let standalone_router = fleet_control_router(
            running.host.clone(),
            token.clone(),
            crate::http_guard::HttpGuard::for_server(standalone_port),
        );
        let standalone_task = tokio::spawn(async move {
            let _ = axum::serve(standalone_listener, standalone_router).await;
        });
        for path in ["/api/fleet/drain-state", "/api/fleet/cordon"] {
            let standalone_evil = client
                .request(
                    reqwest::Method::OPTIONS,
                    format!("http://127.0.0.1:{standalone_port}{path}"),
                )
                .header("Origin", evil_origin)
                .send()
                .await
                .unwrap();
            assert_eq!(
                standalone_evil.status(),
                reqwest::StatusCode::FORBIDDEN,
                "standalone OPTIONS {path} with disallowed origin must return 403"
            );
            assert!(
                standalone_evil
                    .headers()
                    .get("access-control-allow-origin")
                    .is_none()
            );
        }
        standalone_task.abort();
        let _ = standalone_task.await;

        running.shutdown().await;
    }

    #[tokio::test]
    async fn fleet_post_authenticates_before_parsing_json_body() {
        let dir = private_tempdir();
        let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
        let port = running.ready.port;
        let base = format!("http://127.0.0.1:{port}");
        let token = running.ui_token.clone();
        let origin = format!("http://127.0.0.1:{port}");
        let client = reqwest::Client::new();

        for path in [
            "/api/fleet/cordon",
            "/api/fleet/uncordon",
            "/api/fleet/drain",
            "/api/fleet/complete-drain",
        ] {
            let url = format!("{base}{path}");

            // Unauthenticated + malformed JSON + wrong Content-Type -> 401 (never 400/415/422) + CORS.
            let unauth_malformed = client
                .post(&url)
                .header("Origin", &origin)
                .header("Content-Type", "text/plain")
                .body("{not valid json")
                .send()
                .await
                .unwrap();
            assert_eq!(
                unauth_malformed.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "unauthenticated POST {path} with malformed JSON + text/plain must return 401"
            );
            assert_cors_origin_headers(
                &unauth_malformed,
                &origin,
                &format!("unauth malformed POST {path}"),
            );

            // Wrong bearer token + empty body -> 401 + CORS.
            let wrong_token = client
                .post(&url)
                .bearer_auth("wrong-token")
                .header("Origin", &origin)
                .header("Content-Type", "application/json")
                .body("")
                .send()
                .await
                .unwrap();
            assert_eq!(
                wrong_token.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "wrong-token POST {path} with empty body must return 401"
            );
            assert_cors_origin_headers(&wrong_token, &origin, &format!("wrong-token POST {path}"));

            // Authenticated + malformed JSON -> 400 Bad Request + CORS + structured error JSON.
            let authed_malformed = client
                .post(&url)
                .bearer_auth(&token)
                .header("Origin", &origin)
                .header("Content-Type", "application/json")
                .body("{not valid json")
                .send()
                .await
                .unwrap();
            assert_eq!(
                authed_malformed.status(),
                reqwest::StatusCode::BAD_REQUEST,
                "authenticated POST {path} with malformed JSON must return 400"
            );
            assert_cors_origin_headers(
                &authed_malformed,
                &origin,
                &format!("authed malformed POST {path}"),
            );
            let err_body: serde_json::Value = authed_malformed.json().await.unwrap();
            assert_eq!(err_body["status"], "error");
            assert_eq!(err_body["error"]["code"], "invalid_request");
        }

        running.shutdown().await;
    }
}
