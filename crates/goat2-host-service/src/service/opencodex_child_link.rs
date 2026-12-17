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
    /// The lock shared by every GOAT host of this user that uses the same OpenCodex home ([opencodex_home_lock]).
    pub lock_file: PathBuf,
}

/// The lock file for an OpenCodex home: `<home>/.cache/goat2/locks/opencodex-child-link-<hash>.lock`, the hash being
/// the first 16 hex digits of the SHA-256 of the home's path (canonical when it exists).
#[must_use]
pub fn opencodex_home_lock(user_home: &Path, opencodex_home: &Path) -> PathBuf {
    use sha2::{Digest as _, Sha256};
    let path =
        std::fs::canonicalize(opencodex_home).unwrap_or_else(|_| opencodex_home.to_path_buf());
    let digest = Sha256::digest(path.to_string_lossy().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    user_home
        .join(".cache")
        .join("goat2")
        .join("locks")
        .join(format!("opencodex-child-link-{hex}.lock"))
}

/// The OpenCodex home `ocx-child` uses: `$OPENCODEX_HOME`, else `<home>/.opencodex` (OpenCodex `platform.rs`).
#[must_use]
pub fn effective_opencodex_home(user_home: &Path) -> PathBuf {
    std::env::var_os("OPENCODEX_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| user_home.join(".opencodex"), PathBuf::from)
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
    LinkMismatch,
    UnmanagedAttachment,
    OcxChildStateUnknown,
    PenMissing,
    OcxChildMissing,
    RecordUnwritable,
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
            Self::LinkMismatch => "link_mismatch",
            Self::UnmanagedAttachment => "unmanaged_attachment",
            Self::OcxChildStateUnknown => "ocx_child_state_unknown",
            Self::PenMissing => "pen_missing",
            Self::OcxChildMissing => "ocx_child_missing",
            Self::RecordUnwritable => "record_unwritable",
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
    forward_running: bool,
    forward_pid: Option<u32>,
    restarts: u32,
    failed: Option<&'static str>,
    monitor: Option<Monitor>,
}

impl Session {
    fn new(record: Record) -> Self {
        Self {
            record,
            in_flight: false,
            forward_running: false,
            forward_pid: None,
            restarts: 0,
            failed: None,
            monitor: None,
        }
    }

    fn state(&self) -> OpenCodexChildLinkState {
        match (self.record.phase, self.in_flight) {
            (Phase::Attaching, true) => OpenCodexChildLinkState::Attaching,
            (Phase::Detaching, true) => OpenCodexChildLinkState::Detaching,
            (Phase::Attached, _) if self.failed.is_some() => OpenCodexChildLinkState::Failed,
            (Phase::Attached, _) => OpenCodexChildLinkState::Attached,
            _ => OpenCodexChildLinkState::Uncertain,
        }
    }

    fn status(&self, caller_node_id: &str) -> OpenCodexChildLinkStatus {
        let mut status = OpenCodexChildLinkStatus::detached();
        status.state = self.state();
        if self.record.owner.node_id == caller_node_id {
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
}

/// The cross-host lock of one OpenCodex home, held while it lives.
struct HomeLock {
    _file: std::fs::File,
}

fn home_lock(path: &Path) -> Result<HomeLock, Refusal> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|_| Refusal::Busy)?;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|_| Refusal::Busy)?;
    match file.try_lock() {
        Ok(()) => Ok(HomeLock { _file: file }),
        Err(_) => Err(Refusal::Busy),
    }
}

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

    /// What this machine supervises, as `caller_node_id` may see it.
    #[must_use]
    pub fn status(&self, caller_node_id: &str) -> OpenCodexChildLinkStatus {
        let state = lock(&self.state);
        state
            .session
            .as_ref()
            .map_or_else(OpenCodexChildLinkStatus::detached, |s| {
                s.status(caller_node_id)
            })
    }

    fn admit(
        &self,
    ) -> Result<
        (
            tokio::sync::MutexGuard<'_, ()>,
            tokio::sync::OwnedMutexGuard<()>,
            PathBuf,
        ),
        Refusal,
    > {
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

    /// Attaches this machine for `owner`, keeping new work out until the attach has settled.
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
                    OpenCodexChildLinkState::Attached | OpenCodexChildLinkState::Failed if same => {
                        Ok(session.status(&owner.node_id))
                    }
                    OpenCodexChildLinkState::Uncertain => Err(Refusal::Uncertain),
                    _ => Err(Refusal::AlreadyAttached),
                };
            }
        }
        let pen = programs.pen.clone().ok_or(Refusal::PenMissing)?;
        let ocx_path = programs.ocx_child.clone().ok_or(Refusal::OcxChildMissing)?;
        let _home = home_lock(&programs.lock_file)?;
        let _hold = self.hold()?;
        match ocx::connect_status(&ocx_path, self.config.status_timeout).await {
            ocx::Connect::Disconnected => {}
            ocx::Connect::Connected { .. } => return Err(Refusal::UnmanagedAttachment),
            ocx::Connect::Unknown => return Err(Refusal::OcxChildStateUnknown),
        }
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
        let Ok(fwd) =
            forward::start(&spec, self.config.ready_timeout, self.config.stop_grace).await
        else {
            let _ = record::remove(&path);
            lock(&self.state).session = None;
            return Err(Refusal::ForwardFailed);
        };
        let pid = fwd.pid;
        self.update(|s| {
            s.forward_running = true;
            s.forward_pid = pid;
        });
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
                fwd.stop(self.config.stop_grace).await;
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
        if let Some(refusal) = refusal {
            // The outcome is not known: the record stays `attaching` (uncertain) for the owner's detach.
            fwd.stop(self.config.stop_grace).await;
            self.update(|s| {
                s.in_flight = false;
                s.forward_running = false;
                s.forward_pid = None;
            });
            return Err(refusal);
        }
        record.phase = Phase::Attached;
        let saved = record::save(&path, &record);
        let monitor = self.spawn_monitor(spec, owner.clone(), check, Some(fwd));
        let status = {
            let mut state = lock(&self.state);
            let session = state
                .session
                .get_or_insert_with(|| Session::new(record.clone()));
            session.record = record;
            session.in_flight = false;
            session.monitor = Some(monitor);
            if saved.is_err() {
                session.failed = Some("record_unwritable");
            }
            session.status(&owner.node_id)
        };
        tracing::info!(link_id = %link_id, tunnel_port, home_listener_port, "OpenCodex Child link attached");
        Ok(status)
    }

    /// Detaches the link `caller` attached, keeping new work out meanwhile. With nothing supervised it changes nothing
    /// and answers detached.
    pub async fn detach(
        &self,
        caller: &LinkOwner,
        link_id: &str,
        programs: &ChildLinkPrograms,
    ) -> Result<OpenCodexChildLinkStatus, Refusal> {
        if !is_open_codex_link_id(link_id) {
            return Err(Refusal::InvalidRequest);
        }
        let (_ops, _flight, path) = self.admit()?;
        let mut record = {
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
            session.record.clone()
        };
        let ocx_path = programs.ocx_child.clone().ok_or(Refusal::OcxChildMissing)?;
        let _home = home_lock(&programs.lock_file)?;
        let _hold = self.hold()?;
        record.phase = Phase::Detaching;
        record::save(&path, &record).map_err(|_| Refusal::RecordUnwritable)?;
        self.update(|s| {
            s.record.phase = Phase::Detaching;
            s.in_flight = true;
        });
        let end = ocx::detach(&ocx_path, link_id, self.config.detach_timeout).await;
        let refusal = match end {
            ocx::End::Exited(Some(0)) => None,
            ocx::End::Exited(Some(5)) => Some(Refusal::LinkMismatch),
            ocx::End::Exited(Some(6)) => Some(Refusal::DetachResidual),
            ocx::End::Exited(code) => Some(Refusal::DetachFailed(code)),
            ocx::End::TimedOut => Some(Refusal::DetachFailed(None)),
            ocx::End::NotStarted => Some(Refusal::OcxChildMissing),
        };
        if let Some(refusal) = refusal {
            self.update(|s| s.in_flight = false);
            return Err(refusal);
        }
        let monitor = lock(&self.state).session.take().and_then(|s| s.monitor);
        stop_monitor(monitor).await;
        let _ = record::remove(&path);
        tracing::info!(link_id = %link_id, "OpenCodex Child link detached");
        Ok(OpenCodexChildLinkStatus::detached())
    }

    /// Once per host, before anything else touches the link: picks up the record. An attached link whose owner still
    /// holds its place and that `ocx-child` still reports gets its forward back; a link `ocx-child` no longer has is
    /// forgotten; anything else is uncertain.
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
        match connect {
            ocx::Connect::Disconnected => {
                let _ = record::remove(&path);
                return;
            }
            ocx::Connect::Connected {
                link_id: Some(id),
                tunnel_port: Some(port),
            } if record.phase == Phase::Attached
                && id == record.link_id
                && port == record.tunnel_port => {}
            _ => {
                lock(&self.state).session = Some(Session::new(record));
                return;
            }
        }
        let mut session = Session::new(record.clone());
        let Some(pen) = programs.pen.clone() else {
            session.failed = Some("pen_missing");
            lock(&self.state).session = Some(session);
            return;
        };
        if !check.still_owner(&record.owner) {
            session.failed = Some("owner_revoked");
            lock(&self.state).session = Some(session);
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
        lock(&self.state).session = Some(session);
        let monitor = self.spawn_monitor(spec, record.owner.clone(), check, None);
        self.update(|s| s.monitor = Some(monitor));
    }

    /// Host shutdown: no new attach or restart; the forward stops (`ocx-child` stays attached for the next start).
    pub async fn shutdown(&self) {
        let monitor = {
            let mut state = lock(&self.state);
            state.closed = true;
            state.session.as_mut().and_then(|s| s.monitor.take())
        };
        stop_monitor(monitor).await;
    }

    fn update(&self, change: impl FnOnce(&mut Session)) {
        if let Some(session) = lock(&self.state).session.as_mut() {
            change(session);
        }
    }

    fn spawn_monitor(
        &self,
        spec: forward::ForwardSpec,
        owner: LinkOwner,
        check: Arc<dyn OwnerCheck>,
        first: Option<forward::Forward>,
    ) -> Monitor {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(monitor(
            Arc::clone(&self.state),
            self.config.clone(),
            spec,
            owner,
            check,
            first,
            stopped,
        ));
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

/// Keeps the forward running while the link is attached: restarts it with backoff after it ends, gives up after
/// [ChildLinkConfig::max_quick_failures] quick failures in a row, and stops it once the owner loses its place.
async fn monitor(
    state: Shared,
    config: ChildLinkConfig,
    spec: forward::ForwardSpec,
    owner: LinkOwner,
    check: Arc<dyn OwnerCheck>,
    mut current: Option<forward::Forward>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let mut quick_failures = 0u32;
    let mut owner_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + config.owner_check_every,
        config.owner_check_every,
    );
    loop {
        if *stop.borrow() {
            if let Some(fwd) = current.take() {
                fwd.stop(config.stop_grace).await;
            }
            return;
        }
        let started = tokio::time::Instant::now();
        let ended_by_itself = match current.as_mut() {
            Some(fwd) => {
                tokio::select! {
                    _ = stop.changed() => false,
                    () = fwd.wait() => true,
                    _ = owner_tick.tick() => {
                        if check.still_owner(&owner) {
                            continue;
                        }
                        false
                    }
                }
            }
            None => {
                if !check.still_owner(&owner) {
                    set(&state, |s| s.failed = Some("owner_revoked"));
                    return;
                }
                let start = forward::start(&spec, config.ready_timeout, config.stop_grace);
                tokio::select! {
                    _ = stop.changed() => return,
                    started = start => match started {
                        Ok(fwd) => {
                            let pid = fwd.pid;
                            current = Some(fwd);
                            set(&state, |s| {
                                s.forward_running = true;
                                s.forward_pid = pid;
                            });
                            continue;
                        }
                        Err(()) => true,
                    }
                }
            }
        };
        if !ended_by_itself {
            if let Some(fwd) = current.take() {
                fwd.stop(config.stop_grace).await;
            }
            set(&state, |s| s.forward_running = false);
            if *stop.borrow() {
                return;
            }
            // The owner lost its place in this machine's mesh.
            set(&state, |s| s.failed = Some("owner_revoked"));
            return;
        }
        current = None;
        quick_failures = if started.elapsed() >= config.healthy_after {
            1
        } else {
            quick_failures + 1
        };
        set(&state, |s| {
            s.forward_running = false;
            s.forward_pid = None;
            s.restarts = s.restarts.saturating_add(1);
        });
        if quick_failures > config.max_quick_failures {
            set(&state, |s| s.failed = Some("forward_failed"));
            tracing::warn!(
                tunnel_port = spec.tunnel_port,
                "goat2-pen forward kept failing: not restarted again"
            );
            return;
        }
        let backoff = config
            .backoff_base
            .saturating_mul(1u32 << quick_failures.saturating_sub(1).min(16))
            .min(config.backoff_max);
        tokio::select! {
            _ = stop.changed() => return,
            () = tokio::time::sleep(backoff) => {}
        }
    }
}

#[cfg(all(test, unix))]
#[path = "opencodex_child_link_tests.rs"]
mod tests;
