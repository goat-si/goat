//! Installs, updates and removals of a provider's program while the Vault fence is on.
//!
//! Nothing runs or starts behind the fence meanwhile. Otherwise an agent could change the program after the installer wrote it,
//! end, and nobody would know. When the program is written, the fence hears where. From then on it counts again: at any place
//! when a person started the install from their own device, else only where it was before.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{ProviderInstallPhase, ProviderInstallState};
use goat2_engine_api::vault_fence::program::unchangeable_path;
use goat2_engine_api::vault_fence::{
    HostFence, InstallHold, ProgramRefusal, begin_install, installed, is_from_own_device,
};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::ProviderRefusal;
use super::auth::install_terminal;
use super::fence_change::told;
use super::install_recipes::{Recipe, installed_files, search_dirs};

const LEFT_RUNNING: &str = "Programs that agents left running could change it meanwhile. Stop them first if there are any.";
const NOT_BY_PERSON: &str = "It is installed. GOAT uses it once you turn the Vault fence off and on again, because the install was not started in GOAT's own window on that computer.";
const UNCHECKED: &str = "It is installed, and GOAT could not check it. Turn the Vault fence off and on again to use it.";

/// Keep agents from starting while GOAT changes the program of `name`. Ok(None) without a fence.
pub(super) async fn hold(
    name: &str,
) -> Result<Option<(Arc<dyn HostFence>, InstallHold)>, ProviderRefusal> {
    begin_install(name)
        .await
        .map_err(ProviderRefusal::NotAllowed)
}

/// The first line of an installer's script. The login shell gives it a `PATH` with folders in which agents work, and it runs without
/// the fence. So it gets only the ones where they cannot put anything, and last the folder of the `npm` that was written down.
/// Empty without a fence.
pub(super) fn path_line() -> String {
    let safe = goat2_engine_api::vault_fence::active()
        .and_then(|fence| Some((fence, unchangeable_path()?)));
    let Some((fence, safe)) = safe else {
        return String::new();
    };
    let mut path = safe.to_string_lossy().into_owned();
    // The first of its name on PATH, as it was found when the fence went on.
    let npm = fence.unfenced_start(Path::new("npm"), &[]);
    if let Ok(Some(start)) = npm {
        let script = start
            .args
            .first()
            .map_or(start.program.clone(), PathBuf::from);
        for file in [&start.program, &script] {
            if let Some(folder) = file.parent().and_then(Path::to_str) {
                path = format!("{path}:{folder}");
            }
        }
    }
    let quoted = path.replace('\'', r"'\''");
    format!("PATH='{quoted}'\nexport PATH\n")
}

/// An install that runs while the fence is on. Dropping it lets agents start again, whatever became of the install.
pub(super) struct FencedInstall {
    fence: Arc<dyn HostFence>,
    hold: InstallHold,
    by_person: bool,
    recipe: Option<&'static Recipe>,
    /// Where the program can be.
    folders: Vec<PathBuf>,
    /// The programs that were there before, so that the ones that the installer wrote can be told from them.
    before: Vec<(PathBuf, Option<Stamp>)>,
}

impl FencedInstall {
    /// Ok(None) without a fence. `prefix` is the npm prefix that a repair goes into.
    pub(super) async fn begin(
        name: &str,
        recipe: Option<&'static Recipe>,
        prefix: Option<&Path>,
    ) -> Result<Option<Self>, ProviderRefusal> {
        let by_person = is_from_own_device();
        let Some((fence, hold)) = hold(name).await? else {
            return Ok(None);
        };
        let mut folders = search_dirs(
            std::env::var_os("PATH").as_deref(),
            goat2_engine_api::home::home_dir().as_deref(),
        );
        folders.extend(prefix.map(|prefix| prefix.join("bin")));
        let mut install = Self {
            fence,
            hold,
            by_person,
            recipe,
            folders,
            before: Vec::new(),
        };
        install.before = install.programs();
        Ok(Some(install))
    }

    fn programs(&self) -> Vec<(PathBuf, Option<Stamp>)> {
        let found = (self.recipe.into_iter())
            .flat_map(|recipe| installed_files(recipe, &self.folders))
            .map(|path| {
                let stamp = Stamp::of(&path);
                (path, stamp)
            });
        found.collect()
    }

    /// The first answer, which the person reads while it runs. GOAT does not know the programs that an agent started and
    /// left behind, and they can still write.
    pub(super) fn warn(mut state: ProviderInstallState) -> ProviderInstallState {
        let first = state.message.take();
        state.message = Some(first.map_or(LEFT_RUNNING.to_owned(), |first| {
            format!("{first} {LEFT_RUNNING}")
        }));
        state
    }

    /// The updates of the installer, passed on. This holds agents back until the installer is done, also when the task that
    /// reads them is gone before.
    pub(super) fn until_done(
        &self,
        mut updates: UnboundedReceiver<ProviderInstallState>,
    ) -> UnboundedReceiver<ProviderInstallState> {
        let (passed_on, out) = unbounded_channel();
        let mut hold = Some(self.hold.clone());
        tokio::spawn(async move {
            while let Some(state) = updates.recv().await {
                if install_terminal(&state.phase) {
                    drop(hold.take());
                }
                // Nobody may be left to read it, and the installer still runs.
                let _ = passed_on.send(state);
            }
        });
        out
    }

    /// The installer is done with `state`. Tells the fence where it wrote the program, and only then agents may start again.
    /// Gives what the person has to know when the program does not count.
    pub(super) async fn finish(self, state: &ProviderInstallState) -> Option<String> {
        if state.phase != ProviderInstallPhase::Succeeded {
            return None;
        }
        let own_path = state.executable_path.clone().flatten();
        // The setting can have gone off and on meanwhile. That fence made its own list.
        if !installed().is_some_and(|now| Arc::ptr_eq(&now, &self.fence)) {
            return None;
        }
        // It reads the program and its libraries. A panic drops the hold as well.
        let recorded = tokio::task::spawn_blocking(move || self.record(own_path.as_deref()));
        recorded.await.unwrap_or_else(|error| {
            tracing::warn!(%error, "an installed program was not handed to the Vault fence");
            Some(UNCHECKED.to_owned())
        })
    }

    fn record(&self, own_path: Option<&str>) -> Option<String> {
        let written: Vec<PathBuf> = match self.recipe {
            Some(_) => (self.programs().into_iter())
                .filter(|(path, stamp)| {
                    let old = self.before.iter().find(|(before, _)| before == path);
                    old.is_none_or(|(_, old)| old != stamp)
                })
                .map(|(path, _)| path)
                .collect(),
            // The driver has an installer of its own and says where it wrote.
            None => own_path.map(PathBuf::from).into_iter().collect(),
        };
        let mut refusals: Vec<ProgramRefusal> = Vec::new();
        let mut done: Vec<&str> = Vec::new();
        for path in &written {
            // The first one on PATH is the one that GOAT starts.
            let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            if done.contains(&name) {
                continue;
            }
            done.push(name);
            let answer = if self.by_person {
                self.fence.program_installed(name, path)
            } else {
                self.fence.program_updated(name, path)
            };
            refusals.extend(answer.err());
        }
        if done.len() > refusals.len() {
            // Other names of the same program do not matter then.
            return None;
        }
        if let (true, Some(recipe)) = (done.is_empty(), self.recipe) {
            // The installer changed nothing that GOAT can see. What is there counts when it did before.
            let asked = self.fence.unfenced_start(Path::new(recipe.binary), &[]);
            refusals.extend(asked.err());
        }
        let is_unknown = |refusal: &ProgramRefusal| {
            matches!(refusal.cause(), ProgramRefusal::NotRecorded { .. })
        };
        if !self.by_person && !refusals.is_empty() && refusals.iter().all(is_unknown) {
            return Some(NOT_BY_PERSON.to_owned());
        }
        told(&refusals).map(|reasons| format!("It is installed. {reasons}"))
    }
}

/// Which file a program is: the link and what it leads to. npm gives every file the same time of its last change, so on Unix
/// the time at which the entry changed counts.
#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    real: PathBuf,
    entry: Made,
    target: Made,
}

#[cfg(unix)]
type Made = (u64, u64, i64, i64);
#[cfg(not(unix))]
type Made = (u64, Option<std::time::SystemTime>);

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        Some(Self {
            real: std::fs::canonicalize(path).ok()?,
            entry: made(&path.symlink_metadata().ok()?),
            target: made(&path.metadata().ok()?),
        })
    }
}

#[cfg(unix)]
fn made(meta: &std::fs::Metadata) -> Made {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
}

#[cfg(not(unix))]
fn made(meta: &std::fs::Metadata) -> Made {
    (meta.len(), meta.modified().ok())
}

#[cfg(all(test, unix))]
#[path = "fence_install_tests.rs"]
mod tests;
