//! What one session gets, and whether its fence holds later.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use goat2_contracts::{RuntimeMode, RuntimeModeKnown};
use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_engine_api::vault_fence::{
    FenceOutcome, FenceRequest, FenceStartError, VaultFenceSupport,
};
use goat2_sandbox::{FenceStatus, FenceUnavailable};
use tokio::sync::watch;

use super::fence::{Able, VaultFence};
use super::machine::reason_named;
use super::policy::{self, Places};
use super::programs::ProgramRefusal;
use super::reach::Fixed;
use super::records::{HiddenPlaces, Installation, Records};

/// macOS refuses the names of sockets. Linux covers what exists when a session starts, so an agent can reach a service that
/// starts later, and can move its socket to another name before anybody looks. Such a session never counts as enforced.
const HIDES_LATER_SERVICES: bool = !cfg!(target_os = "linux");

/// How often a policy is built again because the programs to protect changed meanwhile.
const TRIES: usize = 5;

/// What the host knows about a session before it starts.
#[derive(Debug, Clone, Copy)]
pub struct SessionInput<'a> {
    pub thread: &'a str,
    pub mode: &'a RuntimeMode,
    /// From the driver, for this account.
    pub support: VaultFenceSupport,
    /// The provider's program, a name or a full path. Only asked for when the session runs without the fence.
    pub program: Option<&'a Path>,
    /// The account's own home folder, when it has one.
    pub provider_home: Option<&'a Path>,
    /// The working folder and every additional one.
    pub workspaces: &'a [PathBuf],
    /// Folders in the data folder that hold files delivered to this session. It only reads them.
    pub delivered: &'a [PathBuf],
}

/// The host's decision for one session.
#[derive(Debug)]
pub enum SessionFence {
    /// The setting is off. Start it as before and report nothing.
    Off,
    /// Start it with this request.
    Request {
        request: FenceRequest,
        /// False when the kernel leaves a gap. The session runs behind the fence and never counts as enforced.
        full: bool,
        /// Held for as long as the session runs, by its [SessionFenceState].
        lease: Arc<SessionLease>,
    },
    /// Start it without the fence and report the reason.
    Unavailable(FenceUnavailable),
    /// Do not start it.
    Refuse(SessionRefusal),
}

/// Why a session does not start. The text is for the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionRefusal {
    #[error(transparent)]
    Fence(#[from] FenceStartError),
    #[error(transparent)]
    Program(#[from] ProgramRefusal),
}

impl SessionFence {
    /// What the host keeps for the running session. `generation` is the one of its process. None when there is nothing to
    /// report, or no session.
    pub fn state(&self, generation: u64) -> Option<SessionFenceState> {
        let start = match self {
            Self::Off | Self::Refuse(_) => return None,
            Self::Unavailable(reason) => Start::Unfenced(*reason),
            Self::Request {
                request,
                full,
                lease,
            } => Start::Fenced {
                request: request.clone(),
                full: *full,
                lease: lease.clone(),
            },
        };
        Some(SessionFenceState { generation, start })
    }
}

/// How a running session was started. Drop it when the session is gone.
#[derive(Debug, Clone)]
pub struct SessionFenceState {
    generation: u64,
    start: Start,
}

#[derive(Debug, Clone)]
enum Start {
    Unfenced(FenceUnavailable),
    Fenced {
        request: FenceRequest,
        full: bool,
        lease: Arc<SessionLease>,
    },
}

/// The status to report for a session. Nothing else in GOAT makes a [FenceStatus].
///
/// `generation` is the one of the thread's current process. Looks at the installation, so call it off the runtime.
pub fn session_status(state: &SessionFenceState, generation: u64) -> FenceStatus {
    let reason = match &state.start {
        Start::Unfenced(reason) => *reason,
        // The thread has a newer process, and this says nothing about that one.
        Start::Fenced { .. } if state.generation != generation => FenceUnavailable::ModeChanged,
        Start::Fenced { request, full, .. } => match (request.outcome(), ended_by(state)) {
            (Some(FenceOutcome::Failed { code }), _) => {
                reason_named(&code).unwrap_or(FenceUnavailable::Unsupported)
            }
            (None, _) => FenceUnavailable::Unsupported,
            (Some(FenceOutcome::Confirmed), Some(reason)) => reason,
            (Some(FenceOutcome::Confirmed), None) if !full => {
                FenceUnavailable::AbstractSocketsReachable
            }
            (Some(FenceOutcome::Confirmed), None) if !HIDES_LATER_SERVICES => {
                FenceUnavailable::LaterServicesReachable
            }
            (Some(FenceOutcome::Confirmed), None) => return FenceStatus::Enforced,
        },
    };
    FenceStatus::Unavailable { reason }
}

/// Why a fenced session has to end now: the setting went off, GOAT was updated under it, or a service started that its
/// fence does not hide.
/// Asked before every turn, every MCP call and every automatic use of a secret.
pub fn ended_by(state: &SessionFenceState) -> Option<FenceUnavailable> {
    let Start::Fenced { lease, .. } = &state.start else {
        return None;
    };
    if lease.entry.sessions.is_retired() {
        return Some(FenceUnavailable::ModeChanged);
    }
    if lease.records.installation() != lease.installation {
        return Some(FenceUnavailable::InstallChanged);
    }
    // macOS refuses the names of these sockets, also when they appear later.
    let is_new = cfg!(target_os = "linux")
        && (lease.records.display_sockets()).is_none_or(|now| lease.hidden.has_new(&now));
    is_new.then_some(FenceUnavailable::ServiceAppeared)
}

/// Whether a session has to restart before its next turn although its own thread asked for nothing: the setting was
/// turned off or on again, or GOAT now starts a program without the fence that this session could still change.
///
/// This does not see a new access mode or account, and a session without a state may need a fence now. For those, compare
/// the new answer of [for_session] with the running one.
pub fn needs_restart(state: &SessionFenceState) -> bool {
    let Start::Fenced { lease, .. } = &state.start else {
        return false;
    };
    let Some(fence) = super::current() else {
        return true;
    };
    let is_same = (lease.fence.upgrade()).is_some_and(|started| Arc::ptr_eq(&started, &fence));
    !is_same || (fence.programs.keep().iter()).any(|path| lease.entry.fixed.lets_change(path))
}

/// [VaultFence::for_session], and [SessionFence::Off] without a fence.
pub fn for_session(input: &SessionInput<'_>) -> SessionFence {
    super::current().map_or(SessionFence::Off, |fence| fence.for_session(input))
}

impl VaultFence {
    /// Decide for one session, and make the folders it needs. Reads files and may wait for the launcher, so call it off the
    /// runtime.
    pub fn for_session(self: &Arc<Self>, input: &SessionInput<'_>) -> SessionFence {
        if *input.mode != RuntimeModeKnown::FullAccess.into() {
            return SessionFence::Unavailable(FenceUnavailable::AccessMode);
        }
        let without = match input.support {
            VaultFenceSupport::Supported => None,
            VaultFenceSupport::KeychainSignIn => Some(FenceUnavailable::KeychainSignIn),
            VaultFenceSupport::Unsupported => Some(FenceUnavailable::ProviderUnsupported),
        };
        let started = match (self.able(), without) {
            (Able::Cannot(reason), _) => return SessionFence::Unavailable(reason),
            (_, Some(reason)) => match self.claim_for(input) {
                Ok(()) => return SessionFence::Unavailable(reason),
                Err(refusal) => return SessionFence::Refuse(refusal.into()),
            },
            (Able::Refuse(error), None) => Err(error),
            (Able::Ready { records, full }, None) => (self.fenced_session(input, &records))
                .map(|(request, lease)| (request, full, lease)),
        };
        match started {
            Ok((request, full, lease)) => SessionFence::Request {
                request,
                full,
                lease,
            },
            Err(error) => SessionFence::Refuse(error.into()),
        }
    }

    /// Keep what a session without the fence runs and reads from fenced agents.
    fn claim_for(&self, input: &SessionInput<'_>) -> Result<(), ProgramRefusal> {
        if let Some(home) = input.provider_home {
            self.programs.claim_home(home)?;
            if self.programs.keep().iter().any(|kept| kept == home)
                && self.sessions.let_change(&[home.to_path_buf()])
            {
                return Err(ProgramRefusal::AgentsRunning {
                    program: home.to_path_buf(),
                });
            }
        }
        match input.program {
            Some(program) => self.unfenced_start(program, None).map(drop),
            None => Ok(()),
        }
    }

    fn fenced_session(
        self: &Arc<Self>,
        input: &SessionInput<'_>,
        records: &Arc<Records>,
    ) -> Result<(FenceRequest, Arc<SessionLease>), FenceStartError> {
        // Taken first, so that an update in between counts as a change.
        let installation = records.installation();
        records.prepare_start()?;
        for _ in 0..TRIES {
            self.programs.let_go_of_unprotected();
            let (places, cache) = make_folders(input, records)?;
            let keep = self.programs.keep();
            let policy = policy::build(records, &self.ports(), &keep, &places)?;
            let lease = SessionLease {
                entry: (self.sessions).enter(input.thread, policy::fixed(&policy), cache.clone()),
                records: records.clone(),
                installation: installation.clone(),
                hidden: HiddenPlaces::of(&policy.hidden_sockets),
                fence: Arc::downgrade(self),
                #[cfg(all(test, unix))]
                policy: policy.clone(),
            };
            // Whoever claims a program after this sees the session, and a claim before it is in the policy. The folder is
            // gone when an earlier session of this thread ended just now.
            if self.programs.keep() == keep && cache.is_dir() {
                let request =
                    FenceRequest::new(records.launcher.clone(), policy::to_bytes(&policy)?);
                return Ok((request, Arc::new(lease)));
            }
        }
        Err(FenceStartError::refused(
            "programs_changed",
            "the programs to protect kept changing",
        ))
    }
}

/// The folders of this session, and among them the one for its MCP servers. A folder that appears after the start would stay
/// hidden from it.
fn make_folders(
    input: &SessionInput<'_>,
    records: &Records,
) -> Result<(Places, PathBuf), FenceStartError> {
    let data_dir = records.data_dir();
    let refused = |detail: String| FenceStartError::refused("session_folder_unusable", detail);
    let unusable = |folder: &Path| {
        let folder = folder.to_path_buf();
        move |err: io::Error| refused(format!("{folder:?}: {err}"))
    };
    let cache = policy::mcp_cache_folder(data_dir, input.thread)
        .ok_or_else(|| refused("the thread's id cannot name a folder".into()))?;
    let thread_dir = data_dir.join("threads").join(input.thread);
    // Never the thread's folder itself: a thread that was deleted would come back without its log.
    make_own_folder(&thread_dir.join("artifacts")).map_err(unusable(&thread_dir))?;
    for folder in cache
        .ancestors()
        .take_while(|dir| *dir != data_dir)
        .collect::<Vec<_>>()
        .iter()
        .rev()
    {
        make_own_folder(folder).map_err(unusable(folder))?;
    }
    // A person may have moved these two to another disk with a link.
    let downloads = data_dir.join("agent-downloads");
    let home = (input.provider_home).filter(|home| records.is_in_data_folder(home));
    for folder in std::iter::once(&*downloads).chain(home) {
        if !folder.is_dir() {
            create_private_dir_all(folder).map_err(unusable(folder))?;
        }
    }
    let places = Places {
        thread_dir: Some(thread_dir),
        writable: home
            .map(Path::to_path_buf)
            .into_iter()
            .chain([cache.clone()])
            .collect(),
        readable: input.delivered.to_vec(),
        workspaces: input.workspaces.to_vec(),
    };
    Ok((places, cache))
}

/// A folder in one that exists. Nothing else may be there, above all no link.
fn make_own_folder(folder: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(folder) {
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => Err(err),
        _ if folder.symlink_metadata()?.is_dir() => Ok(()),
        _ => Err(io::ErrorKind::NotADirectory.into()),
    }
}

/// A running fenced session: what it cannot change, and what GOAT looked like when it started.
#[derive(Debug)]
pub struct SessionLease {
    entry: Entry,
    records: Arc<Records>,
    installation: Installation,
    hidden: HiddenPlaces,
    fence: Weak<VaultFence>,
    #[cfg(all(test, unix))]
    pub(super) policy: goat2_sandbox::VaultFencePolicy,
}

/// The fenced sessions that run now.
#[derive(Debug)]
pub(super) struct Sessions {
    running: Mutex<Running>,
    /// Moves whenever a session leaves.
    left: watch::Sender<u64>,
    retired: AtomicBool,
}

#[derive(Debug, Default)]
struct Running {
    next: u64,
    entries: BTreeMap<u64, (String, Arc<Fixed>)>,
}

#[derive(Debug)]
struct Entry {
    sessions: Arc<Sessions>,
    id: u64,
    fixed: Arc<Fixed>,
    /// The folder for its MCP servers.
    cache: PathBuf,
}

impl Sessions {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            running: Mutex::default(),
            left: watch::Sender::new(0),
            retired: AtomicBool::new(false),
        })
    }

    pub(super) fn retire(&self) {
        self.retired.store(true, Ordering::SeqCst);
    }

    fn is_retired(&self) -> bool {
        self.retired.load(Ordering::SeqCst)
    }

    fn running(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn enter(self: &Arc<Self>, thread: &str, fixed: Fixed, cache: PathBuf) -> Entry {
        let fixed = Arc::new(fixed);
        let mut running = self.running();
        let id = running.next;
        running.next += 1;
        (running.entries).insert(id, (thread.to_owned(), fixed.clone()));
        Entry {
            sessions: self.clone(),
            id,
            fixed,
            cache,
        }
    }

    /// Whether a running session could change one of `paths`.
    pub(super) fn let_change(&self, paths: &[PathBuf]) -> bool {
        let all: Vec<Arc<Fixed>> = (self.running().entries.values())
            .map(|(_, fixed)| fixed.clone())
            .collect();
        (all.iter()).any(|fixed| paths.iter().any(|path| fixed.lets_change(path)))
    }

    pub(super) fn watch(&self) -> watch::Receiver<u64> {
        self.left.subscribe()
    }
}

impl Drop for Entry {
    /// The last session of a thread takes the folder for its MCP servers with it. It is moved away while no other session
    /// can enter, and emptied on a thread of its own, because an agent decides how much is in it.
    fn drop(&mut self) {
        let mut running = self.sessions.running();
        let thread = running.entries.remove(&self.id).map(|(thread, _)| thread);
        let is_last = !(running.entries.values()).any(|(other, _)| Some(other) == thread.as_ref());
        let removed = self
            .cache
            .with_file_name(format!(".removed-{}", uuid::Uuid::new_v4().simple()));
        let is_moved = is_last && std::fs::rename(&self.cache, &removed).is_ok();
        drop(running);
        self.sessions.left.send_modify(|count| *count += 1);
        if is_moved {
            let remove = move || {
                if let Err(error) = std::fs::remove_dir_all(&removed) {
                    tracing::warn!(%error, "a finished session's folder for MCP servers was not removed");
                }
            };
            if let Err(error) = std::thread::Builder::new().spawn(remove) {
                tracing::warn!(%error, "a finished session's folder for MCP servers was not removed");
            }
        }
    }
}
