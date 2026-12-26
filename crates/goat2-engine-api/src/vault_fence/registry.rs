//! What the host knows about the fence, for every part of GOAT that starts or opens something.

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};
use std::time::Duration;

use tokio::sync::watch;

use super::{
    AccountChange, FenceRequest, FenceStartError, ProgramRefusal, SignInCheck, UnfencedStart,
};

/// What a start outside an agent session is for. The files that run decide, whoever asked for the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceScope<'a> {
    /// Something from a folder agents work in: a script, a gate, a setup command, git.
    Work {
        folder: &'a Path,
        /// Folders in the data folder that only this start sees and may write to, such as the repository of a checkpoint or
        /// a folder of [HostFence::private_folder]. One of GOAT's own copies of repositories may be among them. Of those
        /// copies it is then the only one the start sees.
        private_folders: &'a [&'a Path],
    },
    /// A provider's program outside a session: version, sign-in and model checks, and text, voice and image generation.
    Provider {
        /// The account's own folder, when it has one.
        home: Option<&'a Path>,
        /// The project it is asked about, when there is one.
        folder: Option<&'a Path>,
    },
    /// What the host runs from the home folder at its own start, such as the login shell it asks for `PATH`.
    Startup,
}

/// The host's answer for one start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceDecision {
    /// Start it as GOAT does without a fence.
    Plain,
    Fenced(FenceRequest),
    /// Do not start it.
    Refuse(FenceStartError),
}

impl FenceDecision {
    /// The request to start with, None for a plain start.
    pub fn request(self) -> Result<Option<FenceRequest>, FenceStartError> {
        match self {
            Self::Plain => Ok(None),
            Self::Fenced(request) => Ok(Some(request)),
            Self::Refuse(error) => Err(error),
        }
    }
}

/// The folders GOAT must not open for a fenced agent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderList {
    /// GOAT's data folders, then the folders of its helpers that lie elsewhere.
    pub private: Vec<PathBuf>,
    /// Folders for managed worktrees inside them. Agents work there.
    pub worktrees: Vec<PathBuf>,
    /// Folders whose direct subfolders are projects without a folder of their own. Agents work in those.
    pub projects: Vec<PathBuf>,
    /// Folders for GOAT's own copies of repositories, each at `<host>/<owner>/<repository>` in one of them. Managed
    /// worktrees belong to those, so agents work there, and in nothing above the third level.
    pub repositories: Vec<PathBuf>,
    /// What agents may read and not change, such as GOAT's installation and the shell startup files.
    pub read_only: Vec<PathBuf>,
    /// The fence could not say what it protects just now. An agent can cause that, so nothing may be opened by this list.
    pub is_incomplete: bool,
}

/// The host's side of the fence. It is installed while the fence is turned on.
pub trait HostFence: Send + Sync {
    /// Whether this start is fenced. Every [FenceDecision::Fenced] carries a request no other start has.
    fn decide(&self, scope: FenceScope<'_>) -> FenceDecision;

    /// Whether it holds any agent back. Not on a machine that cannot fence, where everything starts as without the setting.
    fn holds_back(&self) -> bool;

    fn folders(&self) -> FolderList;

    /// The host's own ports. Nothing GOAT does for a fenced agent may connect to them.
    fn denied_ports(&self) -> Vec<u16>;

    /// Whether a fenced agent could change what runs when `program`, an absolute path, is started. That includes every
    /// folder and link on the way to the real file. False for everything on a machine that cannot fence, because no
    /// agent is held back there.
    fn agent_writable(&self, program: &Path) -> bool;

    /// How to start `program`, a name or a full path, without the fence. None = as without the setting, because no agent
    /// is held back on this machine. Refused when an agent could have changed the program, or when something that runs
    /// behind the fence still could. Reads files, so call it off the runtime.
    ///
    /// `arguments` are those of the caller's own arguments that name a script or program, by full path. They are checked like
    /// the program and are not part of the answer.
    fn unfenced_start(
        &self,
        program: &Path,
        arguments: &[PathBuf],
    ) -> Result<Option<UnfencedStart>, ProgramRefusal>;

    /// How to check the sign-in of an account in the system's store, which only works without the fence. The answers are
    /// those of [Self::unfenced_start].
    fn sign_in_check(
        &self,
        program: &Path,
        arguments: &[PathBuf],
    ) -> Result<Option<SignInCheck>, ProgramRefusal>;

    /// A new empty folder for one job of GOAT, in which it may keep a credential next to what git or gh reads. Agents do not see
    /// it. A start sees it when its scope names it. None on a machine that cannot fence. Makes a folder, so call it off the
    /// runtime.
    fn private_folder(&self) -> std::io::Result<Option<PrivateFolder>>;

    /// Whether an account can run without the fence with these homes, and with single `settings` in a home that its fenced
    /// sessions write to. Refused when an agent could have changed one of them. Reads files.
    fn claim_account(&self, homes: &[PathBuf], settings: &[PathBuf]) -> Result<(), ProgramRefusal>;

    /// Why GOAT does not start `account`, the id of a provider instance, without the fence. The reason lies in its settings,
    /// as they were when the fence was turned on or this host started. Ask before [Self::unfenced_start] and
    /// [Self::sign_in_check], which know nothing about accounts.
    fn account_refusal(&self, account: &str) -> Option<ProgramRefusal>;

    /// The settings of accounts changed and are saved. What a person chose is written down now, with the rules for what was
    /// there when the fence was turned on, and the refusals of accounts are worked out again.
    ///
    /// Gives the reasons why something of the changed accounts does not count. Reads files and looks at programs.
    fn accounts_changed(&self, change: &AccountChange) -> Vec<ProgramRefusal>;

    /// Keep everything from starting behind the fence for as long as the result, or a copy of it, is held. None when
    /// something runs there now.
    ///
    /// GOAT holds this while it installs, updates or removes a provider's program. Otherwise a session could change the file
    /// and end before [Self::program_installed] or [Self::program_updated] is called, and nobody would know.
    fn hold_for_install(&self) -> Option<InstallHold>;

    /// GOAT itself updated the provider's program `name` and wrote it to `written`. Without this call, a program that was
    /// away for a moment is not used again, because an agent could have put another one there.
    ///
    /// It counts only when the name stood for this place before. While something runs that could change the program, it does
    /// not count. GOAT has to write it again after that.
    fn program_updated(&self, name: &str, written: &Path) -> Result<(), ProgramRefusal>;

    /// A person installed the provider's program `name`, and it is at `written`. From now on the name stands for it. Only for
    /// what a person asked for, never for what an agent did. Refused while something runs that could change the program, and
    /// when GOAT cannot protect it. Then the name does not count at all until it is installed again.
    fn program_installed(&self, name: &str, written: &Path) -> Result<(), ProgramRefusal>;

    /// Whether a session of `thread` runs behind the fence, from the moment its request exists until the host lets go of
    /// the session. That includes a session from before the setting went off and on again.
    fn is_fenced(&self, thread: &str) -> bool;
}

/// See [HostFence::private_folder]. It is removed with everything in it when this is dropped.
#[derive(Debug)]
pub struct PrivateFolder(PathBuf);

impl PrivateFolder {
    /// `folder` was made for this and belongs to it from now on.
    pub fn new(folder: PathBuf) -> Self {
        Self(folder)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// See [HostFence::hold_for_install]. The last copy that is dropped lets agents start again, also when a task panics.
#[derive(Clone)]
pub struct InstallHold(#[allow(dead_code, reason = "it is only held")] Arc<dyn Any + Send + Sync>);

impl InstallHold {
    pub fn new(held: impl Any + Send + Sync) -> Self {
        Self(Arc::new(held))
    }
}

impl std::fmt::Debug for InstallHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstallHold").finish_non_exhaustive()
    }
}

type Installed = Option<Arc<dyn HostFence>>;

struct Registry(RwLock<Installed>);

impl Registry {
    const fn new() -> Self {
        Self(RwLock::new(None))
    }

    fn set(&self, fence: Installed) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = fence;
    }

    fn get(&self) -> Installed {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

static INSTALLED: Registry = Registry::new();

static ON_INSTALL: Mutex<Vec<fn()>> = Mutex::new(Vec::new());
static CHANGES: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

/// Turn the fence on for everything that asks from now on, in place of an earlier one. Returns when all of [on_install] ran.
pub fn install(fence: Arc<dyn HostFence>) {
    INSTALLED.set(Some(fence));
    let hooks = ON_INSTALL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    for run in hooks {
        run();
    }
    CHANGES.send_modify(|count| *count += 1);
}

/// Turn the fence off. What runs already keeps its fence.
pub fn clear() {
    INSTALLED.set(None);
    CHANGES.send_modify(|count| *count += 1);
}

/// Run `end` whenever a fence was installed. It ends what GOAT started before and what an agent behind the fence must not find,
/// so it must be quick. Something that starts such a thing asks [installed] again after it is on the list that `end` goes
/// through: then either of the two sees it.
pub fn on_install(end: fn()) {
    let mut hooks = ON_INSTALL.lock().unwrap_or_else(PoisonError::into_inner);
    if !hooks.contains(&end) {
        hooks.push(end);
    }
}

/// Changes after each [install] and [clear], for what was worked out from the answers before.
pub fn changes() -> watch::Receiver<u64> {
    CHANGES.subscribe()
}

/// The fence that is installed now. Code that asks more than one question asks them all of one answer, so that a change
/// in between cannot mix two states.
pub fn installed() -> Option<Arc<dyn HostFence>> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(fence) = thread::fence() {
        return fence;
    }
    INSTALLED.get()
}

/// The installed fence when it holds agents back on this machine.
pub fn active() -> Option<Arc<dyn HostFence>> {
    installed().filter(|fence| fence.holds_back())
}

/// [HostFence::decide], and [FenceDecision::Plain] without a fence.
pub fn decide(scope: FenceScope<'_>) -> FenceDecision {
    installed().map_or(FenceDecision::Plain, |fence| fence.decide(scope))
}

/// [HostFence::folders], and None without a fence.
pub fn folders() -> Option<FolderList> {
    installed().map(|fence| fence.folders())
}

/// [HostFence::denied_ports], and none without a fence.
pub fn denied_ports() -> Vec<u16> {
    installed().map_or_else(Vec::new, |fence| fence.denied_ports())
}

/// [HostFence::agent_writable], and false without a fence.
pub fn agent_writable(program: &Path) -> bool {
    installed().is_some_and(|fence| fence.agent_writable(program))
}

/// [HostFence::unfenced_start], and None without a fence.
pub fn unfenced_start(
    program: &Path,
    arguments: &[PathBuf],
) -> Result<Option<UnfencedStart>, ProgramRefusal> {
    installed().map_or(Ok(None), |fence| fence.unfenced_start(program, arguments))
}

/// [HostFence::sign_in_check], and None without a fence.
pub fn sign_in_check(
    program: &Path,
    arguments: &[PathBuf],
) -> Result<Option<SignInCheck>, ProgramRefusal> {
    installed().map_or(Ok(None), |fence| fence.sign_in_check(program, arguments))
}

/// [HostFence::account_refusal], and None without a fence.
pub fn account_refusal(account: &str) -> Option<ProgramRefusal> {
    installed().and_then(|fence| fence.account_refusal(account))
}

/// How often [hold_for_install] looks again.
const PAUSE: Duration = Duration::from_millis(50);

/// [HostFence::hold_for_install] of `fence`. What runs there now gets until `limit` to end, because GOAT's own checks of
/// versions and sign-ins are over in a moment. None when something still runs after that.
pub async fn hold_for_install(fence: &dyn HostFence, limit: Duration) -> Option<InstallHold> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        if let Some(hold) = fence.hold_for_install() {
            return Some(hold);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(PAUSE).await;
    }
}

/// How long an install waits for GOAT's own checks of versions and sign-ins. A session takes longer, and a command waits
/// here, so the person hears soon that one is in the way.
const INSTALL_WAIT: Duration = Duration::from_secs(2);

/// Keep agents from starting while GOAT changes the program of `name`, or say why it cannot be changed now. Ok(None)
/// without a fence.
pub async fn begin_install(
    name: &str,
) -> Result<Option<(Arc<dyn HostFence>, InstallHold)>, String> {
    let Some(fence) = installed() else {
        return Ok(None);
    };
    match hold_for_install(&*fence, INSTALL_WAIT).await {
        Some(hold) => Ok(Some((fence, hold))),
        None => Err(format!(
            "Agent sessions or scripts are still running behind the Vault fence, and they could change {name} while GOAT installs, updates or removes it. Stop them or wait until they are done, then try again."
        )),
    }
}

/// [HostFence::program_updated]. Without a fence there is no list of programs to keep.
pub fn program_updated(name: &str, written: &Path) -> Result<(), ProgramRefusal> {
    installed().map_or(Ok(()), |fence| fence.program_updated(name, written))
}

/// [HostFence::program_installed]. Without a fence there is no list of programs to add it to.
pub fn program_installed(name: &str, written: &Path) -> Result<(), ProgramRefusal> {
    installed().map_or(Ok(()), |fence| fence.program_installed(name, written))
}

/// [HostFence::is_fenced], and false without a fence.
pub fn is_fenced(thread: &str) -> bool {
    installed().is_some_and(|fence| fence.is_fenced(thread))
}

#[cfg(any(test, feature = "test-support"))]
pub use thread::{ThreadFence, fence_for_this_thread};

/// A fence for one test. Tests run beside each other in one process, so they must not fill the shared registry.
#[cfg(any(test, feature = "test-support"))]
mod thread {
    use std::cell::RefCell;
    use std::marker::PhantomData;

    use super::Installed;

    thread_local! {
        /// The outer None means that this thread uses the shared registry.
        static FENCE: RefCell<Option<Installed>> = const { RefCell::new(None) };
    }

    pub(super) fn fence() -> Option<Installed> {
        FENCE.with_borrow(Clone::clone)
    }

    /// Gives back what the thread had before when it is dropped. It cannot leave its thread.
    #[must_use = "the fence is gone when this is dropped"]
    pub struct ThreadFence {
        before: Option<Installed>,
        _thread: PhantomData<*const ()>,
    }

    impl Drop for ThreadFence {
        fn drop(&mut self) {
            FENCE.replace(self.before.take());
        }
    }

    /// Let this thread see `fence`, or none, whatever is installed. Other threads do not see it, so a test that needs it
    /// after an await uses a runtime with one thread, and code under `spawn_blocking` sees the shared registry.
    pub fn fence_for_this_thread(fence: Installed) -> ThreadFence {
        ThreadFence {
            before: FENCE.replace(Some(fence)),
            _thread: PhantomData,
        }
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
