//! The homes of accounts: which ones a session without the fence may use, and which ones agents could write to.
//!
//! A program reads its settings from its home, and those can name other programs. So a home counts for a session without the
//! fence when no agent could write to it since a person chose it. One in GOAT's data folder is hidden from agents, except
//! while their own account uses it. Before that happens, GOAT writes it down for good.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::{FenceStartError, ProgramRefusal};

use super::list;
use super::policy;
use super::programs::{
    MOVED, Needed, Parts, Programs, State, cannot_protect, check_kept, own_path, unusable,
};
use super::reach::{Fixed, is_in, look_up, resolved};
use super::records::data_folders;

/// Homes in the data folder that were written down. A policy opens no other ones, and only [Programs::note_homes] makes this.
#[derive(Debug, Default)]
pub(super) struct NotedHomes(Vec<PathBuf>);

impl NotedHomes {
    pub(super) fn paths(&self) -> &[PathBuf] {
        &self.0
    }

    /// Only those that are folders.
    pub(super) fn folders(self) -> Self {
        Self(self.0.into_iter().filter(|home| home.is_dir()).collect())
    }
}

impl Programs {
    /// Write down those of `homes` that lie in the data folder, because the fenced start that asks may write to them. An
    /// error means that nothing may start.
    pub(super) fn note_homes<'a>(
        &self,
        homes: impl IntoIterator<Item = &'a Path>,
    ) -> Result<NotedHomes, FenceStartError> {
        let folders = data_folders(&self.data_dir, self.env.home.as_deref());
        let homes: Vec<PathBuf> = (homes.into_iter())
            .filter(|home| folders.iter().any(|folder| home.starts_with(folder)))
            .map(Path::to_path_buf)
            .collect();
        if homes.is_empty() {
            return Ok(NotedHomes::default());
        }
        if let Some(home) = homes.iter().find(|home| !home.starts_with(&self.data_dir)) {
            // That GOAT has a list of its own and would not know.
            return Err(FenceStartError::refused(
                "home_of_another_goat",
                format!("{home:?} is in the data folder of another GOAT"),
            ));
        }
        let names: BTreeSet<PathBuf> = (homes.iter())
            .flat_map(|home| [home.clone(), resolved(home)])
            .collect();
        let noted = list::note(&self.data_dir, &names).map_err(|error| {
            FenceStartError::refused(
                "homes_not_saved",
                format!("the list of homes that agents can write to was not saved: {error}"),
            )
        })?;
        let mut state = self.state();
        state.fenced_homes = list::together(noted, &state.fenced_homes);
        drop(state);
        Ok(NotedHomes(homes))
    }

    /// Whether an account's sessions can run without the fence with this home, a folder or a file.
    pub(super) fn claim_home(&self, home: &Path) -> Result<(), ProgramRefusal> {
        let mut state = self.state();
        self.read_fenced_homes(&mut state);
        self.home_counts(&state, home)
            .map_err(|refusal| state.name_the_setting(home, refusal))
    }

    pub(super) fn home_counts(&self, state: &State, home: &Path) -> Result<(), ProgramRefusal> {
        self.check_unwritten(state, home)?;
        if self.is_closed_to_agents(home) {
            return Ok(());
        }
        let recorded = (state.recorded.as_ref()).and_then(|all| all.homes.get(home));
        let Some(covers) = recorded else {
            if let Some(refusal) = state.why_exposed(home) {
                return Err(refusal);
            }
            if is_in(&resolved(home), &resolved(&self.data_dir)) {
                self.check_home(state, home)?;
            }
            return Err(ProgramRefusal::NotRecorded {
                name: home.display().to_string(),
            });
        };
        let keep = [home.to_path_buf()];
        self.check_home(state, home)?;
        if !state.is_covered([covers], &Parts::of(&keep)) {
            return Err(cannot_protect(home, MOVED));
        }
        if self.running.let_change(&keep) {
            return Err(ProgramRefusal::AgentsRunning {
                program: home.to_path_buf(),
            });
        }
        Ok(())
    }

    /// Whether no policy lets an agent change this home, so that nobody has to write it down. It need not be there yet.
    pub(super) fn is_closed_to_agents(&self, home: &Path) -> bool {
        let open = policy::written_by_agents(&self.data_dir);
        let holds_one = |home: &Path| open.iter().any(|open| is_in(&resolved(open), home));
        !Fixed::new(&[], std::slice::from_ref(&self.data_dir), &open).lets_make(home)
            && !holds_one(&resolved(home))
    }

    /// Whether a policy can keep this home unchanged.
    pub(super) fn check_home(&self, state: &State, home: &Path) -> Result<(), ProgramRefusal> {
        self.check_home_beside(state, home, &self.needed_folders(&own_path()))
    }

    /// [Self::check_home] for a caller that asks about several.
    pub(super) fn check_home_beside(
        &self,
        state: &State,
        home: &Path,
        needed: &Needed,
    ) -> Result<(), ProgramRefusal> {
        self.check_unwritten(state, home)?;
        let real = look_up(home).map_err(|error| unusable(home, &error))?.real;
        if !real.is_dir() && !real.is_file() {
            return Err(cannot_protect(home, "it is neither a folder nor a file"));
        }
        let folders = data_folders(&self.data_dir, self.env.home.as_deref());
        if (folders.iter().skip(1)).any(|folder| is_in(&real, &resolved(folder))) {
            return Err(cannot_protect(
                home,
                "it is in the data folder of another GOAT, whose agents may write to it",
            ));
        }
        let open = policy::written_by_agents(&self.data_dir);
        if open.iter().any(|open| is_in(&real, &resolved(open))) {
            return Err(cannot_protect(
                home,
                "it is in a folder that agents work in",
            ));
        }
        needed.may_keep(home, &real)?;
        check_kept(home, &[home.to_path_buf()])
    }

    /// Refuse a home that a fenced agent could write to, one in such a home and one around it, under every name.
    fn check_unwritten(&self, state: &State, home: &Path) -> Result<(), ProgramRefusal> {
        let real = resolved(home);
        let touches = |noted: &PathBuf| {
            [noted.clone(), resolved(noted)]
                .iter()
                .any(|noted| is_in(home, noted) || is_in(&real, noted) || is_in(noted, &real))
        };
        if state.opened(&self.data_dir).iter().any(touches) {
            return Err(ProgramRefusal::WrittenByAgents {
                home: home.to_path_buf(),
            });
        }
        Ok(())
    }
}
