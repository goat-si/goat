//! Single settings of homes in which fenced sessions work, such as the `config.toml` of a Codex home.
//!
//! A session of the same account in another access mode runs without the fence and reads them, and they can name programs. So
//! every policy keeps them unchanged from the moment they were written down, also where the home itself is open. One that is not
//! there yet is written down as well, and then no fenced program can make it (on macOS).

use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::{Choice, ProgramRefusal};

use super::super::reach::{look_up, resolved};
use super::{Parts, Programs, State};

/// `path` if it is there, and else its name.
fn parts_of(path: &Path) -> Parts {
    if look_up(path).is_ok() {
        return Parts::of(&[path.to_path_buf()]);
    }
    Parts {
        absent: vec![path.to_path_buf()],
        ..Parts::default()
    }
}

/// What a running program must not be able to change. Linux cannot keep a name free, so there only what exists counts.
fn to_keep(parts: &Parts) -> Vec<PathBuf> {
    if cfg!(target_os = "linux") {
        parts.keep.clone()
    } else {
        parts.all()
    }
}

impl Programs {
    /// Write down those that are new. One that something running could change is left out, and a start that needs it is refused.
    pub(super) fn write_settings(&self, state: &mut State, settings: &[Choice]) {
        for choice in settings {
            let known = state.recorded.get_or_insert_default();
            if known.settings.contains_key(&choice.path) || choice.path.to_str().is_none() {
                continue;
            }
            let parts = parts_of(&choice.path);
            if self.running.could_change_new(&to_keep(&parts)) {
                tracing::warn!(
                    "a settings file was not written down, because something running could change it"
                );
                continue;
            }
            // Without its name kept free, one that appears later can be from an agent, so then it covers nothing.
            let covered = Parts {
                absent: (parts.absent.iter())
                    .filter(|_| !cfg!(target_os = "linux"))
                    .cloned()
                    .collect(),
                ..parts
            };
            known.settings.insert(choice.path.clone(), covered.covers());
            state.is_saved = false;
        }
    }

    /// All of them, for a policy.
    pub(in super::super) fn account_settings(&self) -> Vec<PathBuf> {
        let state = self.state();
        let all = state.recorded.as_ref().map(|all| all.settings.keys());
        all.into_iter().flatten().cloned().collect()
    }

    /// Whether a session without the fence can read `settings`: no agent could change them since they were written down.
    pub(in super::super) fn claim_settings(
        &self,
        settings: &[PathBuf],
    ) -> Result<(), ProgramRefusal> {
        let state = self.state();
        for path in settings {
            let parts = parts_of(path);
            let covers = state
                .recorded
                .as_ref()
                .and_then(|all| all.settings.get(path));
            let refused = |refusal| Err(state.name_the_setting(path, refusal));
            let Some(covers) = covers else {
                return refused(ProgramRefusal::NotRecorded {
                    name: path.display().to_string(),
                });
            };
            // Nothing is read where nothing is. What appears there on Linux is refused by the covers.
            let is_free = cfg!(target_os = "linux") && path.symlink_metadata().is_err();
            let is_moved = (parts.all().iter().filter(|_| !is_free))
                .map(|path| look_up(path).map_or_else(|_| resolved(path), |found| found.real))
                .any(|real| !covers.iter().any(|at| real.starts_with(at)));
            if is_moved {
                return refused(super::cannot_protect(path, super::MOVED));
            }
            // In a home in the data folder, files that accounts share can have two names. A person's own home gets no exception.
            let is_in_open_home = (state.opened(&self.data_dir).iter())
                .any(|home| path.starts_with(home) || resolved(path).starts_with(resolved(home)));
            if !is_in_open_home
                && !parts.keep.is_empty()
                && let Err(refusal) = super::check_kept(path, std::slice::from_ref(path))
            {
                return refused(refusal);
            }
            if self.running.let_change(&to_keep(&parts)) {
                return refused(ProgramRefusal::AgentsRunning {
                    program: path.clone(),
                });
            }
        }
        Ok(())
    }
}
