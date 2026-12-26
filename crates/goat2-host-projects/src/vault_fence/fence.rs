//! The fence of this host while the setting is on.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_engine_api::vault_fence::{
    AccountChange, FenceDecision, FenceRequest, FenceScope, FenceStartError, FolderList, HostFence,
    InstallHold, PrivateFolder, ProgramRefusal, SignInCheck, UnfencedStart,
};
use goat2_sandbox::{FenceUnavailable, VaultFencePolicy};

use super::Chosen;
use super::compiled::{Compile, CompiledProfiles};
use super::machine::{Machine, MachineFence, Probe};
use super::policy::{self, Places};
use super::programs::{Programs, own_path, unchangeable_folders};
use super::reach::Fixed;
use super::records::{HostEnv, Records, data_folders};
use super::running::Running;

/// How often a policy is built again because the programs to protect changed meanwhile.
const TRIES: usize = 5;

/// Reads the settings of the provider accounts. They lie in a crate that this one does not know, so the host passes it in. It
/// is asked with the setting on only, before there is a runtime and again when the host serves.
pub type AskChosen = Arc<dyn Fn() -> Chosen + Send + Sync>;

/// What a [VaultFence] is made from.
#[derive(Clone)]
pub struct FenceConfig {
    pub data_dir: PathBuf,
    pub env: HostEnv,
    /// The running host. None when the system did not say.
    pub host_program: Option<PathBuf>,
    pub probe: Probe,
    pub compile: Compile,
    /// What the person chose. A choice that is missing here is refused.
    pub chosen: AskChosen,
    /// What runs behind this fence and the ones before it.
    pub running: Arc<Running>,
}

impl FenceConfig {
    pub(super) fn of_this_host(data_dir: &Path, chosen: AskChosen) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            env: HostEnv::of_this_process(),
            host_program: std::env::current_exe().ok(),
            probe: Arc::new(goat2_engine_api::vault_fence::probe_machine),
            compile: Arc::new(goat2_engine_api::vault_fence::compile_profile),
            chosen,
            running: Running::of_this_process(),
        }
    }
}

/// See the module's text. It is installed for as long as the setting is on, also when nothing can start behind the fence.
/// Then it refuses and says why, because an empty registry means that the setting is off.
pub struct VaultFence {
    config: FenceConfig,
    pub(super) machine: Machine,
    /// None until they could be made. What stood in the way once can be gone at the next start.
    records: Mutex<Option<Arc<Records>>>,
    ports: RwLock<Vec<u16>>,
    pub(super) programs: Programs,
    pub(super) running: Arc<Running>,
    pub(super) compiled: Arc<CompiledProfiles>,
    /// Set when the setting goes off, for what this fence started.
    pub(super) retired: Arc<AtomicBool>,
}

impl std::fmt::Debug for VaultFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultFence").finish_non_exhaustive()
    }
}

/// Whether something can start behind the fence now.
pub(super) enum Able {
    Ready { records: Arc<Records>, full: bool },
    Cannot(FenceUnavailable),
    Refuse(FenceStartError),
}

impl VaultFence {
    /// This looks at nothing yet and makes no folder. The first question does, or [Self::prepare].
    pub fn new(config: FenceConfig) -> Arc<Self> {
        Arc::new(Self {
            machine: Machine::new(config.host_program.clone(), config.probe.clone()),
            records: Mutex::default(),
            ports: RwLock::default(),
            programs: Programs::load(&config.data_dir, &config.env, config.running.clone()),
            running: config.running.clone(),
            compiled: CompiledProfiles::new(config.compile.clone()),
            retired: Arc::default(),
            config,
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.config.data_dir
    }

    /// The port this host serves people on. Port 0 is not one yet.
    pub fn set_port(&self, port: u16) {
        *self.ports.write().unwrap_or_else(PoisonError::into_inner) =
            (port != 0).then_some(port).into_iter().collect();
    }

    /// The setting went off. From now on GOAT starts programs without the fence again, so no session of this one counts as
    /// protected.
    pub(super) fn retire(&self) {
        self.retired.store(true, Ordering::SeqCst);
    }

    pub(super) fn ports(&self) -> Vec<u16> {
        self.ports
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Ask the machine and make the folders now, so that the first start need not wait. The log says what is missing.
    pub fn prepare(&self) {
        match self.able() {
            Able::Ready { full: true, .. } => {}
            Able::Ready { full: false, .. } => tracing::warn!(
                "the Vault fence works on this machine, except that agents can reach abstract sockets"
            ),
            Able::Cannot(reason) => {
                tracing::warn!(
                    reason = reason.code(),
                    "this machine cannot put up the Vault fence"
                );
            }
            Able::Refuse(error) => tracing::warn!(
                reason = error.failure.code(),
                detail = error.detail(),
                "nothing starts behind the Vault fence"
            ),
        }
    }

    /// Write down what the settings name by a full path, unless there is a list. For a host that starts with the setting on,
    /// before it starts anything. [Self::record_programs] follows once `PATH` is known.
    pub(super) fn record_settings(&self) {
        self.programs.record_settings(&(self.config.chosen)());
    }

    /// Write down where the providers' programs are on this process's `PATH` and what the settings name, unless that was
    /// done since the setting was turned on. It is called with every change of a setting and reads the accounts once.
    pub fn record_programs(&self) {
        if self.programs.is_settled() {
            return;
        }
        if let Err(error) = self.programs.record(&own_path(), (self.config.chosen)()) {
            tracing::warn!(%error, "the list of the providers' programs was not saved");
        }
    }

    /// Whether the list still belongs to this fence. After the setting went off, whoever turns it on makes a new one, and
    /// nothing from before may be in it.
    fn keeps_list(&self) -> bool {
        !self.retired.load(Ordering::SeqCst)
    }

    /// Reasons are for a person whose agents are held back.
    fn if_it_matters(&self, answer: Result<(), ProgramRefusal>) -> Result<(), ProgramRefusal> {
        answer.or_else(|refusal| {
            if self.holds_nobody_back() {
                Ok(())
            } else {
                Err(refusal)
            }
        })
    }

    /// For a start.
    pub(super) fn able(&self) -> Able {
        self.able_on(self.machine.answer())
    }

    /// For questions that start nothing.
    fn able_before(&self) -> Able {
        self.able_on(self.machine.last())
    }

    fn able_on(&self, machine: MachineFence) -> Able {
        match machine {
            MachineFence::Cannot(reason) => Able::Cannot(reason),
            MachineFence::Unknown(error) => Able::Refuse(error),
            MachineFence::Ready { launcher, full } => match self.records(&launcher) {
                Ok(records) => Able::Ready { records, full },
                Err(error) => Able::Refuse(error),
            },
        }
    }

    fn records(&self, launcher: &Path) -> Result<Arc<Records>, FenceStartError> {
        let mut made = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(records) = &*made {
            return Ok(records.clone());
        }
        let host = self.config.host_program.as_deref().unwrap_or(Path::new(""));
        let records =
            Records::make(&self.config.data_dir, &self.config.env, host, launcher).map(Arc::new)?;
        Ok(made.insert(records).clone())
    }

    /// Whether this fence keeps no agent from anything: this machine cannot fence, and nothing runs behind an earlier fence.
    /// Not when the fence only fails now. Agents from before may have changed something, and may have caused the failure.
    fn holds_nobody_back(&self) -> bool {
        self.cannot() && self.running.is_empty()
    }

    /// How to start `program`, a name or a full path, without the fence. None = as without the setting, because no agent is
    /// held back on this machine. `path` is the `PATH` to search, None for this process's own.
    ///
    /// `arguments` are the caller's own arguments that name a script or program, by full path.
    ///
    /// Every new session finds all of it read-only. Refused while a running one could still change it.
    pub fn unfenced_start(
        &self,
        program: &Path,
        arguments: &[PathBuf],
        path: Option<&std::ffi::OsStr>,
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        if self.holds_nobody_back() {
            return Ok(None);
        }
        let is_ready = matches!(self.able_before(), Able::Ready { .. }) || self.running.is_empty();
        let running = || ProgramRefusal::AgentsRunning {
            program: program.to_path_buf(),
        };
        let own = own_path();
        let claimed = (self.programs).claim(program, arguments, path.unwrap_or(&own));
        // Then only what still runs is in the way.
        let inspected = claimed.map_err(|refusal| if is_ready { refusal } else { running() })?;
        if self.running.let_change(&inspected.parts.all()) {
            return Err(running());
        }
        Ok(Some(inspected.start))
    }

    /// [Self::unfenced_start], and wait up to `limit` when it says that sessions or other starts are in the way. What one
    /// of them could change since it was written down is refused at once, because waiting does not make it safe.
    pub async fn unfenced_start_within(
        self: &Arc<Self>,
        program: &Path,
        arguments: &[PathBuf],
        limit: Duration,
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        let ask = || {
            let (fence, program) = (self.clone(), program.to_path_buf());
            let arguments = arguments.to_vec();
            let asked = tokio::task::spawn_blocking(move || {
                fence.unfenced_start(&program, &arguments, None)
            });
            async move {
                asked.await.unwrap_or_else(|error| {
                    Err(ProgramRefusal::Unusable {
                        program: PathBuf::new(),
                        reason: error.to_string(),
                    })
                })
            }
        };
        let mut left = self.running.watch();
        let wait = async {
            loop {
                left.borrow_and_update();
                match ask().await {
                    Err(ProgramRefusal::AgentsRunning { .. }) => {
                        self.running.something_left(&mut left).await;
                    }
                    answer => return answer,
                }
            }
        };
        match tokio::time::timeout(limit, wait).await {
            Ok(answer) => answer,
            Err(_) => ask().await,
        }
    }

    /// Run `start` with the programs and the settings to protect, again when they changed meanwhile. It builds a policy and then enters it in
    /// the list of what runs. None from it is another reason to try again.
    ///
    /// The programs are compared after that. So whoever claims one later sees the entry, and an earlier claim is in the
    /// policy. What starts works in the folders `work`.
    pub(super) fn while_programs_stay<T>(
        &self,
        work: &[PathBuf],
        mut start: impl FnMut(&[PathBuf], &[PathBuf]) -> Result<Option<T>, FenceStartError>,
    ) -> Result<T, FenceStartError> {
        self.running.check_no_install()?;
        for _ in 0..TRIES {
            let keep = self.programs.let_go_of_unprotected(work).map_err(|error| {
                FenceStartError::refused(
                    "programs_not_saved",
                    format!("the list of the providers' programs was not saved: {error}"),
                )
            })?;
            let settings = self.programs.account_settings();
            if let Some(started) = start(&keep, &settings)?
                && self.programs.keep() == keep
                && self.programs.account_settings() == settings
            {
                return Ok(started);
            }
        }
        Err(FenceStartError::refused(
            "programs_changed",
            "the programs to protect kept changing",
        ))
    }

    /// A start outside a session. It counts as running from here until its program has ended, or until nobody can start it
    /// any more.
    fn fenced_start(
        &self,
        records: &Records,
        scope: FenceScope<'_>,
    ) -> Result<FenceRequest, FenceStartError> {
        records.prepare_start()?;
        let work = match scope {
            FenceScope::Work { folder, .. } => Some(folder),
            FenceScope::Provider { folder, .. } => folder,
            FenceScope::Startup => None,
        };
        let work: Vec<PathBuf> = work.map(Path::to_path_buf).into_iter().collect();
        self.while_programs_stay(&work, |keep, settings| {
            let policy = self.policy_for(records, scope, keep, settings)?;
            let bytes = policy::to_bytes(&policy)?;
            let compiled = self.compiled.for_start(&records.launcher, &policy);
            let (request, watch) = FenceRequest::new(records.launcher.clone(), bytes)
                .with_compiled_profile(compiled)
                .watched();
            (self.running).enter_start(policy::fixed(&policy, &[]), watch)?;
            Ok(Some(request))
        })
    }

    /// The policy of a start outside a session.
    pub(super) fn policy_for(
        &self,
        records: &Records,
        scope: FenceScope<'_>,
        keep: &[PathBuf],
        settings: &[PathBuf],
    ) -> Result<VaultFencePolicy, FenceStartError> {
        let mut places = Places::default();
        match scope {
            FenceScope::Work {
                folder,
                private_folders,
            } => {
                places.workspaces.push(folder.to_path_buf());
                let data_dir = records.data_dir();
                // Elsewhere nothing is hidden, so there is nothing to open.
                let in_data = |path: &&&Path| {
                    let real = super::reach::resolved(path);
                    (records.data_dirs.iter()).any(|dir| {
                        path.starts_with(&dir.path)
                            || real.starts_with(super::reach::resolved(&dir.path))
                    })
                };
                for private in private_folders.iter().filter(in_data) {
                    match policy::managed_repository(data_dir, private)? {
                        None => places.writable.push(private.to_path_buf()),
                        Some(repository) if places.repository.is_none() => {
                            places.repository = Some(repository);
                        }
                        Some(_) => {
                            return Err(FenceStartError::refused(
                                "unsupported",
                                "one start cannot work in two of GOAT's own repositories",
                            ));
                        }
                    }
                }
                if places.repository.is_none() {
                    places.repository = policy::managed_repository(data_dir, folder)?;
                }
            }
            FenceScope::Provider { home, folder } => {
                places.homes = self.programs.note_homes(home)?;
                places.workspaces.extend(folder.map(Path::to_path_buf));
            }
            FenceScope::Startup => {}
        }
        policy::build(records, &self.ports(), keep, settings, &places)
    }

    /// What every agent has in common, for questions about files.
    fn common_policy(&self) -> Option<VaultFencePolicy> {
        let Able::Ready { records, .. } = self.able_before() else {
            return None;
        };
        let keep = self.programs.keep();
        {
            let settings = self.programs.account_settings();
            policy::build(
                &records,
                &self.ports(),
                &keep,
                &settings,
                &Places::default(),
            )
            .ok()
        }
    }

    fn cannot(&self) -> bool {
        matches!(self.machine.last(), MachineFence::Cannot(_))
    }
}

impl HostFence for VaultFence {
    /// May wait for the launcher while the machine is not known, so call it off the runtime.
    fn decide(&self, scope: FenceScope<'_>) -> FenceDecision {
        let records = match self.able() {
            Able::Cannot(_) => return FenceDecision::Plain,
            Able::Refuse(error) => return FenceDecision::Refuse(error),
            Able::Ready { records, .. } => records,
        };
        self.fenced_start(&records, scope)
            .map_or_else(FenceDecision::Refuse, FenceDecision::Fenced)
    }

    fn holds_back(&self) -> bool {
        !self.holds_nobody_back()
    }

    fn folders(&self) -> FolderList {
        if self.cannot() {
            return FolderList::default();
        }
        let mut private = data_folders(&self.config.data_dir, self.config.env.home.as_deref());
        let below = |name: &str| private.iter().map(|dir| dir.join(name)).collect();
        let read_only = self.common_policy().map(|policy| {
            let mut paths = policy.read_only_paths;
            paths.extend(policy.startup_paths);
            paths
        });
        let [worktrees, projects, repositories] =
            ["worktrees", "projects", policy::REPOSITORIES].map(below);
        // GOAT must not open for an agent what the policy hides from it.
        private.extend(self.config.env.open_host_folders());
        FolderList {
            worktrees,
            projects,
            repositories,
            is_incomplete: read_only.is_none() || !self.config.env.knows_all_host_folders(),
            read_only: read_only.unwrap_or_default(),
            private,
        }
    }

    fn denied_ports(&self) -> Vec<u16> {
        if self.cannot() {
            return Vec::new();
        }
        self.ports()
    }

    fn agent_writable(&self, program: &Path) -> bool {
        if self.cannot() {
            // Nobody is held back, except behind an earlier fence.
            return self.running.let_change(&[program.to_path_buf()]);
        }
        // Without a policy nothing counts as protected.
        let fixed =
            (self.common_policy()).map(|policy| policy::fixed(&policy, &self.programs.opened()));
        fixed.unwrap_or_default().lets_change(program)
            || self.running.let_change(&[program.to_path_buf()])
    }

    fn unfenced_start(
        &self,
        program: &Path,
        arguments: &[PathBuf],
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        VaultFence::unfenced_start(self, program, arguments, None)
    }

    fn sign_in_check(
        &self,
        program: &Path,
        arguments: &[PathBuf],
    ) -> Result<Option<SignInCheck>, ProgramRefusal> {
        let Some(start) = VaultFence::unfenced_start(self, program, arguments, None)? else {
            return Ok(None);
        };
        let checks = self.config.data_dir.join("cache/sign-in-checks");
        let folder = checks.join(uuid::Uuid::new_v4().simple().to_string());
        create_private_dir_all(&folder).map_err(|error| ProgramRefusal::Unusable {
            program: program.to_path_buf(),
            reason: format!("there is no folder for the check ({error})"),
        })?;
        let path = unchangeable_folders(&own_path(), &Fixed::default());
        Ok(Some(SignInCheck::new(start, path, folder)))
    }

    fn private_folder(&self) -> std::io::Result<Option<PrivateFolder>> {
        // Without waiting for the launcher, because this is asked for on the runtime too. A folder that nobody had to hide does
        // no harm.
        if matches!(self.machine.known(), Some(MachineFence::Cannot(_))) {
            return Ok(None);
        }
        // Short, because sockets lie in some of them and their paths have a limit.
        let name = uuid::Uuid::new_v4().simple().to_string();
        let folder = (self.config.data_dir)
            .join(policy::PRIVATE_STARTS)
            .join(&name[..16]);
        create_private_dir_all(&folder)?;
        Ok(Some(PrivateFolder::new(folder)))
    }

    fn claim_account(&self, homes: &[PathBuf], settings: &[PathBuf]) -> Result<(), ProgramRefusal> {
        if self.holds_nobody_back() {
            return Ok(());
        }
        for home in homes {
            self.programs.claim_home(home)?;
        }
        self.programs.claim_settings(settings)
    }

    fn account_refusal(&self, account: &str) -> Option<ProgramRefusal> {
        if self.holds_nobody_back() {
            return None;
        }
        self.programs.account_refusal(account)
    }

    fn accounts_changed(&self, change: &AccountChange) -> Vec<ProgramRefusal> {
        if !self.keeps_list() {
            return Vec::new();
        }
        let now = (self.config.chosen)();
        let refusals = self.programs.accounts_changed(&own_path(), change, now);
        if self.holds_nobody_back() {
            return Vec::new();
        }
        refusals
    }

    fn hold_for_install(&self) -> Option<InstallHold> {
        self.running.hold_for_install().map(InstallHold::new)
    }

    fn program_updated(&self, name: &str, written: &Path) -> Result<(), ProgramRefusal> {
        if !self.keeps_list() {
            return Ok(());
        }
        self.if_it_matters(self.programs.updated(name, written))
    }

    fn program_installed(&self, name: &str, written: &Path) -> Result<(), ProgramRefusal> {
        if !self.keeps_list() {
            return Ok(());
        }
        self.if_it_matters(self.programs.installed(name, written))
    }

    fn is_fenced(&self, thread: &str) -> bool {
        self.running.has_session(thread)
    }
}
