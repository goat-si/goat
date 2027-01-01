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
    _work: Option<PrivateFolder>,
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
    pub(super) fn around(&self, script: &str) -> Result<String, String> {
        let Some(made) = &self.around.installer else {
            return Ok(script.to_owned());
        };
        without_path_line(script).map(|rest| made.lines.clone() + rest)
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
        if is_bun(install) {
            return Err(std::io::Error::other(BUN));
        }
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
            _work: work,
        })
    }
}

const BUN: &str = "bun starts programs from folders that agents behind the Vault fence can change, and it would run without the Vault fence. So GOAT leaves this update to you: run it in a terminal, or turn the Vault fence off first.";

/// bun installs everything that a file of the person names, and puts `node_modules/.bin` of every folder above its own before
/// `PATH` for the scripts of packages. npm does too, but there GOAT names the shell of these scripts.
fn is_bun(install: &RuntimeInstall) -> bool {
    match &install.kind {
        InstallKind::BunGlobal { .. } => true,
        InstallKind::OpenCodexPackage { installer, .. } => matches!(*installer, "bun" | "pnpm"),
        _ => false,
    }
}

/// Files that decide what an update of `install` installs or starts. npm needs none here, because it is told to read none.
fn settings_of(install: &RuntimeInstall, home: Option<&Path>) -> Vec<PathBuf> {
    match &install.kind {
        InstallKind::OpenCodexPackage { .. } | InstallKind::OpenCodexDesktopHeadless => {
            settings_of_ocx(home).collect()
        }
        InstallKind::SelfUpdating { codex_home, .. } => {
            let names: &[&str] = match install.runtime.as_str() {
                // Codex takes PATH from .env.
                "codex" => &[".codex/config.toml", ".codex/.env"],
                "claude" => &[".claude/settings.json"],
                "agy" => &[".gemini"],
                "opencode" => &[".config/opencode", ".opencode"],
                other => return vec![home.unwrap_or(Path::new("/")).join(format!(".{other}"))],
            };
            match codex_home {
                Some(own) => ["config.toml", ".env"]
                    .map(|name| Path::new(own).join(name))
                    .to_vec(),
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
        InstallKind::OpenCodexPackage {
            installer: "native",
            ..
        } => {}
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

    /// Builds a direct `ocx` command for a mutating local Home operation (`ocx link revoke`).
    /// While the Vault fence is active, verifies `ocx` through `HostFence::unfenced_start` (failing
    /// closed on refusal or `Ok(None)`), verifies OpenCodex settings (`~/.opencodex` and
    /// `OPENCODEX_HOME` if set; failing closed if unknown or relative), replaces `PATH` with
    /// `unchangeable_path()`, and strips code-injection env vars.
    pub(super) async fn unfenced_ocx_command(
        &self,
        command: &str,
        login_path: Option<&str>,
    ) -> Result<Command, String> {
        let Some(fence) = active() else {
            let mut cmd =
                crate::service::runtime_install_windows::native_command(Path::new(command));
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            if let Some(path) = login_path {
                cmd.env("PATH", path);
            }
            if let Some(home) = &self.runtime_home {
                cmd.env("HOME", home);
            }
            return Ok(cmd);
        };
        let settings = ocx_settings_paths(
            self.home().as_deref(),
            std::env::var_os("OPENCODEX_HOME").as_deref(),
        )?;
        let command_owned = command.to_owned();
        let checked = off_the_runtime(move || {
            let program = Path::new(&command_owned);
            let start = fence
                .unfenced_start(program, &[])
                .map_err(std::io::Error::other)?
                .ok_or_else(|| {
                    std::io::Error::other(
                        "ocx cannot be verified for unfenced execution while the Vault fence is on",
                    )
                })?;
            check_settings(&*fence, &settings)?;
            let safe_path = goat2_engine_api::vault_fence::program::unchangeable_path()
                .ok_or_else(|| {
                    std::io::Error::other(
                        "no unchangeable PATH is available while the Vault fence is on",
                    )
                })?;
            Ok((start, safe_path))
        })
        .await
        .map_err(|error| error.to_string())?;
        let (start, safe_path) = checked;
        let mut cmd = crate::service::runtime_install_windows::native_command(&start.program);
        cmd.args(&start.args)
            .env("PATH", safe_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        goat2_host_kit::fenced_start::remove_code_variables(cmd.as_std_mut());
        if let Some(home) = &self.runtime_home {
            cmd.env("HOME", home);
        }
        Ok(cmd)
    }
}

fn ocx_settings_paths(
    home: Option<&Path>,
    env_ocx_home: Option<&std::ffi::OsStr>,
) -> Result<Vec<PathBuf>, String> {
    let mut settings: Vec<PathBuf> = settings_of_ocx(home).collect();
    if let Some(ocx_home) = env_ocx_home.filter(|v| !v.is_empty()) {
        let ocx_home = PathBuf::from(ocx_home);
        if !ocx_home.is_absolute() {
            return Err(
                "OPENCODEX_HOME must be an absolute path while the Vault fence is on".to_owned(),
            );
        }
        settings.push(ocx_home);
    }
    if settings.is_empty() {
        return Err("OpenCodex home folder is unknown while the Vault fence is on".to_owned());
    }
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence};

    use super::*;

    fn begin(runtime: &str, kind: InstallKind, writable: &str) -> Result<(), String> {
        let install = RuntimeInstall {
            row: runtime.into(),
            runtime: runtime.into(),
            command: format!("/opt/{runtime}"),
            real: String::new(),
            version_text: String::new(),
            no_version: crate::service::runtime_install::NoVersion::Unsaid,
            kind,
            shadowed: Vec::new(),
            first_on_path: true,
        };
        let mut fence = FixedFence::new(FenceDecision::Plain);
        fence.writable = writable.into();
        let begun = Around::of(&fence, &install, Some(Path::new("/home/me")));
        begun.map(drop).map_err(|error| error.to_string())
    }

    #[test]
    fn an_update_that_reads_what_agents_can_write_is_left_to_the_person() {
        let itself = |codex_home: Option<&str>| InstallKind::SelfUpdating {
            args: &["update"],
            codex_home: codex_home.map(Into::into),
        };
        for (runtime, home, writable) in [
            ("codex", None, "/home/me/.codex/config.toml"),
            ("codex", None, "/home/me/.codex/.env"),
            ("codex", Some("/other"), "/other/.env"),
            ("claude", None, "/home/me/.claude"),
            ("opencode", None, "/home/me/.config"),
            ("something", None, "/home/me/.something"),
        ] {
            let error = begin(runtime, itself(home), writable).unwrap_err();
            assert!(error.contains("run it in a terminal"), "{error}");
            assert_eq!(begin(runtime, itself(home), "/elsewhere"), Ok(()));
        }
        let ocx = InstallKind::OpenCodexPackage {
            installer: "npm",
            npm_prefix: Some("/opt".into()),
        };
        assert!(begin("ocx", ocx.clone(), "/home/me/.opencodex").is_err());
        assert_eq!(begin("ocx", ocx, "/elsewhere"), Ok(()));
    }

    #[test]
    fn bun_updates_nothing_while_the_fence_is_on() {
        let bun = InstallKind::BunGlobal {
            root: "/home/me/.bun".into(),
            bun: "/home/me/.bun/bin/bun".into(),
            package: "x",
            relink: None,
        };
        let error = begin("claude", bun, "/elsewhere").unwrap_err();
        assert!(error.contains("bun starts programs"), "{error}");
    }

    #[test]
    fn native_opencodex_is_not_treated_as_bun_while_the_fence_is_on() {
        let native_ocx = InstallKind::OpenCodexPackage {
            installer: "native",
            npm_prefix: None,
        };
        let install = RuntimeInstall {
            row: "opencodex".into(),
            runtime: "opencodex".into(),
            command: "/usr/local/bin/ocx".into(),
            real: "/usr/local/bin/ocx".into(),
            version_text: "opencodex 2.100.27".into(),
            no_version: crate::service::runtime_install::NoVersion::Unsaid,
            kind: native_ocx.clone(),
            shadowed: Vec::new(),
            first_on_path: true,
        };
        assert_eq!(programs_of(&install), vec!["/usr/local/bin/ocx".to_owned()]);
        assert!(begin("opencodex", native_ocx.clone(), "/home/me/.opencodex").is_err());
        assert_eq!(begin("opencodex", native_ocx, "/elsewhere"), Ok(()));
    }

    #[test]
    fn ocx_settings_paths_checks_opencodex_home_and_fails_closed_when_empty_or_relative() {
        assert!(ocx_settings_paths(None, None).is_err());
        assert!(ocx_settings_paths(Some(Path::new("/home/me")), Some("rel/ocx".as_ref())).is_err());
        let paths = ocx_settings_paths(Some(Path::new("/home/me")), Some("/var/ocx-home".as_ref()))
            .unwrap();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/home/me/.opencodex"),
                PathBuf::from("/var/ocx-home")
            ]
        );
        let mut fence = FixedFence::new(FenceDecision::Plain);
        fence.writable = PathBuf::from("/var/ocx-home");
        assert!(check_settings(&fence, &paths).is_err());
    }
}
