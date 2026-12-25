//! What one session gets, and whether its fence holds later.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use goat2_contracts::{RuntimeMode, RuntimeModeKnown};
use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_engine_api::vault_fence::{
    FenceOutcome, FenceRequest, FenceStartError, ProgramRefusal, VaultFenceSupport,
};
use goat2_sandbox::{FenceStatus, FenceUnavailable};

use super::fence::{Able, VaultFence};
use super::machine::reason_named;
use super::policy::{self, Places};
use super::programs::Programs;
use super::records::{HiddenPlaces, Installation, Records};
use super::running::SessionEntry;

/// macOS refuses the names of sockets. Linux covers what exists when a session starts, so an agent can reach a service that
/// starts later, and can move its socket to another name before anybody looks. Such a session never counts as enforced.
const HIDES_LATER_SERVICES: bool = !cfg!(target_os = "linux");

/// What the host knows about a session before it starts.
#[derive(Debug, Clone, Copy)]
pub struct SessionInput<'a> {
    pub thread: &'a str,
    pub mode: &'a RuntimeMode,
    /// From the driver, for this account.
    pub support: VaultFenceSupport,
    /// The provider's program, a name or a full path. Only asked for when the session runs without the fence.
    pub program: Option<&'a Path>,
    /// The arguments from the settings that name a script or program, by full path. Asked for together with the program.
    pub arguments: &'a [PathBuf],
    /// The account's own home and files with settings beside it, when it has some. A fenced session writes to those in the
    /// data folder. One that is missing there is made as a folder, and a file must lie in another one of these folders.
    pub provider_homes: &'a [PathBuf],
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

/// Whether the fence of a session holds in full now. The same rules as for [session_status].
pub fn is_enforced(state: &SessionFenceState, generation: u64) -> bool {
    session_status(state, generation) == FenceStatus::Enforced
}

/// Why a fenced session has to end now: the setting went off, GOAT was updated under it, or a service started that its
/// fence does not hide.
/// Asked before every turn, every MCP call and every automatic use of a secret.
pub fn ended_by(state: &SessionFenceState) -> Option<FenceUnavailable> {
    match &state.start {
        Start::Fenced { lease, .. } => why_ended(lease),
        Start::Unfenced(_) => None,
    }
}

fn why_ended(lease: &SessionLease) -> Option<FenceUnavailable> {
    if lease.retired.load(Ordering::SeqCst) {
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

/// Looks at a session's fence without keeping the session on the list of what runs, which would hold up every update.
#[derive(Debug)]
pub struct FenceWatch(Weak<SessionLease>);

impl FenceWatch {
    /// None without a fence.
    pub fn of(state: &SessionFenceState) -> Option<Self> {
        match &state.start {
            Start::Fenced { lease, .. } => Some(Self(Arc::downgrade(lease))),
            Start::Unfenced(_) => None,
        }
    }

    /// The same as [ended_by]. Err when the session is gone.
    pub fn ended_by(&self) -> Result<Option<FenceUnavailable>, SessionGone> {
        self.0
            .upgrade()
            .map(|lease| why_ended(&lease))
            .ok_or(SessionGone)
    }
}

/// Nothing holds the session any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionGone;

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
        for home in input.provider_homes {
            self.programs.claim_home(home)?;
        }
        match input.program {
            Some(program) => self
                .unfenced_start(program, input.arguments, None)
                .map(drop),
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
        self.while_programs_stay(input.workspaces, |keep, settings| {
            let (places, cache) = make_folders(input, records, &self.programs)?;
            let policy = policy::build(records, &self.ports(), keep, settings, &places)?;
            let fixed = policy::fixed(&policy, &[]);
            let lease = SessionLease {
                entry: (self.running).enter_session(input.thread, fixed, cache.clone())?,
                retired: self.retired.clone(),
                records: records.clone(),
                installation: installation.clone(),
                hidden: HiddenPlaces::of(&policy.hidden_sockets),
                fence: Arc::downgrade(self),
                #[cfg(all(test, unix))]
                policy: policy.clone(),
            };
            // The folder is gone when an earlier session of this thread ended just now.
            if !cache.is_dir() {
                return Ok(None);
            }
            let request = FenceRequest::new(records.launcher.clone(), policy::to_bytes(&policy)?);
            Ok(Some((request, Arc::new(lease))))
        })
    }
}

/// The folders of this session, and among them the one for its MCP servers. A folder that appears after the start would stay
/// hidden from it.
fn make_folders(
    input: &SessionInput<'_>,
    records: &Records,
    programs: &Programs,
) -> Result<(Places, PathBuf), FenceStartError> {
    let data_dir = records.data_dir();
    let refused = |detail: String| FenceStartError::refused("session_folder_unusable", detail);
    let unusable = |folder: &Path| {
        let folder = folder.to_path_buf();
        move |err: io::Error| refused(format!("{folder:?}: {err}"))
    };
    let cache = policy::mcp_cache_folder(data_dir, input.thread)
        .ok_or_else(|| refused("the thread's id cannot name a folder".into()))?;
    // Before anything is made for them.
    let homes = programs.note_homes(input.provider_homes.iter().map(PathBuf::as_path))?;
    let thread_dir = data_dir.join(policy::THREADS).join(input.thread);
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
    let (files, folders): (Vec<_>, Vec<_>) = homes
        .paths()
        .iter()
        .cloned()
        .partition(|home| home.is_file());
    for folder in std::iter::once(&downloads).chain(&folders) {
        if !folder.is_dir() {
            create_private_dir_all(folder).map_err(unusable(folder))?;
        }
    }
    // A policy opens only folders.
    if let Some(file) =
        (files.iter()).find(|file| !folders.iter().any(|home| file.starts_with(home)))
    {
        return Err(refused(format!(
            "{file:?} is a file in GOAT's data folder and in none of the account's home folders"
        )));
    }
    let places = Places {
        thread_dir: Some(thread_dir),
        writable: vec![cache.clone()],
        homes: homes.folders(),
        repository: None,
        readable: input.delivered.to_vec(),
        workspaces: input.workspaces.to_vec(),
    };
    Ok((places, cache))
}

/// A folder in one that exists. Nothing else may be there, above all no link.
fn make_own_folder(folder: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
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
    entry: SessionEntry,
    /// The mark of the fence that started it.
    retired: Arc<AtomicBool>,
    records: Arc<Records>,
    installation: Installation,
    hidden: HiddenPlaces,
    fence: Weak<VaultFence>,
    #[cfg(all(test, unix))]
    pub(super) policy: goat2_sandbox::VaultFencePolicy,
}
