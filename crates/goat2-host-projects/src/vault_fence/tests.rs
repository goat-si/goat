//! A scratch home folder with a host in it, and what the parts of this module share in their tests.

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use goat2_engine_api::vault_fence::{FenceStartError, VaultFenceSupport};
use goat2_sandbox::{FenceMount, FencePlan, VaultFencePolicy};

use super::records::HostEnv;
use super::{FenceConfig, Running, SessionFence, SessionInput, VaultFence};

mod account_settings;
pub(super) mod binaries;
mod changes;
mod decisions;
mod homes;
mod installs;
mod program_starts;
mod repositories;
mod running;
mod servers;
mod sessions;
mod shared_libraries;
mod timing;
mod tools;
mod trusted;
mod two_steps;

/// Takes the policy, says that the fence is up and ends.
const LAUNCHER: &str = "#!/bin/sh\nread -r length\nhead -c \"$length\" >/dev/null\necho exec\n";

pub(super) struct Host {
    _dir: tempfile::TempDir,
    pub home: PathBuf,
    pub data: PathBuf,
    pub install: PathBuf,
    /// How often the launcher was asked, and what it says.
    pub asked: Arc<AtomicUsize>,
    pub answer: Arc<Mutex<Result<(), FenceStartError>>>,
    pub env: HostEnv,
    pub chosen: super::Chosen,
    /// Shared by the fences of this host, and by no other test.
    pub running: Arc<Running>,
}

impl Host {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        let install = home.join("apps/goat/versions/1");
        file(&install.join("goat2-host"), "host");
        file(&install.join("goat2-sandbox-exec"), LAUNCHER);
        let data = home.join(".goat2");
        file(&data.join("settings.json"), "{}");
        std::fs::create_dir_all(data.join("threads/t1")).unwrap();
        std::fs::create_dir_all(data.join("threads/t2")).unwrap();
        Self {
            _dir: dir,
            env: HostEnv {
                home: Some(home.clone()),
                missing_names_stay_open: !cfg!(target_os = "macos"),
                ..HostEnv::default()
            },
            home,
            data,
            install,
            asked: Arc::default(),
            answer: Arc::new(Mutex::new(Ok(()))),
            chosen: super::Chosen {
                names: ["claude", "codex", "gemini", "grok"]
                    .map(str::to_owned)
                    .to_vec(),
                ..super::Chosen::default()
            },
            running: Running::new(),
        }
    }

    pub fn config(&self) -> FenceConfig {
        let (asked, answer) = (self.asked.clone(), self.answer.clone());
        let launcher = self.install.join("goat2-sandbox-exec");
        let chosen = self.chosen.clone();
        FenceConfig {
            data_dir: self.data.clone(),
            env: self.env.clone(),
            host_program: Some(self.install.join("goat2-host")),
            probe: Arc::new(move |path| {
                assert_eq!(path, launcher, "only the launcher beside the host is asked");
                asked.fetch_add(1, Ordering::SeqCst);
                answer.lock().unwrap().clone()
            }),
            compile: Arc::new(|_: &Path, _: &[u8]| {
                Err(FenceStartError::refused("unsupported", "said the test"))
            }),
            chosen: Arc::new(move || chosen.clone()),
            running: self.running.clone(),
        }
    }

    pub fn fence(&self) -> Arc<VaultFence> {
        VaultFence::new(self.config())
    }

    /// A folder below the home folder with everything that Homebrew makes when it is installed.
    pub fn homebrew(&self, name: &str) -> PathBuf {
        let prefix = self.home.join(name);
        for folder in ["bin", "etc", "lib", "opt", "Cellar", "Frameworks"] {
            std::fs::create_dir_all(prefix.join(folder)).unwrap();
        }
        prefix
    }

    /// The launcher of this checkout beside the host.
    pub fn with_the_real_launcher(&self) -> FenceConfig {
        let launcher = std::env::current_exe().unwrap();
        let built = launcher.ancestors().nth(2).unwrap();
        let copy = self.install.join("goat2-sandbox-exec");
        std::fs::copy(built.join("goat2-sandbox-exec"), copy).unwrap();
        FenceConfig {
            probe: Arc::new(goat2_engine_api::vault_fence::probe_machine),
            compile: Arc::new(goat2_engine_api::vault_fence::compile_profile),
            ..self.config()
        }
    }

    pub fn answers(&self, answer: Result<(), &str>) {
        *self.answer.lock().unwrap() =
            answer.map_err(|code| FenceStartError::refused(code, "said the launcher"));
    }

    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// A `PATH` with these folders of the home folder, then the system's.
    pub fn path(&self, folders: &[&str]) -> std::ffi::OsString {
        let own = folders.iter().map(|folder| self.home.join(folder));
        std::env::join_paths(own.chain(["/usr/bin".into(), "/bin".into()])).unwrap()
    }
}

pub(super) fn file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Under the spawn lock: a child started at the same moment would hold a program open for writing, and Linux then
    // refuses to run it.
    goat2_engine_api::spawn_guard::create_locked(|| {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
}

pub(super) fn link(path: &Path, target: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    symlink(target, path).unwrap();
}

/// What a person chose in a setting that has the name of the file or folder.
pub(super) fn chosen(path: &Path) -> super::Choice {
    let name = path.file_name().unwrap().to_string_lossy();
    super::Choice {
        path: path.to_path_buf(),
        source: format!("the setting for {name}"),
        account: None,
    }
}

/// A full-access session of a driver that can be fenced.
pub(super) fn session(thread: &str) -> SessionInput<'_> {
    static FULL: std::sync::OnceLock<goat2_contracts::RuntimeMode> = std::sync::OnceLock::new();
    SessionInput {
        thread,
        mode: FULL.get_or_init(|| goat2_contracts::RuntimeModeKnown::FullAccess.into()),
        support: VaultFenceSupport::Supported,
        program: None,
        arguments: &[],
        provider_homes: &[],
        workspaces: &[],
        delivered: &[],
    }
}

/// What the launcher makes of the policy that a session started now would get.
pub(super) fn policy_of(fence: &Arc<VaultFence>, input: &SessionInput<'_>) -> VaultFencePolicy {
    match fence.for_session(input) {
        SessionFence::Request { lease, .. } => lease.policy.clone(),
        other => panic!("{other:?}"),
    }
}

pub(super) fn is_pinned(plan: &FencePlan, path: &Path) -> bool {
    (plan.mounts.iter())
        .any(|step| matches!(step, FenceMount::Pin { path: pin, .. } if pin == path))
}
