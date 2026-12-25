//! Writing down what a person trusted, in two steps when the host starts with the setting on.
//!
//! The login shell can start anything and change `PATH`. So the first step comes before it and writes down everything that a
//! setting names by its full path. Every fenced program finds that read-only from then on, the login shell too. The second
//! step comes after it and looks for names on the `PATH` that GOAT's own starts use as well. It repeats what failed in the
//! first one, for example a script whose interpreter is only a name. What the first step wrote down is never replaced, and
//! it does not come back when it was lost meanwhile.
//!
//! When there is a list already, neither step changes it. So a `PATH` that changed can lead a name to no other program.
//!
//! Later a person changes the settings of an account, from their own device. Then what they chose is written down in the same
//! way, and nothing else is ([Programs::accounts_changed]).

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use goat2_engine_api::path_env;
use goat2_engine_api::vault_fence::{
    AccountChange, Choice, Chosen, ProgramRefusal, RefusedAccount,
};

use super::super::tools::Tool;
use super::{INTERPRETERS, Kind, Look, Programs, SYSTEM_PATH, State, WITH_CREDENTIALS};

impl State {
    fn note_sources(&mut self, chosen: &Chosen) {
        let sources = &mut self.recorded.get_or_insert_default().sources;
        let all = [
            &chosen.programs,
            &chosen.arguments,
            &chosen.homes,
            &chosen.settings,
        ];
        for Choice { path, source, .. } in all.into_iter().flatten() {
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
        self.write_settings(&mut state, &chosen.settings);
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
        self.write_settings(&mut state, &chosen.settings);
        // A script needs its interpreter to be on the list.
        let known = (INTERPRETERS.iter().copied()).chain(Tool::ALL.map(Tool::name));
        // The system's own is taken first and needs no entry (goat2_engine_api::vault_fence::program::for_credential).
        let with_credentials = (WITH_CREDENTIALS.iter().copied()).filter(|name| {
            let of_system =
                path_env::executable_candidates(Path::new(name), Some(SYSTEM_PATH.as_ref()));
            of_system.is_empty()
        });
        let bare = (chosen.programs.iter()).filter_map(|choice| bare_name(&choice.path));
        let mut names: Vec<&str> = Vec::new();
        for name in known
            .chain(with_credentials)
            .chain(chosen.names.iter().map(String::as_str))
            .chain(bare)
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        self.write_names(&mut state, names, path);
        let first_step = first_step.unwrap_or_default();
        for entry in self.with_full_path(&chosen) {
            if !first_step.contains(&entry) {
                self.write_down(&mut state, entry.0, entry.1);
            }
        }
        self.save(&mut state)
    }

    /// Write down where programs that settings name without a folder are on `path`.
    fn write_names<'a>(
        &self,
        state: &mut State,
        names: impl IntoIterator<Item = &'a str>,
        path: &OsStr,
    ) {
        for name in names {
            let found = path_env::executable_candidates(Path::new(name), Some(path));
            if let Some(found) = found.into_iter().next() {
                self.write_down(state, Kind::Name(name.to_owned()), found);
            }
        }
    }

    /// The settings of accounts changed. `now` is what all of them lead to. What a person chose is written down when it does
    /// not count already, by the rules of [Self::record]. A name that was lost stays lost, because other accounts use it too
    /// and an agent could have put the program there.
    ///
    /// Gives the reasons why the changed accounts cannot use something.
    pub(in super::super) fn accounts_changed(
        &self,
        path: &OsStr,
        change: &AccountChange,
        now: Chosen,
    ) -> Vec<ProgramRefusal> {
        let mut state = self.state();
        self.read_fenced_homes(&mut state);
        let look = self.look(&state, path);
        if let Some(chosen) = &change.chosen {
            state.note_sources(chosen);
            state.is_saved = false;
            self.write_settings(&mut state, &chosen.settings);
            let names: Vec<&str> = (chosen.programs.iter())
                .filter_map(|choice| bare_name(&choice.path))
                .filter(|name| state.name(name).is_none() && !state.lost.contains_key(*name))
                .collect();
            self.write_names(&mut state, names, path);
            for (kind, path) in self.with_full_path(chosen) {
                let stands = match self.why_not(&look, &state, &kind, &path) {
                    None => true,
                    // It is on the list, and another account may use it.
                    Some(refusal) => {
                        matches!(refusal.cause(), ProgramRefusal::AgentsRunning { .. })
                    }
                };
                if !stands {
                    self.write_down(&mut state, kind, path);
                }
            }
        }
        self.work_out_refused(&look, &mut state, change, &now);
        self.save_or_warn(&mut state);
        let is_changed = |id: &str| change.accounts.iter().any(|account| account == id);
        let mut reasons: Vec<ProgramRefusal> = (state.refused.iter())
            .filter(|one| one.account.as_deref().is_none_or(is_changed))
            .map(|one| one.refusal.clone())
            .collect();
        for (kind, choice) in choices(&now) {
            if choice.account.as_deref().is_some_and(is_changed)
                && let Some(refusal) = self.why_not(&look, &state, &kind, &choice.path)
                && !reasons.contains(&refusal)
            {
                reasons.push(refusal);
            }
        }
        reasons
    }

    /// Why a choice does not count now, as whoever starts something with it hears it.
    fn why_not(
        &self,
        look: &Look,
        state: &State,
        kind: &Kind,
        path: &Path,
    ) -> Option<ProgramRefusal> {
        let answer = if *kind == Kind::Home {
            (self.home_counts(state, path)).map_err(|refusal| state.name_the_setting(path, refusal))
        } else {
            let is_argument = *kind == Kind::Argument;
            (self.claim_one(look, state, path, is_argument)).map(drop)
        };
        answer.err()
    }

    /// The refusals of the accounts after a change. A new one always counts. An old one goes when its account has other
    /// settings now, or when a person made the change and everything that the account names counts. So nobody gets rid of
    /// one by putting a missing file where a setting looks for it.
    fn work_out_refused(
        &self,
        look: &Look,
        state: &mut State,
        change: &AccountChange,
        now: &Chosen,
    ) {
        let mut refused = now.refused.clone();
        for old in &state.refused {
            let is_over = match &old.account {
                Some(id) if change.accounts.contains(id) => true,
                account => {
                    let is_its = |choice: &Choice| account.is_none() || choice.account == *account;
                    change.chosen.is_some()
                        && (choices(now).filter(|(_, choice)| is_its(choice))).all(
                            |(kind, choice)| {
                                self.why_not(look, state, &kind, &choice.path).is_none()
                            },
                        )
                }
            };
            if !is_over && !refused.contains(old) {
                refused.push(old.clone());
            }
        }
        // For the log.
        state.note_refused(&refused);
        state.refused = refused;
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

/// Everything that was chosen, with what it is.
fn choices(chosen: &Chosen) -> impl Iterator<Item = (Kind, &Choice)> {
    let programs = chosen.programs.iter().map(|one| (Kind::Program, one));
    let arguments = chosen.arguments.iter().map(|one| (Kind::Argument, one));
    let homes = chosen.homes.iter().map(|one| (Kind::Home, one));
    programs.chain(arguments).chain(homes)
}

/// A program that a setting names without a folder. It is looked for on `PATH`, as its start does.
fn bare_name(program: &Path) -> Option<&str> {
    program
        .to_str()
        .filter(|name| program.file_name().is_some_and(|last| last == *name))
}
