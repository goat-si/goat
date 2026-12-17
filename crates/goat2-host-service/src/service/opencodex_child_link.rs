//! OpenCodex Child link over Pen 2 (peer RPC `opencodex_child_link`, capability `opencodex.child_link/1`): this
//! machine as an ephemeral OpenCodex Child (OpenCodex `link.ephemeral/1`) of a Home that asked over Pen.
//!
//! - attach: under this machine's new-work hold, the `child_flight` shared with the fenced Child sync, and a lock
//!   shared by every GOAT host using the same OpenCodex home: `ocx-child connect status` must say disconnected; then a
//!   supervised `goat2-pen forward` bound to the Home's exact Pen identity ([forward]), then
//!   `ocx-child attach --key-stdin` ([ocx::attach]), then `connect status` must name this link.
//! - detach: the owner only, `ocx-child detach --json --expect-link`, then the forward stops.
//! - status: what is supervised, never a secret.
//!
//! Credential boundary (a deliberate, owner-approved exception to "credentials never cross Pen 2"): the link's data
//! key arrives once inside the Noise-encrypted peer RPC and leaves GOAT only on `ocx-child`'s stdin. GOAT never writes
//! it to disk, a log, a trace, an error, argv, the environment or an answer; `ocx-child` keeps it in its own state.
//!
//! The non-secret record ([record]) lets a restarted host pick the link up again, and keeps an attach or detach whose
//! outcome is not known `uncertain` until its owner detaches.

mod forward;
mod monitor;
mod ocx;
mod record;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use goat2_contracts::opencodex_child_link::{
    OpenCodexChildLinkState, OpenCodexChildLinkStatus, OpenCodexLinkKey, is_open_codex_key_id,
    is_open_codex_link_id,
};
use serde::{Deserialize, Serialize};

pub use record::RECORD_FILE;
use record::{Phase, Record};

/// The lowest port either end may use (`ocx-child` refuses a tunnel port below it).
pub const MIN_PORT: u16 = 1024;

/// Deadlines and restart bounds.
#[derive(Debug, Clone)]
pub struct ChildLinkConfig {
    /// From starting the forward to its `forwarding` line.
    pub ready_timeout: Duration,
    /// `ocx-child attach` (it fetches the Home's settings through the tunnel).
    pub attach_timeout: Duration,
    /// `ocx-child detach`.
    pub detach_timeout: Duration,
    /// `ocx-child connect status`.
    pub status_timeout: Duration,
    /// How long a forward whose stdin closed may take to end before it is killed.
    pub stop_grace: Duration,
    /// First wait before a forward restart; it doubles up to [Self::backoff_max].
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    /// Failures in a row (each sooner than [Self::healthy_after]) before the forward is given up.
    pub max_quick_failures: u32,
    pub healthy_after: Duration,
    /// How often the owner's place in this machine's mesh is checked again while attached.
    pub owner_check_every: Duration,
}

impl Default for ChildLinkConfig {
    fn default() -> Self {
        Self {
            ready_timeout: Duration::from_secs(15),
            attach_timeout: Duration::from_secs(120),
            detach_timeout: Duration::from_secs(60),
            status_timeout: Duration::from_secs(20),
            stop_grace: Duration::from_secs(3),
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            max_quick_failures: 5,
            healthy_after: Duration::from_secs(30),
            owner_check_every: Duration::from_secs(30),
        }
    }
}

/// The Home that attached the link: the Pen identity its request arrived with (the session's proven Noise key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinkOwner {
    pub node_id: String,
    pub device_id: String,
    pub noise_pub: String,
}

/// Whether the owner still has its place in this machine's mesh (bound, enabled, same Noise key, full peer).
pub trait OwnerCheck: Send + Sync + 'static {
    fn still_owner(&self, owner: &LinkOwner) -> bool;
}

/// The programs and files an attach uses on this machine (found by the host).
#[derive(Debug, Clone)]
pub struct ChildLinkPrograms {
    /// This channel's `goat2-pen`.
    pub pen: Option<PathBuf>,
    /// The variable naming the Pen node's folder for that binary, and the folder.
    pub pen_home_env: &'static str,
    pub pen_home: PathBuf,
    /// OpenCodex Remote Link's `ocx-child`.
    pub ocx_child: Option<PathBuf>,
    /// The homes `ocx-child` changes (OpenCodex and Codex, as it resolves them); an attach or detach holds the lock
    /// inside each ([home_lock_file]).
    pub lock_homes: Vec<PathBuf>,
}

/// The lock file inside one of the homes `ocx-child` changes (`<home>/.goat2-child-link.lock`). Every GOAT host that
/// reaches the same home directory, through whatever `$HOME`, variable, `..` or symlinked ancestor, opens the same
/// file (the same inode) and so takes the same lock.
#[must_use]
pub fn home_lock_file(home: &Path) -> PathBuf {
    home.join(".goat2-child-link.lock")
}

/// The user home `ocx-child` resolves: `$HOME`, else `%USERPROFILE%` (OpenCodex `platform.rs resolve_user_home`).
#[must_use]
pub fn ocx_user_home() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .find_map(|key| std::env::var_os(key).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

/// The OpenCodex home `ocx-child` uses: `$OPENCODEX_HOME`, else `<user home>/.opencodex` (OpenCodex `platform.rs`).
#[must_use]
pub fn effective_opencodex_home(user_home: &Path) -> PathBuf {
    std::env::var_os("OPENCODEX_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| user_home.join(".opencodex"), PathBuf::from)
}

/// The Codex home `ocx-child` changes: `$CODEX_HOME`, else `<user home>/.codex` (OpenCodex `platform.rs`).
#[must_use]
pub fn effective_codex_home(user_home: &Path) -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| user_home.join(".codex"), PathBuf::from)
}

/// Where `ocx-child` is planted, in the order OpenCodex Remote Link uses (`~/.local/bin`, `~/.cache/opencodex/bin`,
/// then PATH; on Windows `link_child_files`, then PATH).
#[must_use]
pub fn locate_ocx_child(user_home: Option<&Path>) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "ocx-child.exe"
    } else {
        "ocx-child"
    };
    let mut fixed: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        fixed = super::runtime_install_windows::link_child_files(
            std::env::var_os("LOCALAPPDATA").as_deref(),
            std::env::var_os("USERPROFILE").as_deref(),
        );
    } else if let Some(home) = user_home {
        fixed.push(home.join(".local").join("bin").join(name));
        fixed.push(home.join(".cache").join("opencodex").join("bin").join(name));
    }
    fixed.into_iter().find(|p| p.is_file()).or_else(|| {
        let path = std::env::var_os("PATH")?;
        goat2_engine_api::path_env::executable_folders(&path)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
    })
}

/// Why an attach or detach was refused or failed. Fixed reasons only: no process output is passed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    InvalidRequest,
    Busy,
    ShuttingDown,
    AlreadyAttached,
    Uncertain,
    NotOwner,
    OwnerRevoked,
    LinkMismatch,
    UnmanagedAttachment,
    OcxChildStateUnknown,
    PenMissing,
    OcxChildMissing,
    RecordUnwritable,
    HomeUnusable,
    ForwardFailed,
    AttachFailed(Option<i32>),
    AttachUnverified,
    DetachFailed(Option<i32>),
    DetachResidual,
}

impl Refusal {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::Busy => "busy",
            Self::ShuttingDown => "shutting_down",
            Self::AlreadyAttached => "already_attached",
            Self::Uncertain => "uncertain",
            Self::NotOwner => "not_owner",
            Self::OwnerRevoked => "owner_revoked",
            Self::LinkMismatch => "link_mismatch",
            Self::UnmanagedAttachment => "unmanaged_attachment",
            Self::OcxChildStateUnknown => "ocx_child_state_unknown",
            Self::PenMissing => "pen_missing",
            Self::OcxChildMissing => "ocx_child_missing",
            Self::RecordUnwritable => "record_unwritable",
            Self::HomeUnusable => "opencodex_home_unusable",
            Self::ForwardFailed => "forward_failed",
            Self::AttachFailed(_) => "attach_failed",
            Self::AttachUnverified => "attach_unverified",
            Self::DetachFailed(_) => "detach_failed",
            Self::DetachResidual => "detach_residual",
        }
    }

    #[must_use]
    pub fn message(self) -> String {
        let code =
            |c: Option<i32>| c.map_or_else(|| "no exit code".to_owned(), |c| format!("exit {c}"));
        match self {
            Self::InvalidRequest => "the link id, key id or ports are not valid".to_owned(),
            Self::Busy => {
                "another OpenCodex link change or sync runs on this machine, or work runs here"
                    .to_owned()
            }
            Self::ShuttingDown => "this machine's GOAT host is stopping".to_owned(),
            Self::AlreadyAttached => {
                "this machine already supervises another OpenCodex link; detach it first".to_owned()
            }
            Self::Uncertain => {
                "an earlier attach or detach did not finish; its owner must detach first".to_owned()
            }
            Self::NotOwner => "another machine attached this link".to_owned(),
            Self::OwnerRevoked => {
                "the asking machine is no longer a bound full peer of this machine".to_owned()
            }
            Self::LinkMismatch => "this machine's OpenCodex Child is on another link".to_owned(),
            Self::UnmanagedAttachment => {
                "this machine's OpenCodex Child is already attached to a link GOAT did not make"
                    .to_owned()
            }
            Self::OcxChildStateUnknown => "ocx-child did not say whether it is attached".to_owned(),
            Self::PenMissing => "this machine has no goat2-pen for its Pen channel".to_owned(),
            Self::OcxChildMissing => {
                "OpenCodex Remote Link's ocx-child is not installed on this machine".to_owned()
            }
            Self::HomeUnusable => {
                "the OpenCodex or Codex home is a symlink, not a folder, or cannot be created"
                    .to_owned()
            }
            Self::RecordUnwritable => {
                "could not write the link record in this host's data folder".to_owned()
            }
            Self::ForwardFailed => "goat2-pen forward did not start listening".to_owned(),
            Self::AttachFailed(c) => format!("ocx-child attach failed ({})", code(c)),
            Self::AttachUnverified => {
                "ocx-child attach ended but does not report this link".to_owned()
            }
            Self::DetachFailed(c) => format!("ocx-child detach failed ({})", code(c)),
            Self::DetachResidual => "ocx-child detach left recovery records behind".to_owned(),
        }
    }

    #[must_use]
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::Busy | Self::ForwardFailed | Self::OcxChildStateUnknown
        )
    }
}

/// An attach as the Home asked for it (the key stays in its zeroizing wrapper until it is written to stdin).
#[derive(Debug)]
pub struct AttachRequest {
    pub link_id: String,
    pub api_key_id: String,
    pub key: OpenCodexLinkKey,
    pub tunnel_port: u16,
    pub home_listener_port: u16,
}

struct Monitor {
    stop: tokio::sync::watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

struct Session {
    record: Record,
    /// An attach or detach of this session runs now.
    in_flight: bool,
    /// An earlier attach or detach (or a host restart) left an outcome GOAT cannot know: only the owner's detach
    /// settles it, and nothing is forwarded meanwhile.
    uncertain: bool,
    forward_running: bool,
    forward_pid: Option<u32>,
    restarts: u32,
    failed: Option<&'static str>,
    monitor: Option<Monitor>,
    /// The forward of an attach still running `ocx-child attach` (shutdown stops it).
    pending: Option<forward::Forward>,
}

impl Session {
    fn new(record: Record) -> Self {
        Self {
            record,
            in_flight: false,
            uncertain: false,
            forward_running: false,
            forward_pid: None,
            restarts: 0,
            failed: None,
            monitor: None,
            pending: None,
        }
    }

    fn uncertain(record: Record) -> Self {
        let mut session = Self::new(record);
        session.uncertain = true;
        session
    }

    fn state(&self) -> OpenCodexChildLinkState {
        match (self.record.phase, self.in_flight) {
            (Phase::Attaching, true) => OpenCodexChildLinkState::Attaching,
            (Phase::Detaching, true) => OpenCodexChildLinkState::Detaching,
            _ if self.uncertain => OpenCodexChildLinkState::Uncertain,
            (Phase::Attached, _) if self.failed.is_some() => OpenCodexChildLinkState::Failed,
            (Phase::Attached, _) => OpenCodexChildLinkState::Attached,
            _ => OpenCodexChildLinkState::Uncertain,
        }
    }

    fn status(&self, caller: &LinkOwner) -> OpenCodexChildLinkStatus {
        let mut status = OpenCodexChildLinkStatus::detached();
        status.state = self.state();
        if self.record.owner == *caller {
            status.owned_by_caller = true;
            status.link_id = Some(self.record.link_id.clone());
            status.tunnel_port = Some(self.record.tunnel_port);
            status.home_listener_port = Some(self.record.home_listener_port);
            status.forward_running = self.forward_running;
            status.forward_pid = self.forward_pid.filter(|_| self.forward_running);
            status.forward_restarts = self.restarts;
            status.last_error = self.failed.map(str::to_owned);
        }
        status
    }
}

#[derive(Default)]
struct State {
    closed: bool,
    /// The record file exists but could not be read: nothing is attached or detached until it is fixed by hand.
    unreadable_record: bool,
    session: Option<Session>,
}

type Shared = Arc<Mutex<State>>;

fn lock(state: &Shared) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Supervises this machine's one OpenCodex Child link (see the module docs).
pub struct ChildLinkSupervisor {
    config: ChildLinkConfig,
    state: Shared,
    /// One attach, detach or restore at a time on this host.
    ops: tokio::sync::Mutex<()>,
    /// Shared with the fenced Child sync: an attach or detach and a sync never overlap.
    child_flight: Arc<tokio::sync::Mutex<()>>,
    /// The host's data folder: the record and this channel's Pen node live there.
    data_dir: std::sync::OnceLock<PathBuf>,
    /// Closes this machine's admission of new work while an attach or detach runs (unset in tests: nothing is held).
    activity: std::sync::OnceLock<Arc<dyn super::fleet_updater::ActivityReader>>,
    /// The record was picked up once ([Self::restore_once]).
    restored: tokio::sync::OnceCell<()>,
    /// True once the host stops: a forward still getting ready gives up, and nothing new is published.
    closing: tokio::sync::watch::Sender<bool>,
}

/// The cross-host locks of one attach or detach, held while it lives.
struct HomeLock {
    _files: Vec<std::fs::File>,
}

/// How long each lock is waited for. A process this host is starting can hold a copy of a lock's descriptor until it
/// execs (a fork from another thread), so a just released lock may look held for a moment; a lock another host holds
/// for its own attach or detach is still held past this.
const HOME_LOCK_WAIT: Duration = Duration::from_secs(2);

/// Opens a home for its lock as `ocx-child` would use it: a symlinked home is refused (`ocx-child` refuses it too), a
/// missing one is created this user's alone (Unix 0700; Windows the owner-only descriptor
/// `ocx-child` gives a home it creates), and an existing one keeps its permissions. The lock file itself is opened
/// without following a link, and anything but a regular file is refused.
fn open_home_lock(home: &Path) -> Result<std::fs::File, Refusal> {
    let is_folder = |meta: &std::fs::Metadata| meta.is_dir() && !is_link(meta);
    match std::fs::symlink_metadata(home) {
        Ok(meta) if !is_folder(&meta) => return Err(Refusal::HomeUnusable),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            goat2_engine_api::private_fs::create_private_dir_all(home)
                .map_err(|_| Refusal::HomeUnusable)?;
            match std::fs::symlink_metadata(home) {
                Ok(meta) if is_folder(&meta) => {}
                _ => return Err(Refusal::HomeUnusable),
            }
        }
        Err(_) => return Err(Refusal::HomeUnusable),
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    #[cfg(windows)]
    {
        /// FILE_FLAG_OPEN_REPARSE_POINT: open a link put in its place as itself, never its target.
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, OPEN_REPARSE_POINT);
    }
    let file = options
        .open(home_lock_file(home))
        .map_err(|_| Refusal::HomeUnusable)?;
    match file.metadata() {
        Ok(meta) if meta.is_file() && !is_link(&meta) => Ok(file),
        _ => Err(Refusal::HomeUnusable),
    }
}

/// A symlink, or on Windows any reparse point (a junction too), as `ocx-child`'s `reject_symlink` refuses them.
fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        /// FILE_ATTRIBUTE_REPARSE_POINT
        const REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// The identity of a home's lock: one directory reached twice (the same home under two names) is locked once. Unix:
/// the lock file's device and inode; elsewhere the home's canonical path (it exists by now).
fn file_identity(file: &std::fs::File, home: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = file.metadata() {
            return format!("{}:{}", meta.dev(), meta.ino());
        }
    }
    let _ = file;
    std::fs::canonicalize(home)
        .unwrap_or_else(|_| home.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

async fn home_lock(homes: &[PathBuf]) -> Result<HomeLock, Refusal> {
    let mut opened: Vec<(String, std::fs::File)> = Vec::with_capacity(homes.len());
    for home in homes {
        let file = open_home_lock(home)?;
        let identity = file_identity(&file, home);
        if !opened.iter().any(|(seen, _)| *seen == identity) {
            opened.push((identity, file));
        }
    }
    // A fixed order across hosts: by identity.
    opened.sort_by(|a, b| a.0.cmp(&b.0));
    let mut files = Vec::with_capacity(opened.len());
    for (_, file) in opened {
        let deadline = tokio::time::Instant::now() + HOME_LOCK_WAIT;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock)
                    if tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(_) => return Err(Refusal::Busy),
            }
        }
        files.push(file);
    }
    Ok(HomeLock { _files: files })
}

type Admitted<'a> = (
    tokio::sync::MutexGuard<'a, ()>,
    tokio::sync::OwnedMutexGuard<()>,
    PathBuf,
);

impl ChildLinkSupervisor {
    #[must_use]
    pub fn new(config: ChildLinkConfig, child_flight: Arc<tokio::sync::Mutex<()>>) -> Self {
        Self {
            config,
            state: Arc::default(),
            ops: tokio::sync::Mutex::new(()),
            child_flight,
            data_dir: std::sync::OnceLock::new(),
            activity: std::sync::OnceLock::new(),
            restored: tokio::sync::OnceCell::new(),
            closing: tokio::sync::watch::channel(false).0,
        }
    }

    /// The host's data folder (the record is `<dataDir>/[RECORD_FILE]`). The first call wins; without it nothing is
    /// attached.
    pub fn set_data_dir(&self, dir: PathBuf) {
        let _ = self.data_dir.set(dir);
    }

    #[must_use]
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.get().map(PathBuf::as_path)
    }

    fn record_path(&self) -> Option<PathBuf> {
        self.data_dir().map(|dir| dir.join(RECORD_FILE))
    }

    /// How an attach or detach keeps new work out of this machine until it has settled. The first call wins.
    pub fn set_activity(&self, activity: Arc<dyn super::fleet_updater::ActivityReader>) {
        let _ = self.activity.set(activity);
    }

    /// This machine's new-work hold, or busy while anything works here.
    fn hold(&self) -> Result<Option<Box<dyn Send + Sync>>, Refusal> {
        match self.activity.get() {
            Some(activity) => activity.hold_local().map(Some).ok_or(Refusal::Busy),
            None => Ok(None),
        }
    }

    /// What this machine supervises, as `caller` may see it (link details only to the exact owner identity).
    #[must_use]
    pub fn status(&self, caller: &LinkOwner) -> OpenCodexChildLinkStatus {
        let state = lock(&self.state);
        state
            .session
            .as_ref()
            .map_or_else(OpenCodexChildLinkStatus::detached, |s| s.status(caller))
    }

    fn admit(&self) -> Result<Admitted<'_>, Refusal> {
        let ops = self.ops.try_lock().map_err(|_| Refusal::Busy)?;
        let flight = Arc::clone(&self.child_flight)
            .try_lock_owned()
            .map_err(|_| Refusal::Busy)?;
        let state = lock(&self.state);
        if state.closed {
            return Err(Refusal::ShuttingDown);
        }
        if state.unreadable_record {
            return Err(Refusal::Uncertain);
        }
        drop(state);
        let path = self.record_path().ok_or(Refusal::RecordUnwritable)?;
        Ok((ops, flight, path))
    }

    /// Attaches this machine for `owner`, keeping new work out until the attach has settled. `check` runs again
    /// before anything changes, before the key is handed on, and before the attach is reported.
    pub async fn attach(
        &self,
        owner: LinkOwner,
        request: AttachRequest,
        programs: &ChildLinkPrograms,
        check: Arc<dyn OwnerCheck>,
    ) -> Result<OpenCodexChildLinkStatus, Refusal> {
        if !is_open_codex_link_id(&request.link_id)
            || !is_open_codex_key_id(&request.api_key_id)
            || request.tunnel_port < MIN_PORT
            || request.home_listener_port < MIN_PORT
        {
            return Err(Refusal::InvalidRequest);
        }
        let (_ops, _flight, path) = self.admit()?;
        {
            let state = lock(&self.state);
            if let Some(session) = &state.session {
                let r = &session.record;
                let same = r.owner == owner
                    && r.link_id == request.link_id
                    && r.tunnel_port == request.tunnel_port
                    && r.home_listener_port == request.home_listener_port;
                return match session.state() {
                    OpenCodexChildLinkState::Attached if same => Ok(session.status(&owner)),
                    OpenCodexChildLinkState::Uncertain => Err(Refusal::Uncertain),
                    _ => Err(Refusal::AlreadyAttached),
                };
            }
        }
        let pen = programs.pen.clone().ok_or(Refusal::PenMissing)?;
        let ocx_path = programs.ocx_child.clone().ok_or(Refusal::OcxChildMissing)?;
        let _home = home_lock(&programs.lock_homes).await?;
        let _hold = self.hold()?;
        match ocx::connect_status(&ocx_path, self.config.status_timeout).await {
            ocx::Connect::Disconnected => {}
            ocx::Connect::Connected { .. } => return Err(Refusal::UnmanagedAttachment),
            ocx::Connect::Unknown => return Err(Refusal::OcxChildStateUnknown),
        }
        // Before anything changes: the host is not stopping and the asker still holds its place here.
        self.still_allowed(&check, &owner)?;
        let AttachRequest {
            link_id,
            api_key_id,
            key,
            tunnel_port,
            home_listener_port,
        } = request;
        let mut record = Record::new(
            owner.clone(),
            link_id.clone(),
            tunnel_port,
            home_listener_port,
        );
        record::save(&path, &record).map_err(|_| Refusal::RecordUnwritable)?;
        {
            let mut session = Session::new(record.clone());
            session.in_flight = true;
            lock(&self.state).session = Some(session);
        }
        let spec = forward::ForwardSpec {
            pen,
            pen_home_env: programs.pen_home_env,
            pen_home: programs.pen_home.clone(),
            node_id: owner.node_id.clone(),
            noise_pub: owner.noise_pub.clone(),
            tunnel_port,
            home_listener_port,
        };
        let started = forward::start(&spec, &self.config, self.closing.subscribe()).await;
        // A forward that did not start, a host that is stopping, or an asker that lost its place: nothing reaches
        // ocx-child, and nothing stays behind. Otherwise the forward is parked in the session, where a shutdown finds
        // and stops it while ocx-child runs.
        let parked = match started {
            Ok(fwd) => match self.still_allowed(&check, &owner) {
                Ok(()) => match self.park(fwd) {
                    None => Ok(()),
                    Some(fwd) => Err((Some(fwd), Refusal::ShuttingDown)),
                },
                Err(refusal) => Err((Some(fwd), refusal)),
            },
            Err(()) if *self.closing.borrow() => Err((None, Refusal::ShuttingDown)),
            Err(()) => Err((None, Refusal::ForwardFailed)),
        };
        if let Err((fwd, refusal)) = parked {
            if let Some(fwd) = fwd {
                fwd.stop(self.config.stop_grace).await;
            }
            let _ = record::remove(&path);
            lock(&self.state).session = None;
            return Err(refusal);
        }
        let end = ocx::attach(
            &ocx_path,
            &link_id,
            &api_key_id,
            &key,
            tunnel_port,
            self.config.attach_timeout,
        )
        .await;
        drop(key);
        let refusal = match end {
            ocx::End::Exited(Some(0)) => {
                match ocx::connect_status(&ocx_path, self.config.status_timeout).await {
                    ocx::Connect::Connected {
                        link_id: Some(id),
                        tunnel_port: Some(port),
                    } if id == link_id && port == tunnel_port => None,
                    _ => Some(Refusal::AttachUnverified),
                }
            }
            // Refused before it changed anything (usage or the credential's shape).
            ocx::End::Exited(Some(2)) | ocx::End::NotStarted => {
                let fwd = lock(&self.state)
                    .session
                    .as_mut()
                    .and_then(|s| s.pending.take());
                if let Some(fwd) = fwd {
                    fwd.stop(self.config.stop_grace).await;
                }
                let _ = record::remove(&path);
                lock(&self.state).session = None;
                return Err(if end == ocx::End::NotStarted {
                    Refusal::OcxChildMissing
                } else {
                    Refusal::AttachFailed(Some(2))
                });
            }
            ocx::End::Exited(code) => Some(Refusal::AttachFailed(code)),
            ocx::End::TimedOut => Some(Refusal::AttachFailed(None)),
        };
        let refusal = refusal.or_else(|| self.still_allowed(&check, &owner).err());
        // Published (record `attached` on disk and the monitor) under the lock shutdown takes, which is also where the
        // parked forward is taken back: either shutdown took and stopped it, or this sees shutdown and keeps nothing.
        // Every other outcome keeps the `attaching` record for the owner's detach (uncertain).
        let published = {
            let mut state = lock(&self.state);
            let fwd = state.session.as_mut().and_then(|s| s.pending.take());
            match (refusal, fwd) {
                (None, Some(fwd)) if !state.closed => {
                    record.phase = Phase::Attached;
                    if record::save(&path, &record).is_err() {
                        Err((Some(fwd), Refusal::RecordUnwritable))
                    } else {
                        let monitor = self.spawn_monitor(spec, owner.clone(), check, Some(fwd));
                        let session = state
                            .session
                            .get_or_insert_with(|| Session::new(record.clone()));
                        session.record = record;
                        session.in_flight = false;
                        session.monitor = Some(monitor);
                        Ok(session.status(&owner))
                    }
                }
                (None, fwd) => Err((fwd, Refusal::ShuttingDown)),
                (Some(refusal), fwd) => Err((fwd, refusal)),
            }
        };
        match published {
            Ok(status) => {
                tracing::info!(link_id = %link_id, tunnel_port, home_listener_port, "OpenCodex Child link attached");
                Ok(status)
            }
            Err((fwd, refusal)) => {
                if let Some(fwd) = fwd {
                    fwd.stop(self.config.stop_grace).await;
                }
                self.update(|s| {
                    s.in_flight = false;
                    s.uncertain = true;
                    s.forward_running = false;
                    s.forward_pid = None;
                });
                Err(refusal)
            }
        }
    }

    /// Not stopping, and `owner` still holds its place here.
    fn still_allowed(&self, check: &Arc<dyn OwnerCheck>, owner: &LinkOwner) -> Result<(), Refusal> {
        if *self.closing.borrow() {
            Err(Refusal::ShuttingDown)
        } else if !check.still_owner(owner) {
            Err(Refusal::OwnerRevoked)
        } else {
            Ok(())
        }
    }

    /// Parks a ready forward in the session (where shutdown finds it); gives it back when the host is stopping.
    fn park(&self, fwd: forward::Forward) -> Option<forward::Forward> {
        let mut state = lock(&self.state);
        if state.closed {
            return Some(fwd);
        }
        let Some(session) = state.session.as_mut() else {
            return Some(fwd);
        };
        session.forward_running = true;
        session.forward_pid = fwd.pid;
        session.pending = Some(fwd);
        None
    }

    /// Detaches the link `caller` attached, keeping new work out meanwhile. With nothing supervised it changes nothing
    /// and answers detached. Once it begins, whatever ocx-child answers, the forward stops; only a clean detach
    /// forgets the record.
    pub async fn detach(
        &self,
        caller: &LinkOwner,
        link_id: &str,
        programs: &ChildLinkPrograms,
        check: Arc<dyn OwnerCheck>,
    ) -> Result<OpenCodexChildLinkStatus, Refusal> {
        if !is_open_codex_link_id(link_id) {
            return Err(Refusal::InvalidRequest);
        }
        let (_ops, _flight, path) = self.admit()?;
        {
            let state = lock(&self.state);
            let Some(session) = &state.session else {
                return Ok(OpenCodexChildLinkStatus::detached());
            };
            if session.record.owner != *caller {
                return Err(Refusal::NotOwner);
            }
            if session.record.link_id != link_id {
                return Err(Refusal::LinkMismatch);
            }
        }
        let ocx_path = programs.ocx_child.clone().ok_or(Refusal::OcxChildMissing)?;
        let _home = home_lock(&programs.lock_homes).await?;
        let _hold = self.hold()?;
        // After the waits, before anything changes.
        self.still_allowed(&check, caller)?;
        let mut record = lock(&self.state)
            .session
            .as_ref()
            .map(|s| s.record.clone())
            .ok_or(Refusal::Uncertain)?;
        record.phase = Phase::Detaching;
        record::save(&path, &record).map_err(|_| Refusal::RecordUnwritable)?;
        let monitor = {
            let mut state = lock(&self.state);
            state.session.as_mut().and_then(|s| {
                s.record.phase = Phase::Detaching;
                s.in_flight = true;
                s.monitor.take()
            })
        };
        // The forward stops first: from here on ocx-child talks to nobody, whatever its detach answers.
        stop_monitor(monitor).await;
        self.update(|s| {
            s.forward_running = false;
            s.forward_pid = None;
        });
        // Begun: a refusal from here keeps the record (`detaching`, uncertain) for the owner's next detach.
        let refusal = match self.still_allowed(&check, caller) {
            Err(refusal) => Some(refusal),
            Ok(()) => match ocx::detach(&ocx_path, link_id, self.config.detach_timeout).await {
                ocx::End::Exited(Some(0)) => None,
                ocx::End::Exited(Some(5)) => Some(Refusal::LinkMismatch),
                ocx::End::Exited(Some(6)) => Some(Refusal::DetachResidual),
                ocx::End::Exited(code) => Some(Refusal::DetachFailed(code)),
                ocx::End::TimedOut => Some(Refusal::DetachFailed(None)),
                ocx::End::NotStarted => Some(Refusal::OcxChildMissing),
            },
        };
        if let Some(refusal) = refusal {
            self.update(|s| {
                s.in_flight = false;
                s.uncertain = true;
            });
            return Err(refusal);
        }
        lock(&self.state).session = None;
        let _ = record::remove(&path);
        tracing::info!(link_id = %link_id, "OpenCodex Child link detached");
        Ok(OpenCodexChildLinkStatus::detached())
    }

    /// Once per host, before anything else touches the link: picks up the record. Only an `attached` record that
    /// `ocx-child` still reports, for an owner that still holds its place, gets its forward back; every other record
    /// stays uncertain until its owner detaches (an interrupted attach or detach may still need OpenCodex's recovery).
    pub async fn restore_once(&self, programs: &ChildLinkPrograms, check: Arc<dyn OwnerCheck>) {
        self.restored
            .get_or_init(|| self.restore(programs, check))
            .await;
    }

    async fn restore(&self, programs: &ChildLinkPrograms, check: Arc<dyn OwnerCheck>) {
        let _ops = self.ops.lock().await;
        if lock(&self.state).closed {
            return;
        }
        let Some(path) = self.record_path() else {
            return;
        };
        let record = match record::load(&path) {
            Ok(Some(record)) => record,
            Ok(None) => return,
            Err(_) => {
                tracing::warn!(
                    "the OpenCodex Child link record cannot be read: attach and detach stay refused"
                );
                lock(&self.state).unreadable_record = true;
                return;
            }
        };
        let connect = match &programs.ocx_child {
            Some(ocx_path) => ocx::connect_status(ocx_path, self.config.status_timeout).await,
            None => ocx::Connect::Unknown,
        };
        let reported = matches!(
            &connect,
            ocx::Connect::Connected { link_id: Some(id), tunnel_port: Some(port) }
                if *id == record.link_id && *port == record.tunnel_port
        );
        let mut state = lock(&self.state);
        if state.closed {
            return;
        }
        if record.phase != Phase::Attached || !reported {
            state.session = Some(Session::uncertain(record));
            return;
        }
        let mut session = Session::new(record.clone());
        let Some(pen) = programs.pen.clone() else {
            session.failed = Some("pen_missing");
            state.session = Some(session);
            return;
        };
        if !check.still_owner(&record.owner) {
            session.failed = Some("owner_revoked");
            state.session = Some(session);
            return;
        }
        let spec = forward::ForwardSpec {
            pen,
            pen_home_env: programs.pen_home_env,
            pen_home: programs.pen_home.clone(),
            node_id: record.owner.node_id.clone(),
            noise_pub: record.owner.noise_pub.clone(),
            tunnel_port: record.tunnel_port,
            home_listener_port: record.home_listener_port,
        };
        session.monitor = Some(self.spawn_monitor(spec, record.owner.clone(), check, None));
        state.session = Some(session);
    }

    /// Host shutdown: no new attach, restore or restart; a forward still getting ready gives up; the running forward and
    /// the one an attach in flight has parked stop (the monitor is joined); then admitted operations get
    /// [ChildLinkConfig::stop_grace] to settle. An attach still in `ocx-child attach` settles by itself (bounded by its
    /// deadline), keeps no forward, and leaves its record `attaching` (uncertain). `ocx-child` stays attached for the
    /// next start.
    pub async fn shutdown(&self) {
        let (monitor, pending) = {
            let mut state = lock(&self.state);
            state.closed = true;
            self.closing.send_replace(true);
            match state.session.as_mut() {
                Some(s) => (s.monitor.take(), s.pending.take()),
                None => (None, None),
            }
        };
        stop_monitor(monitor).await;
        if let Some(fwd) = pending {
            fwd.stop(self.config.stop_grace).await;
        }
        self.update(|s| {
            s.forward_running = false;
            s.forward_pid = None;
        });
        let _ = tokio::time::timeout(self.config.stop_grace, self.ops.lock()).await;
    }

    fn update(&self, change: impl FnOnce(&mut Session)) {
        set(&self.state, change);
    }

    fn spawn_monitor(
        &self,
        spec: forward::ForwardSpec,
        owner: LinkOwner,
        check: Arc<dyn OwnerCheck>,
        first: Option<forward::Forward>,
    ) -> Monitor {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let watch = monitor::Watch {
            state: Arc::clone(&self.state),
            config: self.config.clone(),
            spec,
            owner,
            check,
            closing: self.closing.subscribe(),
        };
        let task = tokio::spawn(monitor::run(watch, first, stopped));
        Monitor { stop, task }
    }
}

async fn stop_monitor(monitor: Option<Monitor>) {
    if let Some(monitor) = monitor {
        let _ = monitor.stop.send(true);
        let _ = monitor.task.await;
    }
}

fn set(state: &Shared, change: impl FnOnce(&mut Session)) {
    if let Some(session) = lock(state).session.as_mut() {
        change(session);
    }
}

#[cfg(all(test, unix))]
#[path = "opencodex_child_link_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    /// A missing home under a folder anyone may write to is created this user's alone (the descriptor ocx-child
    /// gives a home it creates), never with the parent's inherited entries.
    #[tokio::test]
    async fn a_missing_home_is_created_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("opencodex-home");
        drop(home_lock(std::slice::from_ref(&home)).await.unwrap());
        assert!(goat2_engine_api::owner_acl::is_owner_only(&home).unwrap());
        // One home named twice is locked once.
        let alias = dir
            .path()
            .join("opencodex-home")
            .join("..")
            .join("opencodex-home");
        assert!(home_lock(&[home.clone(), alias]).await.is_ok());
    }
}
