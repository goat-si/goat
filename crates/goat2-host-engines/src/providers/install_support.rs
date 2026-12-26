//! What an install needs to know about the machine besides its script (see [super]): the environment it runs in,
//! which package manager owns the copy it would replace, which npm package it installs on this OS, and whether
//! GOAT was stopped in the middle of the last one.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use goat2_contracts::{ProviderInstallPhase, ProviderInstallState};
use goat2_engine_api::install_lock::{InstallLock, InstallLockError, LOCKS_DIR, acquire};

use super::{Ended, Method, NPM_LOCK_WAIT, Recipe, Run, WAITING};

/// The npm package `recipe` installs on this OS; None for a vendor's own installer. Some CLIs differ (OpenCode is
/// an npm package on Windows, Grok is not).
pub(crate) fn npm_package(recipe: &Recipe) -> Option<&'static str> {
    #[cfg(windows)]
    if let Some(windows) = super::windows::windows_recipe_for(recipe.driver) {
        return match &windows.method {
            super::windows::WindowsMethod::Npm { package, .. } => Some(package),
            super::windows::WindowsMethod::VendorPowerShell { .. } => None,
        };
    }
    match &recipe.method {
        Method::Npm { package, .. } => Some(package),
        Method::VendorScript { .. } => None,
    }
}

/// The npm package that `driver`'s CLI was installed from before its recipe used the vendor's installer.
pub(super) fn earlier_npm_package(driver: &str) -> Option<&'static str> {
    (driver == "omo").then_some("omo-ai")
}

/// The npm package a copy of `recipe`'s CLI on this machine may be from, whatever installs it now.
pub(crate) fn known_npm_package(recipe: &Recipe) -> Option<&'static str> {
    npm_package(recipe).or_else(|| earlier_npm_package(recipe.driver))
}

/// The PATH an installer runs with: this host's, then the folders node and npm are usually in. On Windows the
/// host first takes over what the registry's PATH gained since it started, so Node.js installed a moment ago is
/// found, and so is the CLI by the check that follows.
fn installer_path() -> Option<OsString> {
    #[cfg(windows)]
    goat2_engine_api::windows_path::refresh();
    let home = goat2_engine_api::home::home_dir();
    let dirs = goat2_engine_api::cli_dirs::on_this_machine(home.as_deref());
    goat2_engine_api::cli_dirs::appended(std::env::var_os("PATH").as_deref(), &dirs)
}

/// The environment of an installer: this host's without what belongs to the host or to the desktop app around it.
pub(super) fn prepare_env(command: &mut Command) {
    goat2_engine_api::process::scrub_host_runtime_env(command);
    if let Some(path) = installer_path() {
        command.env("PATH", path);
    }
    // Windows PowerShell 5.1 builds its own when there is none. One inherited from PowerShell 7 names folders
    // whose modules 5.1 cannot load, and Get-FileHash, which vendor scripts check downloads with, is gone.
    #[cfg(windows)]
    command.env_remove("PSModulePath");
}

impl Run {
    /// The machine's lock at `path`. None: it cannot be used, which only an npm install needs. A vendor's own
    /// installer writes nothing another CLI's does, so it runs without one.
    pub(super) async fn machine_lock(
        &mut self,
        path: &Path,
        state: &(impl Fn(ProviderInstallPhase, Option<String>) -> ProviderInstallState + Sync),
        first_message: Option<String>,
    ) -> Result<Option<InstallLock>, Ended> {
        let recipe = self.recipe;
        let without = |error: InstallLockError| {
            tracing::warn!(%error, "install lock not taken");
            without_lock(recipe, &error).map_or(Ok(None), |why| Err(Ended::Refused(why)))
        };
        match acquire(path, Duration::ZERO).await {
            Ok(held) => return Ok(Some(held)),
            Err(InstallLockError::TimedOut(_)) => {}
            Err(error) => return without(error),
        }
        let _ = self.updates.send(state(
            ProviderInstallPhase::Downloading,
            Some(WAITING.into()),
        ));
        let mut cancel = self.cancel.clone();
        tokio::select! {
            held = acquire(path, NPM_LOCK_WAIT) => {
                let held = held.map_or_else(without, |held| Ok(Some(held)));
                // Its turn came: it installs now.
                if held.is_ok() {
                    let _ = self.updates.send(state(ProviderInstallPhase::Downloading, first_message));
                }
                held
            }
            _ = cancel.wait_for(|c| *c) => Err(Ended::Cancelled),
        }
    }
}

/// Why `recipe` is not installed when the machine's lock was not taken; None when it runs without one. Two npm
/// installs at once can break the prefix they share. A vendor's own installer needs the lock only against itself, so
/// a folder GOAT cannot write its locks into does not stop it.
fn without_lock(recipe: &Recipe, error: &InstallLockError) -> Option<String> {
    let name = recipe.display_name;
    match error {
        InstallLockError::TimedOut(_) => Some(format!(
            "Another install on this machine is still running. Install {name} again when it ends."
        )),
        InstallLockError::Io { .. } => npm_package(recipe).map(|_| {
            format!(
                "GOAT cannot write to ~/{LOCKS_DIR}, where it keeps two npm installs apart. Give your account access to that folder, then Install again."
            )
        }),
    }
}

/// Whether PATH holds a program by one of `recipe`'s names (nothing is started).
pub(crate) fn is_on_host_path(recipe: &Recipe) -> bool {
    let folders: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| goat2_engine_api::path_env::executable_folders(&path).collect())
        .unwrap_or_default();
    super::installed_files(recipe, &folders).next().is_some()
}

/// What a person reads when the CLI just installed is in a folder the host does not search: node of a version
/// manager set up after GOAT started.
pub(super) fn restart_note(recipe: &Recipe, found: &Path) -> Option<String> {
    let folder = found.parent()?;
    let path = std::env::var_os("PATH");
    (!goat2_engine_api::cli_dirs::is_on_path(folder, path.as_deref())).then(|| {
        format!(
            "{} is installed. Restart GOAT so it finds it.",
            recipe.display_name
        )
    })
}

/// The command that updates the copy at `found` when another package manager owns it. `npm install -g` would fail
/// over its files or add a second copy that PATH never reaches. `package`: its npm name.
pub fn manager_command(found: &Path, package: &str) -> Option<String> {
    let real = std::fs::canonicalize(found).unwrap_or_else(|_| found.to_path_buf());
    [real.as_path(), found]
        .into_iter()
        .find_map(|path| owner_of(&path.to_string_lossy(), package))
}

/// [manager_command] from the path alone, so every OS's layouts are tested on every OS. The fleet updater reads
/// the same ones (goat2-host-service runtime_install_classify.rs, runtime_install_windows_classify.rs).
fn owner_of(path: &str, package: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let lower = path.to_ascii_lowercase();
    let has = |part: &str| lower.contains(part);
    // The folder after `part`: the manager's own name of the package.
    let named = |part: &str| {
        let name = path
            .get(lower.find(part)? + part.len()..)?
            .split('/')
            .next()?;
        let plain = |c: char| c.is_ascii_alphanumeric() || "@._+-".contains(c);
        (!name.is_empty() && !name.starts_with('-') && name.chars().all(plain))
            .then(|| name.to_owned())
    };
    if let Some(name) = named("/cellar/") {
        return Some(format!("brew upgrade {name}"));
    }
    if let Some(name) = named("/caskroom/") {
        return Some(format!("brew upgrade --cask {name}"));
    }
    if let Some(name) = named("/scoop/apps/") {
        return Some(format!("scoop update {name}"));
    }
    if has("/microsoft/winget/") {
        return Some("winget upgrade".to_owned());
    }
    if has("/chocolatey/") {
        return Some("choco upgrade".to_owned());
    }
    if has("/volta/") || has("/.volta/") || lower.ends_with("/volta-shim") {
        return Some(format!("volta install {package}"));
    }
    if has("/install/global/node_modules/") || has("/.bun/bin/") {
        return Some(format!("bun add -g {package}@latest"));
    }
    if has("/pnpm/") || has("/.pnpm/") {
        return Some(format!("pnpm add -g {package}@latest"));
    }
    if has("/packages/standalone/") || has("/programs/openai/codex/") {
        return Some("codex update".to_owned());
    }
    None
}

/// A file that is there while an npm install of one CLI runs. npm that GOAT (or a crash of it) ended half way
/// leaves the copy it was replacing in a folder of its own, and the next install may only clear that folder when
/// it knows no npm still uses it. Written and removed under the machine's npm lock.
pub(super) struct Unfinished(Option<PathBuf>);

impl Unfinished {
    /// Beside the npm lock `lock`, for the program `binary`. The second value: the last install was not finished.
    pub(super) fn begin(lock: Option<&Path>, binary: &str) -> (Self, bool) {
        let file = lock.map(|lock| lock.with_file_name(format!("npm-{binary}.unfinished")));
        let before = file.as_deref().is_some_and(Path::is_file);
        if let Some(file) = &file
            && let Err(error) = std::fs::write(file, "")
        {
            tracing::warn!(%error, "the start of an npm install could not be noted");
        }
        (Self(file), before)
    }

    /// npm ended by itself, so it put back or finished what it had moved.
    pub(super) fn ended(self) {
        if let Some(file) = &self.0
            && let Err(error) = std::fs::remove_file(file)
        {
            tracing::warn!(%error, "the end of an npm install could not be noted");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_another_manager_owns_is_updated_by_it() {
        let codex = "@openai/codex";
        for (path, expected) in [
            (
                "/opt/homebrew/Cellar/codex/0.180.0/bin/codex",
                "brew upgrade codex",
            ),
            (
                "/opt/homebrew/Caskroom/codex/0.180.0/codex",
                "brew upgrade --cask codex",
            ),
            (
                "/home/a/.bun/install/global/node_modules/@openai/codex/bin/codex.js",
                "bun add -g @openai/codex@latest",
            ),
            (
                "/home/a/.local/share/pnpm/codex",
                "pnpm add -g @openai/codex@latest",
            ),
            (
                "/Users/a/Library/pnpm/bin/codex",
                "pnpm add -g @openai/codex@latest",
            ),
            (
                "/home/a/.volta/bin/volta-shim",
                "volta install @openai/codex",
            ),
            (
                "/home/a/.codex/packages/standalone/releases/1/codex",
                "codex update",
            ),
            (
                r"C:\Users\a\scoop\apps\codex\current\codex.exe",
                "scoop update codex",
            ),
            (
                r"C:\Users\a\AppData\Local\Microsoft\WinGet\Packages\OpenAI.Codex\codex.exe",
                "winget upgrade",
            ),
            (
                r"C:\Users\a\AppData\Local\Volta\bin\codex.cmd",
                "volta install @openai/codex",
            ),
        ] {
            assert_eq!(owner_of(path, codex).as_deref(), Some(expected), "{path}");
        }
        for path in [
            "/usr/local/bin/codex",
            "/home/a/.local/bin/codex",
            "/home/a/.nvm/versions/node/v22.1.0/lib/node_modules/@openai/codex/bin/codex.js",
            r"C:\Users\a\AppData\Roaming\npm\codex.cmd",
            "/opt/Cellar/--force/codex",
        ] {
            assert_eq!(owner_of(path, codex), None, "{path}");
        }
    }

    #[test]
    fn an_install_that_never_ended_is_known_to_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("npm-global.lock");
        let (first, before) = Unfinished::begin(Some(&lock), "codex");
        assert!(!before);
        drop(first);
        let (second, before) = Unfinished::begin(Some(&lock), "codex");
        assert!(before);
        assert!(
            !Unfinished::begin(Some(&lock), "pi").1,
            "each CLI has its own"
        );
        second.ended();
        assert!(!Unfinished::begin(Some(&lock), "codex").1);
        assert!(!Unfinished::begin(None, "codex").1);
    }
}
