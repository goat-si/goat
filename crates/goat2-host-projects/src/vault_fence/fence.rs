//! The fence of this host while the setting is on.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_engine_api::vault_fence::{
    FenceDecision, FenceRequest, FenceScope, FenceStartError, FolderList, HostFence,
};
use goat2_sandbox::{FenceUnavailable, VaultFencePolicy};

use super::eligibility::Sessions;
use super::machine::{Machine, MachineFence, Probe};
use super::policy::{self, Places};
use super::programs::{
    Chosen, ProgramRefusal, Programs, SignInCheck, UnfencedStart, own_path, unchangeable_folders,
};
use super::reach::Fixed;
use super::records::{HostEnv, Records, data_folders};

/// What a [VaultFence] is made from.
#[derive(Clone)]
pub struct FenceConfig {
    pub data_dir: PathBuf,
    pub env: HostEnv,
    /// The running host. None when the system did not say.
    pub host_program: Option<PathBuf>,
    pub probe: Probe,
    /// What the person chose, asked once when the setting is turned on. A choice that is missing here is refused.
    pub chosen: Arc<dyn Fn() -> Chosen + Send + Sync>,
}

impl FenceConfig {
    pub(super) fn of_this_host(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            env: HostEnv::of_this_process(),
            host_program: std::env::current_exe().ok(),
            probe: Arc::new(goat2_engine_api::vault_fence::probe_machine),
            // The providers' settings lie above this crate, and nothing starts a program through this fence yet.
            chosen: Arc::new(Chosen::default),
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
    pub(super) sessions: Arc<Sessions>,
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
        let launcher =
            (config.host_program.as_deref()).and_then(crate::sandbox::launcher_beside_host);
        Arc::new(Self {
            machine: Machine::new(launcher, config.probe.clone()),
            records: Mutex::default(),
            ports: RwLock::default(),
            programs: Programs::load(&config.data_dir, config.env.home.as_deref()),
            sessions: Sessions::new(),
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
        self.sessions.retire();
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

    /// Write down where the providers' programs are on this process's `PATH`, unless that was done since the setting was
    /// turned on.
    pub fn record_programs(&self) {
        if let Err(error) = self.programs.record(&own_path(), (self.config.chosen)()) {
            tracing::warn!(%error, "the list of the providers' programs was not saved");
        }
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

    /// How to start `program`, a name or a full path, without the fence. None = as without the setting, because no agent is
    /// held back on this machine. `path` is the `PATH` to search, None for this process's own.
    ///
    /// From this call on every new session finds the program read-only. Refused while a running one could still change it.
    pub fn unfenced_start(
        &self,
        program: &Path,
        path: Option<&std::ffi::OsStr>,
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        // Without records nothing starts behind the fence, so no agent is held back from the program either.
        if !matches!(self.able_before(), Able::Ready { .. }) {
            return Ok(None);
        }
        let own = own_path();
        let inspected = self.programs.claim(program, path.unwrap_or(&own))?;
        if self.sessions.let_change(&inspected.keep) {
            return Err(ProgramRefusal::AgentsRunning {
                program: program.to_path_buf(),
            });
        }
        Ok(Some(inspected.start))
    }

    /// GOAT itself updated the provider's program `name` and wrote it to `written`. Without this call, a program that was away for a
    /// moment is not used again, because an agent could have put another one there.
    pub fn program_updated(&self, name: &str, written: &Path) {
        if let Err(error) = self.programs.updated(name, written) {
            tracing::warn!(%error, "the list of the providers' programs was not saved");
        }
    }

    /// [Self::unfenced_start], and wait up to `limit` for running sessions that could still change the program.
    pub async fn unfenced_start_within(
        self: &Arc<Self>,
        program: &Path,
        limit: Duration,
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        let ask = || {
            let (fence, program) = (self.clone(), program.to_path_buf());
            let asked = tokio::task::spawn_blocking(move || fence.unfenced_start(&program, None));
            async move {
                asked.await.unwrap_or_else(|error| {
                    Err(ProgramRefusal::Unusable {
                        program: PathBuf::new(),
                        reason: error.to_string(),
                    })
                })
            }
        };
        let mut left = self.sessions.watch();
        let wait = async {
            loop {
                left.borrow_and_update();
                match ask().await {
                    Err(ProgramRefusal::AgentsRunning { .. }) if left.changed().await.is_ok() => {}
                    answer => return answer,
                }
            }
        };
        match tokio::time::timeout(limit, wait).await {
            Ok(answer) => answer,
            Err(_) => ask().await,
        }
    }

    /// How to check the sign-in of an account in the system's store, which only works without the fence.
    pub fn sign_in_check(&self, program: &Path) -> Result<Option<SignInCheck>, ProgramRefusal> {
        let Some(start) = self.unfenced_start(program, None)? else {
            return Ok(None);
        };
        let checks = self.config.data_dir.join("cache/sign-in-checks");
        let folder = checks.join(uuid::Uuid::new_v4().simple().to_string());
        create_private_dir_all(&folder).map_err(|error| ProgramRefusal::Unusable {
            program: program.to_path_buf(),
            reason: format!("there is no folder for the check ({error})"),
        })?;
        Ok(Some(SignInCheck {
            start,
            path: unchangeable_folders(&own_path(), &Fixed::default()),
            folder,
        }))
    }

    /// The policy of a start outside a session.
    pub(super) fn policy_for(
        &self,
        records: &Records,
        scope: FenceScope<'_>,
    ) -> Result<VaultFencePolicy, FenceStartError> {
        let mut places = Places::default();
        match scope {
            FenceScope::Work {
                folder,
                private_repository,
            } => {
                places.workspaces.push(folder.to_path_buf());
                places
                    .writable
                    .extend(private_repository.map(Path::to_path_buf));
            }
            FenceScope::Provider { home, folder } => {
                let home = home.filter(|home| records.is_in_data_folder(home));
                places.writable.extend(home.map(Path::to_path_buf));
                places.workspaces.extend(folder.map(Path::to_path_buf));
            }
            FenceScope::Startup => {}
        }
        records.prepare_start()?;
        let keep = self.programs.let_go_of_unprotected();
        policy::build(records, &self.ports(), &keep, &places)
    }

    /// What every agent has in common, for questions about files.
    fn common_policy(&self) -> Option<VaultFencePolicy> {
        let Able::Ready { records, .. } = self.able_before() else {
            return None;
        };
        let keep = self.programs.keep();
        policy::build(&records, &self.ports(), &keep, &Places::default()).ok()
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
        let request = self.policy_for(&records, scope).and_then(|policy| {
            let bytes = policy::to_bytes(&policy)?;
            Ok(FenceRequest::new(records.launcher.clone(), bytes))
        });
        request.map_or_else(FenceDecision::Refuse, FenceDecision::Fenced)
    }

    fn folders(&self) -> FolderList {
        if self.cannot() {
            return FolderList::default();
        }
        let private = data_folders(&self.config.data_dir, self.config.env.home.as_deref());
        let below = |name: &str| private.iter().map(|dir| dir.join(name)).collect();
        let read_only = self.common_policy().map(|policy| {
            let mut paths = policy.read_only_paths;
            paths.extend(policy.startup_paths);
            paths
        });
        FolderList {
            worktrees: below("worktrees"),
            projects: below("projects"),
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
            return false;
        }
        // Without a policy nothing counts as protected.
        let fixed = self.common_policy().map(|policy| policy::fixed(&policy));
        fixed.unwrap_or_default().lets_change(program)
            || self.sessions.let_change(&[program.to_path_buf()])
    }
}
