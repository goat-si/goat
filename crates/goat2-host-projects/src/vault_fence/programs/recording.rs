//! Writing down what a person trusted, in two steps when the host starts with the setting on.
//!
//! The login shell can start anything and change `PATH`. So the first step comes before it and writes down everything that a
//! setting names by its full path. Every fenced program finds that read-only from then on, the login shell too. The second
//! step comes after it and looks for names on the `PATH` that GOAT's own starts use as well. It repeats what failed in the
//! first one, for example a script whose interpreter is only a name. What the first step wrote down is never replaced, and
//! it does not come back when it was lost meanwhile.
//!
//! When there is a list already, neither step changes it. So a `PATH` that changed can lead a name to no other program.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use goat2_engine_api::path_env;
use goat2_engine_api::vault_fence::{Choice, Chosen, ProgramRefusal, RefusedAccount};

use super::super::tools::Tool;
use super::{INTERPRETERS, Kind, Programs, State};

impl State {
    fn note_sources(&mut self, chosen: &Chosen) {
        let sources = &mut self.recorded.get_or_insert_default().sources;
        let all = [&chosen.programs, &chosen.arguments, &chosen.homes];
        for Choice { path, source } in all.into_iter().flatten() {
            let known = sources.entry(path.clone()).or_default();
            if known.is_empty() {
                known.clone_from(source);
            } else if !known.split(" and ").any(|one| one == source) {
                *known = format!("{known} and {source}");
            }
        }
    }

    fn note_refused(&mut self, refused: &[RefusedAccount]) {
        for one in refused {
            if !self.refused.contains(one) {
                tracing::info!(refusal = %one.refusal, "an account needs the Vault fence to be off");
                self.refused.push(one.clone());
            }
        }
    }
}

impl Programs {
    /// The first step. It writes no file, because a list without the names is not whole.
    pub(in super::super) fn record_settings(&self, chosen: &Chosen) {
        let mut state = self.state();
        state.note_refused(&chosen.refused);
        if state.recorded.is_some() {
            return;
        }
        state.note_sources(chosen);
        let mut done = Vec::new();
        for (kind, path) in self.with_full_path(chosen) {
            let refusal = self.write_down(&mut state, kind.clone(), path.clone());
            if refusal.is_none() {
                done.push((kind, path));
            }
        }
        state.first_step = Some(done);
    }

    /// The second step, or both at once: write down where the programs are on `path` and what the person chose, unless that
    /// was done before.
    pub(in super::super) fn record(&self, path: &OsStr, chosen: Chosen) -> io::Result<()> {
        let mut state = self.state();
        state.note_refused(&chosen.refused);
        state.is_settled = true;
        let first_step = state.first_step.take();
        if state.recorded.is_some() && first_step.is_none() {
            return Ok(());
        }
        state.note_sources(&chosen);
        state.is_saved = false;
        // A script needs its interpreter to be on the list.
        let known = (INTERPRETERS.iter().copied()).chain(Tool::ALL.map(Tool::name));
        let bare = (chosen.programs.iter()).filter_map(|choice| bare_name(&choice.path));
        let mut names: Vec<&str> = Vec::new();
        for name in known
            .chain(chosen.names.iter().map(String::as_str))
            .chain(bare)
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        for name in names {
            let found = path_env::executable_candidates(Path::new(name), Some(path));
            if let Some(found) = found.into_iter().next() {
                self.write_down(&mut state, Kind::Name(name.to_owned()), found);
            }
        }
        let first_step = first_step.unwrap_or_default();
        for entry in self.with_full_path(&chosen) {
            if !first_step.contains(&entry) {
                self.write_down(&mut state, entry.0, entry.1);
            }
        }
        self.save(&mut state)
    }

    /// Whether [Self::record] has nothing left to do for this fence.
    pub(in super::super) fn is_settled(&self) -> bool {
        self.state().is_settled
    }

    /// Everything chosen that needs an entry and no `PATH`.
    fn with_full_path(&self, chosen: &Chosen) -> Vec<(Kind, PathBuf)> {
        let of = |kind: Kind, choices: &[Choice]| -> Vec<_> {
            (choices.iter())
                .filter(|choice| bare_name(&choice.path).is_none())
                // What is closed to agents needs no entry, and a home there may belong to a fenced account later.
                .filter(|choice| kind != Kind::Home || !self.is_closed_to_agents(&choice.path))
                .map(|choice| (kind.clone(), choice.path.clone()))
                .collect()
        };
        let mut all = of(Kind::Program, &chosen.programs);
        all.extend(of(Kind::Argument, &chosen.arguments));
        all.extend(of(Kind::Home, &chosen.homes));
        all
    }

    pub(in super::super) fn account_refusal(&self, account: &str) -> Option<ProgramRefusal> {
        let state = self.state();
        let refused = state
            .refused
            .iter()
            .find(|refused| refused.is_about(account));
        refused.map(|refused| refused.refusal.clone())
    }
}

/// A program that a setting names without a folder. It is looked for on `PATH`, as its start does.
fn bare_name(program: &Path) -> Option<&str> {
    program
        .to_str()
        .filter(|name| program.file_name().is_some_and(|last| last == *name))
}
