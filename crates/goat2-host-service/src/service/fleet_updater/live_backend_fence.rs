//! Programs of runtimes on this computer while the Vault fence is on.
//!
//! What only reads runs behind the fence ([LiveFleetBackend::run_runtime_script]). An update cannot, so it runs only programs that
//! agents could not have changed since the fence went on, and reads no settings that they can write ([installer]). Nothing runs or
//! starts behind the fence meanwhile, and the fence hears that the program at this place is GOAT's. It never learns about another
//! place this way, so it does not matter who asked for the update.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::vault_fence::{HostFence, InstallHold, PrivateFolder, active, begin_install};
use goat2_host_kit::fenced_start::installer::{Installer, installer};
use goat2_host_kit::fenced_start::off_the_runtime;
use tokio::process::Command;

use super::{FleetTarget, LiveFleetBackend, RuntimeInstall, ScriptOutput};
use crate::service::runtime_install::{self, InstallKind};

/// Dropping it lets agents start again, unless the installer still has a copy of the hold.
pub(super) struct FencedUpdate {
    fence: Arc<dyn HostFence>,
    hold: InstallHold,
    around: Arc<Around>,
}

/// What surrounds the installer. The folder is removed with the last copy.
struct Around {
    /// None on a machine where no agent is held back.
    installer: Option<Installer>,
    work: Option<PrivateFolder>,
}

impl FencedUpdate {
    /// Ok(None) without a fence, and for another machine, which has its own. Err when agents could have changed what would run.
    pub(super) async fn begin(
        target: &FleetTarget,
        install: &RuntimeInstall,
        home: Option<PathBuf>,
    ) -> Result<Option<Self>, String> {
        if !target.is_local {
            return Ok(None);
        }
        let Some((fence, hold)) = begin_install(&install.runtime).await? else {
            return Ok(None);
        };
        let (asked, install) = (fence.clone(), install.clone());
        let around = off_the_runtime(move || Around::of(&*asked, &install, home.as_deref())).await;
        let around = around.map_err(|error| error.to_string())?;
        Ok(Some(Self {
            fence,
            hold,
            around: Arc::new(around),
        }))
    }

    /// For the installer, which can run longer than GOAT waits for it.
    pub(super) fn hold(&self) -> Box<dyn std::any::Any + Send> {
        Box::new((self.hold.clone(), self.around.clone()))
    }

    /// `script`, which begins with a line for `PATH`, without the folders in which agents work.
    pub(super) fn around(&self, install: &RuntimeInstall, script: &str) -> Result<String, String> {
        let Some(made) = &self.around.installer else {
            return Ok(script.to_owned());
        };
        let mut lines = made.lines.clone();
        // bun has settings and a sign-in there that agents can write. BUN_INSTALL says where it installs.
        if let (InstallKind::BunGlobal { .. }, Some(work)) = (&install.kind, &self.around.work) {
            let work = runtime_install::sh_quote(&work.path().to_string_lossy());
            lines.push_str(&format!(
                "HOME={work}\nXDG_CONFIG_HOME={work}\nexport HOME XDG_CONFIG_HOME\n"
            ));
        }
        without_path_line(script).map(|rest| lines + rest)
    }

    /// The installer is done. Err says why GOAT does not use the program now although it did before.
    pub(super) async fn finish(self, install: &RuntimeInstall) -> Result<(), String> {
        let command = install.command.clone();
        // It reads the program and its libraries. A panic drops the hold as well.
        let told = tokio::task::spawn_blocking(move || {
            let written = Path::new(&command);
            let Some(name) = written.file_stem().and_then(|name| name.to_str()) else {
                return Ok(());
            };
            self.fence.program_updated(name, written)
        });
        match told.await {
            Ok(answer) => answer.map_err(|refusal| refusal.to_string()),
            Err(error) => {
                tracing::warn!(%error, "an updated program was not handed to the Vault fence");
                Err(
                    "GOAT could not check it. Turn the Vault fence off and on again to use it."
                        .into(),
                )
            }
        }
    }
}

impl Around {
    fn of(
        fence: &dyn HostFence,
        install: &RuntimeInstall,
        home: Option<&Path>,
    ) -> std::io::Result<Self> {
        let programs = programs_of(install);
        for program in &programs {
            (fence.unfenced_start(Path::new(program), &[])).map_err(std::io::Error::other)?;
        }
        check_settings(fence, &settings_of(install, home))?;
        let work = fence.private_folder()?;
        let word = (work.as_ref())
            .map(|folder| runtime_install::sh_quote(&folder.path().to_string_lossy()));
        let programs: Vec<&Path> = programs.iter().map(Path::new).collect();
        Ok(Self {
            installer: installer(&programs, word.as_deref()),
            work,
        })
    }
}

/// Files that decide what an update of `install` installs or starts. npm needs none here, because it is told to read none.
fn settings_of(install: &RuntimeInstall, home: Option<&Path>) -> Vec<PathBuf> {
    let of_bun = |folder: &Path| {
        ["package.json", "bun.lock", "bun.lockb", "bunfig.toml"].map(|name| folder.join(name))
    };
    match &install.kind {
        InstallKind::BunGlobal { root, .. } => {
            of_bun(&Path::new(root).join("install/global")).to_vec()
        }
        InstallKind::OpenCodexPackage { npm_prefix, .. } => {
            let real = std::fs::canonicalize(&install.command).unwrap_or_default();
            let global = (real.ancestors()).find(|dir| dir.ends_with("install/global"));
            let of_bun = global.filter(|_| npm_prefix.is_none()).map(of_bun);
            (of_bun.into_iter().flatten())
                .chain(settings_of_ocx(home))
                .collect()
        }
        InstallKind::OpenCodexDesktopHeadless => settings_of_ocx(home).collect(),
        InstallKind::SelfUpdating { codex_home, .. } => {
            let names: &[&str] = match install.runtime.as_str() {
                "codex" => &[".codex/config.toml"],
                "claude" => &[".claude/settings.json"],
                "agy" => &[".gemini"],
                "opencode" => &[".config/opencode", ".opencode"],
                "cursor" => &[".cursor"],
                other => return vec![home.unwrap_or(Path::new("/")).join(format!(".{other}"))],
            };
            match codex_home {
                Some(own) => vec![Path::new(own).join("config.toml")],
                None => (home.into_iter())
                    .flat_map(|home| names.iter().map(|name| home.join(name)))
                    .collect(),
            }
        }
        _ => Vec::new(),
    }
}

fn settings_of_ocx(home: Option<&Path>) -> impl Iterator<Item = PathBuf> + use<> {
    home.map(|home| home.join(".opencodex")).into_iter()
}

fn check_settings(fence: &dyn HostFence, settings: &[PathBuf]) -> std::io::Result<()> {
    match settings.iter().find(|path| fence.agent_writable(path)) {
        None => Ok(()),
        Some(path) => Err(std::io::Error::other(format!(
            "Agents behind the Vault fence can change {}, which decides what this would start without the Vault fence. So GOAT leaves it to you: run it in a terminal, or turn the Vault fence off first.",
            path.display()
        ))),
    }
}

/// Everything that an update of `install` starts, apart from the system's own.
fn programs_of(install: &RuntimeInstall) -> Vec<String> {
    let mut programs = vec![install.command.clone()];
    match &install.kind {
        InstallKind::NpmGlobal { npm, .. } | InstallKind::NpmMigrate { npm, .. } => {
            programs.push(npm.clone());
        }
        InstallKind::BunGlobal { bun, .. } => programs.push(bun.clone()),
        InstallKind::VitePlusGlobal { vp, .. } => programs.push(vp.clone()),
        InstallKind::Homebrew { brew, .. } => programs.push(brew.clone()),
        InstallKind::OpenCodexPackage {
            npm_prefix: Some(prefix),
            ..
        } => programs.push(format!("{prefix}/bin/npm")),
        InstallKind::OpenCodexPackage { installer, .. } => programs.push((*installer).to_owned()),
        _ => {}
    }
    programs
}

fn without_path_line(script: &str) -> Result<&str, String> {
    let rest = script
        .strip_prefix("PATH=")
        .and_then(|rest| rest.split_once("; export PATH\n"));
    rest.map(|(_, rest)| rest).ok_or_else(|| {
        "GOAT cannot set PATH for this update while the Vault fence is on".to_owned()
    })
}

impl LiveFleetBackend {
    pub(super) fn home(&self) -> Option<PathBuf> {
        (self.runtime_home.clone()).or_else(goat2_engine_api::home::home_dir)
    }

    /// [Self::runtime_command] for a script that runs without the fence. On this machine its shell finds only programs that agents
    /// cannot change.
    pub(super) async fn unfenced_command(
        &self,
        target: &FleetTarget,
        script: &str,
    ) -> Result<Command, String> {
        let mut command = self.runtime_command(target, script)?;
        if target.is_local && active().is_some() {
            let made = off_the_runtime(|| Ok(installer(&[], None))).await;
            if let Some(made) = made.map_err(|error| error.to_string())? {
                command.env("PATH", made.path);
            }
            goat2_host_kit::fenced_start::remove_code_variables(command.as_std_mut());
        }
        Ok(command)
    }

    /// [Self::run_runtime_script] without the fence, for a program that GOAT itself just wrote or that acts for the person.
    pub(super) async fn run_unfenced_script(
        &self,
        target: &FleetTarget,
        script: &str,
        timeout: Duration,
    ) -> Result<ScriptOutput, String> {
        let mut command = self.unfenced_command(target, script).await?;
        command.kill_on_drop(true);
        let output = async {
            if target.is_local {
                goat2_engine_api::spawn_guard::tokio_output_in_tree(&mut command).await
            } else {
                goat2_host_kit::fenced_start::output_behind_fence(&mut command).await
            }
        };
        let output = tokio::time::timeout(timeout, output).await;
        output
            .map_err(|_| format!("the command timed out after {}s", timeout.as_secs()))?
            .map(ScriptOutput::from)
            .map_err(|error| format!("could not start the command: {error}"))
    }

    /// The first lines of a script in which `ocx` at `command` changes settings of the person, which no agent may do through it. They
    /// are `path` without a fence and on another machine. Err when agents could have changed the program or its settings. The folder has
    /// to stay until the script ends.
    pub(super) async fn lines_for_ocx(
        &self,
        target: &FleetTarget,
        command: &str,
        path: String,
    ) -> Result<(String, Option<PrivateFolder>), String> {
        let Some(fence) = active().filter(|_| target.is_local) else {
            return Ok((path, None));
        };
        let command = command.to_owned();
        let settings: Vec<PathBuf> = settings_of_ocx(self.home().as_deref()).collect();
        let made = off_the_runtime(move || {
            let program = Path::new(&command);
            (fence.unfenced_start(program, &[])).map_err(std::io::Error::other)?;
            check_settings(&*fence, &settings)?;
            let work = fence.private_folder()?;
            let word = (work.as_ref())
                .map(|folder| runtime_install::sh_quote(&folder.path().to_string_lossy()));
            Ok((installer(&[program], word.as_deref()), work))
        });
        let (made, work) = made.await.map_err(|error| error.to_string())?;
        Ok(match made {
            Some(made) => (made.lines, work),
            None => (path, None),
        })
    }
}
