//! A fence that writes down what it is told, and a host with accounts, for the tests of [super::fence_change] and
//! [super::fence_install].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::{ProviderConfigPatch, ProviderEnvironmentPatch, ThreadId};
use goat2_engine_api::vault_fence::{
    AccountChange, FenceDecision, FenceScope, FolderList, HostFence, InstallHold, PrivateFolder,
    ProgramRefusal, SignInCheck, UnfencedStart,
};
use goat2_host_store::{LaneAStore, ThreadStore};

use super::{ProviderInstance, ProviderRefusal, Providers};
use crate::engine::EngineFactory;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::{ProvidersHost, SigninLink};

/// Counts what is said to it.
#[derive(Default)]
pub(super) struct Fence {
    pub changes: Mutex<Vec<AccountChange>>,
    /// What it answers to a change.
    pub reasons: Mutex<Vec<ProgramRefusal>>,
    pub installed: Mutex<Vec<(String, PathBuf)>>,
    pub updated: Mutex<Vec<(String, PathBuf)>>,
    /// The names that count.
    pub known: Mutex<Vec<String>>,
    /// A session runs behind it.
    pub is_busy: Mutex<bool>,
    /// Alive for as long as an install holds agents back.
    pub held: Mutex<std::sync::Weak<()>>,
    /// The next program that is handed over makes it panic.
    pub panics: Mutex<bool>,
}

impl Fence {
    pub fn is_held(&self) -> bool {
        self.held.lock().unwrap().strong_count() > 0
    }

    fn answer(&self, name: &str) -> Result<(), ProgramRefusal> {
        if *self.panics.lock().unwrap() {
            panic!("a test wants this");
        }
        if self.known.lock().unwrap().iter().any(|known| known == name) {
            return Ok(());
        }
        Err(ProgramRefusal::NotRecorded { name: name.into() })
    }
}

impl HostFence for Fence {
    fn decide(&self, _scope: FenceScope<'_>) -> FenceDecision {
        FenceDecision::Plain
    }
    fn holds_back(&self) -> bool {
        true
    }

    fn folders(&self) -> FolderList {
        FolderList::default()
    }
    fn denied_ports(&self) -> Vec<u16> {
        Vec::new()
    }
    fn agent_writable(&self, _program: &Path) -> bool {
        false
    }
    fn unfenced_start(
        &self,
        program: &Path,
        _arguments: &[PathBuf],
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        let name = program.to_string_lossy().into_owned();
        if self.known.lock().unwrap().contains(&name) {
            return Ok(None);
        }
        Err(ProgramRefusal::NotRecorded { name })
    }
    fn sign_in_check(
        &self,
        _program: &Path,
        _arguments: &[PathBuf],
    ) -> Result<Option<SignInCheck>, ProgramRefusal> {
        Ok(None)
    }
    fn private_folder(&self) -> std::io::Result<Option<PrivateFolder>> {
        Ok(None)
    }
    fn claim_account(
        &self,
        _homes: &[PathBuf],
        _settings: &[PathBuf],
    ) -> Result<(), ProgramRefusal> {
        unimplemented!()
    }

    fn account_refusal(&self, _account: &str) -> Option<ProgramRefusal> {
        None
    }
    fn accounts_changed(&self, change: &AccountChange) -> Vec<ProgramRefusal> {
        self.changes.lock().unwrap().push(change.clone());
        self.reasons.lock().unwrap().clone()
    }
    fn hold_for_install(&self) -> Option<InstallHold> {
        if *self.is_busy.lock().unwrap() {
            return None;
        }
        let held = Arc::new(());
        *self.held.lock().unwrap() = Arc::downgrade(&held);
        Some(InstallHold::new(held))
    }
    fn program_updated(&self, name: &str, written: &Path) -> Result<(), ProgramRefusal> {
        assert!(self.is_held(), "agents could start already");
        let program = (name.to_owned(), written.to_path_buf());
        self.updated.lock().unwrap().push(program);
        self.answer(name)
    }
    fn program_installed(&self, name: &str, written: &Path) -> Result<(), ProgramRefusal> {
        assert!(self.is_held(), "agents could start already");
        let program = (name.to_owned(), written.to_path_buf());
        self.installed.lock().unwrap().push(program);
        self.known.lock().unwrap().push(name.to_owned());
        self.answer(name)
    }
    fn is_fenced(&self, _thread: &str) -> bool {
        *self.is_busy.lock().unwrap()
    }
}

/// A host with nothing but accounts.
#[derive(Clone)]
pub(super) struct Host {
    pub providers: Arc<Providers>,
    store: Arc<dyn ThreadStore>,
    pub engine: FakeEngine,
}

#[async_trait::async_trait]
impl ProvidersHost for Host {
    fn track(&self, _task: &tokio::task::JoinHandle<()>) {}
    fn publish_refreshed(&self, _id: &ThreadId) -> bool {
        false
    }
    fn signin_links(&self) -> Vec<SigninLink> {
        Vec::new()
    }
    fn store(&self) -> &Arc<dyn ThreadStore> {
        &self.store
    }
    fn providers(&self) -> &Providers {
        &self.providers
    }
    fn sandbox_gate_reason(&self) -> Option<String> {
        None
    }
    fn plan_mode_enabled(&self) -> bool {
        false
    }
    async fn host_skills(
        &self,
        _driver: &str,
        _cwd: Option<&str>,
    ) -> Vec<goat2_contracts::ServerProviderSkill> {
        Vec::new()
    }
    fn clone_host(&self) -> Arc<dyn ProvidersHost> {
        Arc::new(self.clone())
    }
}

/// A patch: (name, value), None removes it.
pub(super) type Patch<'a> = &'a [(&'a str, Option<&'a str>)];

impl Host {
    pub fn open(data: &Path) -> Self {
        Self::with(data, FakeScript::default())
    }

    /// Every provider is the fake one.
    pub fn with(data: &Path, script: FakeScript) -> Self {
        let engine = FakeEngine::new(script);
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> =
            ["codex", "claudeAgent", "opencode", "grok"]
                .map(|driver| {
                    let factory: Arc<dyn EngineFactory> = Arc::new(engine.clone());
                    (driver.to_owned(), factory)
                })
                .into();
        let (store, _) = LaneAStore::open(&data.join("store")).unwrap();
        Self {
            providers: Arc::new(Providers::open(data, factories)),
            store: Arc::new(store),
            engine,
        }
    }

    /// Add or change an account, as a command does it.
    pub async fn set(
        &self,
        id: &str,
        driver: &str,
        config: Patch<'_>,
        variables: Patch<'_>,
    ) -> Result<Option<String>, ProviderRefusal> {
        let instance = ProviderInstance {
            instance_id: id.to_owned(),
            driver: driver.to_owned(),
            enabled: true,
            ..ProviderInstance::default()
        };
        self.set_whole(instance, config, variables).await
    }

    pub async fn set_whole(
        &self,
        instance: ProviderInstance,
        config: Patch<'_>,
        variables: Patch<'_>,
    ) -> Result<Option<String>, ProviderRefusal> {
        let value = |value: &Option<&str>| value.map(str::to_owned);
        let config = config
            .iter()
            .map(|(key, new)| ((*key).to_owned(), value(new)));
        let config = ProviderConfigPatch(config.collect());
        let variables: Vec<_> = (variables.iter())
            .map(|(name, new)| ProviderEnvironmentPatch {
                name: (*name).to_owned(),
                value: value(new),
                sensitive: None,
            })
            .collect();
        (self.providers)
            .set_instance_with_auth_barrier(self, instance, &config, &variables, false)
            .await
    }
}

/// Run a test again in a process of its own whose home folder and `PATH` are scratch ones, and there on a runtime with one
/// thread, because a fence for a test belongs to one. `name` is the full one of the test.
pub(super) fn in_own_home(name: &str, test: impl AsyncFnOnce(&Path)) {
    const MARK: &str = "FENCE_CHANGE_TEST_HOME";
    if let Some(home) = std::env::var_os(MARK) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        return runtime.block_on(test(Path::new(&home)));
    }
    let dir = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir(home.join("bin")).unwrap();
    let mut again = std::process::Command::new(std::env::current_exe().unwrap());
    goat2_engine_api::process::scrub_host_runtime_env(&mut again);
    for name in ["CODEX_HOME", "CLAUDE_CONFIG_DIR", "USERPROFILE"] {
        again.env_remove(name);
    }
    let output = again
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("HOME", &home)
        .env(
            "PATH",
            // Installers write to the second one.
            format!("{0}/bin:{0}/.local/bin:/usr/bin:/bin", home.display()),
        )
        .env(MARK, &home)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}\n{errors}");
    assert!(text.contains("1 passed"), "{text}");
}
