//! The programs GOAT starts without the fence although agents run behind it: those of providers whose sign-in is in the
//! system's store, or that GOAT cannot fence yet, and `aws` and `op`, which need the person's sign-in ([super::tools]).
//!
//! Such a program must be the one a person installed. So when the fence is turned on, GOAT writes down where the
//! providers' programs are, and every fenced agent finds those read-only. From then on a name stands for the program that
//! was written down, and one that somebody put earlier on `PATH` is not used. The list lies in the data folder, which the
//! fence hides, and is kept until the setting goes off. A program that is not on it is used only from a folder that this
//! user cannot change, or that is closed to every agent, also when it is given by its full path. The same goes for
//! arguments that name a script, and for the homes of accounts whose sessions run without the fence.
//!
//! Something is written down only when nothing that runs behind the fence could change it at that moment. It counts for as
//! long as its parts lie where they lay then, because later policies protect them there. What does not count is written
//! down again when GOAT or a person installs it again, or when a person turns the setting off and on. GOAT compares no
//! contents: when it learns that an installer is done, an agent could have been there already.
//!
//! What a program loads is protected with it: the libraries that it names, all packages of an installation of Homebrew
//! ([super::keeper]), and the package folder of a script. No file in that folder may have a second name outside it.
//!
//! Limits: libraries that a program loads by a name in its code, modules that a script finds outside its package folder,
//! version managers that are not in [CHOOSERS], and processes that an agent left running before something was written down.
//! [Running] does not know those.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_engine_api::path_env;
use goat2_engine_api::vault_fence::{ProgramRefusal, UnfencedStart};

use super::keeper::{Keeper, check_work};
use super::libraries::Binaries;
use super::list::{self, Covers, FencedHomes, List, Named, Recorded};
use super::policy;
use super::reach::{Fixed, look_up, resolved};
use super::records::HostEnv;
use super::running::Running;
use super::tools::Tool;

/// The providers' programs, those that GOAT reads a person's secrets with, and the interpreters they are written for.
const NAMES: &[&str] = &[
    "agy",
    "aws",
    "claude",
    "codex",
    "cursor-agent",
    "fx",
    "gemini",
    "grok",
    "opencode",
    "omo",
    "op",
    "pi",
];
const INTERPRETERS: &[&str] = &["bun", "deno", "node", "python3"];
/// Programs of version managers. Each starts another program, which its own settings name.
const CHOOSERS: &[&str] = &[
    "mise",
    "rtx",
    "volta-shim",
    "volta",
    "asdf",
    "proto-shim",
    "proto",
    "vp",
];
/// Folders of the system, for a `PATH` on which no other folder is left.
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// Longest first line of a script that is read.
const MAX_FIRST_LINE: u64 = 512;

/// Why something does not count, for [ProgramRefusal::CannotProtect].
const WHILE_RUNNING: &str = "agent sessions or scripts that were still running could change it";
pub(super) const MOVED: &str = "it leads to files now that agents could change before";

/// A program, and what must stay unchanged so that it stays that program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Inspected {
    pub(super) start: UnfencedStart,
    pub(super) parts: Parts,
}

/// What has to stay as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Parts {
    /// Files, links and folders for a policy.
    pub(super) keep: Vec<PathBuf>,
    /// Settings that do not exist. Every policy refuses to make them, so what is there later is the person's.
    pub(super) absent: Vec<PathBuf>,
    /// Folders and files of the installation in which every file is looked at before the program counts.
    pub(super) closely: Vec<PathBuf>,
    /// The folders of Homebrew among [Self::keep], resolved.
    pub(super) homebrew: Vec<PathBuf>,
    /// The program that the system starts: this one or its interpreter.
    pub(super) runs: Option<PathBuf>,
    /// It is a script that can start the programs beside it, as packages of npm do. Python has others beside it that `aws`
    /// does not start.
    pub(super) starts_programs: bool,
}

impl Parts {
    pub(super) fn of(keep: &[PathBuf]) -> Self {
        Self {
            keep: keep.to_vec(),
            ..Self::default()
        }
    }

    pub(super) fn all(&self) -> Vec<PathBuf> {
        self.keep.iter().chain(&self.absent).cloned().collect()
    }

    /// Where each of them really is, or would be.
    fn covers(&self) -> Covers {
        let existing = self.keep.iter().filter_map(|part| look_up(part).ok());
        (existing.map(|lookup| lookup.real))
            .chain(self.absent.iter().map(|name| resolved(name)))
            .collect()
    }
}

pub(super) struct Programs {
    pub(super) data_dir: PathBuf,
    pub(super) env: HostEnv,
    pub(super) running: Arc<Running>,
    state: Mutex<State>,
}

/// A path from the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub path: PathBuf,
    /// The setting it comes from, in words for a person, for example “the program path of the account Work”.
    pub source: String,
}

/// What a person chose in the settings, by full path.
#[derive(Debug, Clone, Default)]
pub struct Chosen {
    pub programs: Vec<Choice>,
    /// Arguments of those programs that name a script or another program.
    pub arguments: Vec<Choice>,
    /// The homes of accounts whose sessions run without the fence, and files with settings beside them.
    pub homes: Vec<Choice>,
}

/// What an entry of the list is. It decides what has to stay unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kind {
    Name(String),
    Program,
    Argument,
    Home,
}

#[derive(Default)]
pub(super) struct State {
    /// None while nothing was written down.
    pub(super) recorded: Option<Recorded>,
    /// The homes in the data folder that some fenced agent could write to.
    pub(super) fenced_homes: FencedHomes,
    /// False while the file is behind. Then nothing starts behind the fence.
    is_saved: bool,
    /// Names whose program went away or could not be protected while agents could change it.
    lost: BTreeMap<String, PathBuf>,
    /// What could not be protected, and why, for the message.
    exposed: BTreeMap<PathBuf, &'static str>,
    /// What programs and libraries name. It counts only until the list changes.
    pub(super) binaries: Binaries,
}

impl State {
    fn name(&self, name: &str) -> Option<&PathBuf> {
        Some(&self.recorded.as_ref()?.names.get(name)?.path)
    }

    /// Everything on the list. The interpreters come first, because a script needs its own to be protected.
    fn entries(&self) -> Vec<(Kind, PathBuf)> {
        let Some(all) = &self.recorded else {
            return Vec::new();
        };
        let named = |of_interpreters: bool| {
            (all.names.iter())
                .filter(move |(name, _)| INTERPRETERS.contains(&name.as_str()) == of_interpreters)
                .map(|(name, named)| (Kind::Name(name.clone()), named.path.clone()))
        };
        let of = |kind: Kind, paths: &BTreeMap<PathBuf, Covers>| -> Vec<_> {
            paths
                .keys()
                .map(|path| (kind.clone(), path.clone()))
                .collect()
        };
        (named(true).chain(named(false)))
            .chain(of(Kind::Program, &all.programs))
            .chain(of(Kind::Argument, &all.arguments))
            .chain(of(Kind::Home, &all.homes))
            .collect()
    }

    /// Under which names a program or an argument was written down.
    pub(super) fn covers_of(&self, path: &Path) -> Vec<&Covers> {
        let Some(all) = &self.recorded else {
            return Vec::new();
        };
        let names = all.names.values().filter(|named| named.path == path);
        (names.map(|named| &named.covers))
            .chain(all.programs.get(path))
            .chain(all.arguments.get(path))
            .collect()
    }

    /// Whether all of `parts` lies where every policy protected it since it was written down. An interpreter has an entry
    /// of its own, so that a script stays when its interpreter is installed again.
    pub(super) fn is_covered<'a>(
        &'a self,
        covers: impl IntoIterator<Item = &'a Covers>,
        parts: &Parts,
    ) -> bool {
        let of_others = parts.keep.iter().flat_map(|path| self.covers_of(path));
        let covers: Vec<&Covers> = covers.into_iter().chain(of_others).collect();
        let is_in =
            |real: &Path| (covers.iter()).any(|all| all.iter().any(|at| real.starts_with(at)));
        (parts.keep.iter()).all(|path| look_up(path).is_ok_and(|found| is_in(&found.real)))
            && (parts.absent.iter()).all(|path| is_in(&resolved(path)))
    }

    /// Homes in the data folder that some agent could write to. All of the folder when nobody knows which.
    pub(super) fn opened(&self, data_dir: &Path) -> Vec<PathBuf> {
        match &self.fenced_homes {
            Some(homes) => homes.iter().cloned().collect(),
            None => vec![data_dir.to_path_buf()],
        }
    }

    pub(super) fn why_exposed(&self, path: &Path) -> Option<ProgramRefusal> {
        Some(cannot_protect(path, self.exposed.get(path)?))
    }

    pub(super) fn name_the_setting(&self, path: &Path, refusal: ProgramRefusal) -> ProgramRefusal {
        let setting = (self.recorded.as_ref()).and_then(|all| all.sources.get(path));
        match setting {
            Some(setting) => ProgramRefusal::FromSetting {
                setting: setting.clone(),
                refusal: Box::new(refusal),
            },
            None => refusal,
        }
    }

    fn insert(&mut self, kind: Kind, path: PathBuf, covers: Covers) {
        self.exposed.remove(&path);
        self.binaries.forget();
        self.is_saved = false;
        let all = self.recorded.get_or_insert_default();
        match kind {
            Kind::Name(name) => {
                self.lost.remove(&name);
                all.names.insert(name, Named { path, covers });
            }
            Kind::Program => drop(all.programs.insert(path, covers)),
            Kind::Argument => drop(all.arguments.insert(path, covers)),
            Kind::Home => drop(all.homes.insert(path, covers)),
        }
    }

    /// It no longer counts. What only went away gets no reason, so that the message says what a person can do.
    fn lose(&mut self, kind: Kind, path: PathBuf, refusal: &ProgramRefusal) {
        self.binaries.forget();
        if let Some(all) = &mut self.recorded {
            self.is_saved = false;
            match &kind {
                Kind::Name(name) => drop(all.names.remove(name)),
                Kind::Program => drop(all.programs.remove(&path)),
                Kind::Argument => drop(all.arguments.remove(&path)),
                Kind::Home => drop(all.homes.remove(&path)),
            }
        }
        if let Kind::Name(name) = kind {
            self.lost.insert(name, path.clone());
        }
        if look_up(&path).is_ok() {
            self.exposed.insert(path, why_exposed(refusal));
        }
    }
}

impl Programs {
    /// A list that cannot be used counts as empty and stays as it is. Making a new one could write down a program that an
    /// agent put there.
    pub(super) fn load(data_dir: &Path, env: &HostEnv, running: Arc<Running>) -> Self {
        let list = list::read(data_dir).unwrap_or_else(|error| {
            tracing::warn!(%error, "the list of the providers' programs cannot be read");
            Some(List::unusable())
        });
        let (recorded, fenced_homes) = match list {
            Some(list) => (list.recorded, list.fenced_homes),
            None => (None, Some(BTreeSet::new())),
        };
        Self {
            data_dir: data_dir.to_path_buf(),
            env: env.clone(),
            running,
            state: Mutex::new(State {
                recorded,
                fenced_homes,
                is_saved: true,
                ..State::default()
            }),
        }
    }

    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Bring the file in step with what counts now, if it is not.
    fn save(&self, state: &mut State) -> io::Result<()> {
        if let (false, Some(recorded)) = (state.is_saved, &state.recorded) {
            list::save(&self.data_dir, recorded, &state.fenced_homes)?;
            state.is_saved = true;
        }
        Ok(())
    }

    fn save_or_warn(&self, state: &mut State) {
        if let Err(error) = self.save(state) {
            tracing::warn!(%error, "the list of the providers' programs was not saved");
        }
    }

    /// The fence before this one can still write down a home.
    pub(super) fn read_fenced_homes(&self, state: &mut State) {
        state.fenced_homes = match list::read(&self.data_dir) {
            Ok(Some(list)) => list::together(list.fenced_homes, &state.fenced_homes),
            Ok(None) => return,
            Err(_) => None,
        };
    }

    /// The homes that agents could write to, for questions about files.
    pub(super) fn opened(&self) -> Vec<PathBuf> {
        let mut state = self.state();
        self.read_fenced_homes(&mut state);
        state.opened(&self.data_dir)
    }

    /// Write down where the programs are on `path` and what the person chose, unless that was done before.
    pub(super) fn record(&self, path: &OsStr, chosen: Chosen) -> io::Result<()> {
        let mut state = self.state();
        if state.recorded.is_some() {
            return Ok(());
        }
        let mut sources: BTreeMap<PathBuf, String> = BTreeMap::new();
        let all = [&chosen.programs, &chosen.arguments, &chosen.homes];
        for choice in all.into_iter().flatten() {
            (sources.entry(choice.path.clone()))
                .and_modify(|known| {
                    if *known != choice.source {
                        *known = format!("{known} and {}", choice.source);
                    }
                })
                .or_insert_with(|| choice.source.clone());
        }
        state.recorded = Some(Recorded {
            sources,
            ..Recorded::default()
        });
        state.is_saved = false;
        for name in INTERPRETERS.iter().chain(NAMES) {
            let found = path_env::executable_candidates(Path::new(name), Some(path));
            if let Some(found) = found.into_iter().next() {
                self.write_down(&mut state, Kind::Name((*name).to_owned()), found);
            }
        }
        for (kind, choices) in [
            (Kind::Program, chosen.programs),
            (Kind::Argument, chosen.arguments),
            (Kind::Home, chosen.homes),
        ] {
            for choice in choices {
                // What is closed to agents needs no entry, and a home there may belong to a fenced account later.
                if kind != Kind::Home || !self.is_closed_to_agents(&choice.path) {
                    self.write_down(&mut state, kind.clone(), choice.path);
                }
            }
        }
        self.save(&mut state)
    }

    /// Put something on the list as it is now, or say why it does not count.
    fn write_down(&self, state: &mut State, kind: Kind, path: PathBuf) -> Option<ProgramRefusal> {
        let refusal = match self.parts(&self.look(state, &own_path()), state, &kind, &path) {
            // The file is JSON.
            Ok(_) if path.to_str().is_none() => cannot_protect(&path, "its path is not text"),
            Ok(parts) if self.running.could_change_new(&parts.all()) => {
                cannot_protect(&path, WHILE_RUNNING)
            }
            Ok(parts) => match self.look_closer(state, &path, &parts) {
                Ok(()) => {
                    state.insert(kind, path, parts.covers());
                    return None;
                }
                Err(refusal) => refusal,
            },
            Err(refusal) => refusal,
        };
        state.lose(kind, path, &refusal);
        Some(refusal)
    }

    /// Forget what a person trusted, because the setting of this host is off.
    pub(super) fn forget(data_dir: &Path) {
        if let Err(error) = list::forget(data_dir) {
            tracing::warn!(%error, "the list of the providers' programs was not removed");
        }
    }

    /// Everything a policy has to keep unchanged now. What cannot be protected is left out, and [Self::claim] refuses it.
    pub(super) fn keep(&self) -> Vec<PathBuf> {
        self.keep_in(&self.state())
    }

    fn keep_in(&self, state: &State) -> Vec<PathBuf> {
        let look = self.look(state, &own_path());
        let entries = state.entries().into_iter();
        let mut out: Vec<PathBuf> = entries
            .filter_map(|(kind, path)| self.covered_parts(&look, state, &kind, &path).ok())
            .flat_map(|parts| parts.keep)
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Before something starts behind the fence: what is not there, or cannot be protected, can be an agent's from now on.
    /// So it no longer counts, also not after this host starts again. Gives what the policy has to keep unchanged. On an
    /// error nothing may start.
    ///
    /// What starts will work in the folders `work`, so those stay open. A program for which one would have to be read-only
    /// no longer counts.
    pub(super) fn let_go_of_unprotected(&self, work: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
        let work: Vec<PathBuf> = work.iter().map(|folder| resolved(folder)).collect();
        let mut state = self.state();
        let look = self.look(&state, &own_path());
        let mut keep = BTreeSet::new();
        let mut is_lost = false;
        for (kind, path) in state.entries() {
            let parts = (self.covered_parts(&look, &state, &kind, &path))
                .and_then(|parts| check_work(&path, &parts, &work).map(|()| parts));
            match parts {
                Ok(parts) => keep.extend(parts.keep),
                Err(refusal) => {
                    is_lost = true;
                    state.lose(kind, path, &refusal);
                }
            }
        }
        self.save(&mut state)?;
        // Others can depend on what was lost.
        Ok(if is_lost {
            self.keep_in(&state)
        } else {
            keep.into_iter().collect()
        })
    }

    fn covered_parts(
        &self,
        look: &Look,
        state: &State,
        kind: &Kind,
        path: &Path,
    ) -> Result<Parts, ProgramRefusal> {
        let parts = self.parts(look, state, kind, path)?;
        let is_covered = match (kind, &state.recorded) {
            (Kind::Home, Some(all)) => state.is_covered(all.homes.get(path), &parts),
            _ => state.is_covered(state.covers_of(path), &parts),
        };
        if is_covered {
            Ok(parts)
        } else {
            Err(cannot_protect(path, MOVED))
        }
    }

    /// What has to stay unchanged for an entry. An interpreter is kept from the start, because a script that is claimed
    /// later starts with it.
    pub(super) fn parts(
        &self,
        look: &Look,
        state: &State,
        kind: &Kind,
        path: &Path,
    ) -> Result<Parts, ProgramRefusal> {
        if let Some(tool) = tool_of(state, kind, path) {
            let found = self.inspect_tool(look, state, tool, path)?;
            return Ok(found.parts);
        }
        match kind {
            Kind::Home => {
                self.check_home(state, path)?;
                return Ok(Parts::of(&[path.to_path_buf()]));
            }
            Kind::Name(name) if INTERPRETERS.contains(&name.as_str()) => {}
            _ => {
                let is_argument = *kind == Kind::Argument;
                return Ok(self.inspect(look, state, path, is_argument)?.parts);
            }
        }
        let real = real_file(path)?;
        if first_line(path, &real)?.is_some() {
            return Err(cannot_protect(
                path,
                "it is a script that chooses another program",
            ));
        }
        let mut keeper = Keeper::new(path, look, &state.binaries);
        keeper.keep(path);
        keeper.keep_libraries(path)?;
        keeper.done()
    }

    /// Look at everything that the parts of one question share. `path` is the `PATH` it is about.
    pub(super) fn look(&self, state: &State, path: &OsStr) -> Look {
        Look {
            closed: self.closed(state).for_one_question(),
            needed: self.needed_folders(path),
            path: path.to_os_string(),
        }
    }

    /// What no policy ever lets an agent change: the system, and the data folder without the folders that some policy opens.
    fn closed(&self, state: &State) -> Fixed {
        let mut open = policy::open_folders(&self.data_dir);
        open.extend(state.opened(&self.data_dir));
        Fixed::new(&[], std::slice::from_ref(&self.data_dir), &open)
    }

    /// GOAT itself just wrote the program `name` at `written`. It counts again when it was recorded there before. At
    /// another place, what is at the old one can still be an agent's.
    pub(super) fn updated(&self, name: &str, written: &Path) -> Result<(), ProgramRefusal> {
        let mut state = self.state();
        let is_there = |path: Option<&PathBuf>| path.is_some_and(|path| path == written);
        if !is_there(state.name(name)) && !is_there(state.lost.get(name)) {
            return Ok(());
        }
        self.written(&mut state, name, written)
    }

    /// A person installed the program `name`, and it is at `written`.
    pub(super) fn installed(&self, name: &str, written: &Path) -> Result<(), ProgramRefusal> {
        if !policy::folder_name(name) {
            return Err(ProgramRefusal::Unusable {
                program: name.into(),
                reason: "it is not the name of a program".into(),
            });
        }
        self.written(&mut self.state(), name, written)
    }

    fn written(&self, state: &mut State, name: &str, path: &Path) -> Result<(), ProgramRefusal> {
        let kind = Kind::Name(name.to_owned());
        let refusal = self.write_down(state, kind, path.to_path_buf());
        self.save_or_warn(state);
        refusal.map_or(Ok(()), Err)
    }

    /// Find `program`, a name or a full path, and those of its arguments that name a script or program. What agents could
    /// have changed before this is refused.
    pub(super) fn claim(
        &self,
        program: &Path,
        arguments: &[PathBuf],
        path: &OsStr,
    ) -> Result<Inspected, ProgramRefusal> {
        let mut state = self.state();
        self.read_fenced_homes(&mut state);
        let look = self.look(&state, path);
        let mut found = self.claim_one(&look, &state, program, false)?;
        for argument in arguments {
            let claimed = self.claim_one(&look, &state, argument, true)?;
            found.parts.keep.extend(claimed.parts.keep);
            found.parts.absent.extend(claimed.parts.absent);
        }
        Ok(found)
    }

    fn claim_one(
        &self,
        look: &Look,
        state: &State,
        program: &Path,
        is_argument: bool,
    ) -> Result<Inspected, ProgramRefusal> {
        let claim = || {
            if is_argument && !program.is_absolute() {
                return Err(unusable(
                    program,
                    &io::Error::other("it is not a full path"),
                ));
            }
            let found = self.locate(look, state, program)?;
            let inspected = match tool_of(state, &Kind::Program, &found) {
                Some(tool) => self.inspect_tool(look, state, tool, &found)?,
                None => self.inspect(look, state, &found, is_argument)?,
            };
            if !state.is_covered(state.covers_of(&found), &inspected.parts) {
                return Err(cannot_protect(&found, MOVED));
            }
            self.look_closer(state, &found, &inspected.parts)?;
            Ok(inspected)
        };
        claim().map_err(|refusal| state.name_the_setting(program, refusal))
    }

    fn inspect(
        &self,
        look: &Look,
        state: &State,
        program: &Path,
        is_argument: bool,
    ) -> Result<Inspected, ProgramRefusal> {
        let real = real_file(program)?;
        let mut keeper = Keeper::new(program, look, &state.binaries);
        keeper.keep_homebrew(&real)?;
        keeper.keep(program);
        if let Some(versions) = versions_folder(&real) {
            look.needed.may_keep(program, versions)?;
            keeper.keep(versions);
        }
        let mut start = UnfencedStart {
            program: program.to_path_buf(),
            args: Vec::new(),
        };
        let line = first_line(program, &real)?;
        // An interpreter can be given a script that does not say so itself.
        if line.is_some() || (is_argument && is_text(program, &real)?) {
            keeper.keep_folder(self.package_folder(&real))?;
            keeper.parts.starts_programs = true;
        } else {
            keeper.keep_libraries(program)?;
        }
        if let Some(line) = line {
            let (interpreter, args) = self.interpreter(look, state, program, &line)?;
            keeper.keep(&interpreter);
            keeper.keep_libraries(&interpreter)?;
            start = UnfencedStart {
                program: interpreter,
                args,
            };
            start.args.push(program.into());
        }
        let parts = keeper.done()?;
        Ok(Inspected { start, parts })
    }

    /// The outermost `node_modules` around a script, because its interpreter looks for modules in all of them. Otherwise the
    /// nearest folder with a `package.json`, or the script's own folder.
    fn package_folder<'a>(&self, real: &'a Path) -> &'a Path {
        let holds_home = |dir: &Path| {
            self.env
                .home
                .as_ref()
                .is_some_and(|home| home.starts_with(dir))
        };
        let above = || real.ancestors().skip(1).take_while(|dir| !holds_home(dir));
        let is_modules = |dir: &&Path| dir.file_name().is_some_and(|name| name == "node_modules");
        (above().filter(is_modules).last())
            .or_else(|| above().find(|dir| dir.join("package.json").is_file()))
            .or_else(|| real.parent())
            .unwrap_or(real)
    }

    /// The folders agents have to write to: those for tools on `path` and on this process's own, the one for temporary
    /// files and the home folder. Looking them up takes longer than most of what is done with them.
    pub(super) fn needed_folders(&self, path: &OsStr) -> Needed {
        let own = own_path();
        let tools = path_env::executable_folders(path).chain(path_env::executable_folders(&own));
        let places: BTreeSet<PathBuf> = [std::env::temp_dir()]
            .into_iter()
            .chain(self.env.home.clone())
            .collect();
        let all: BTreeSet<PathBuf> = tools.chain(places.iter().cloned()).collect();
        let real = |all: &BTreeSet<PathBuf>| -> Vec<PathBuf> {
            let found = all.iter().filter_map(|folder| look_up(folder).ok());
            found.map(|lookup| lookup.real).collect()
        };
        let mut files = real(&places);
        files.extend(
            policy::open_folders(&self.data_dir)
                .iter()
                .map(|folder| resolved(folder)),
        );
        Needed {
            all: real(&all),
            files,
        }
    }

    /// A full path or a name that was written down, or one in a folder that agents cannot change.
    fn locate(
        &self,
        look: &Look,
        state: &State,
        program: &Path,
    ) -> Result<PathBuf, ProgramRefusal> {
        let unknown = || ProgramRefusal::NotRecorded {
            name: program.display().to_string(),
        };
        let Look { closed, path, .. } = look;
        if program.is_absolute() {
            return if !state.covers_of(program).is_empty() || !closed.lets_change(program) {
                Ok(program.to_path_buf())
            } else {
                Err(state.why_exposed(program).unwrap_or_else(unknown))
            };
        }
        if let Some(name) = program.to_str() {
            if let Some(recorded) = state.name(name) {
                return Ok(recorded.clone());
            }
            if let Some(refusal) = (state.lost.get(name)).and_then(|path| state.why_exposed(path)) {
                return Err(refusal);
            }
        }
        (path_env::executable_candidates(program, Some(path)).into_iter())
            .find(|found| !closed.lets_change(found))
            .ok_or_else(unknown)
    }

    /// The interpreter a first line asks for, by full path, and its own arguments.
    fn interpreter(
        &self,
        look: &Look,
        state: &State,
        program: &Path,
        line: &str,
    ) -> Result<(PathBuf, Vec<OsString>), ProgramRefusal> {
        let unclear = || cannot_protect(program, "the first line of the script is not understood");
        let (given, rest) = line.split_once([' ', '\t']).unwrap_or((line, ""));
        let given = Path::new(given);
        if !given.is_absolute() {
            return Err(unclear());
        }
        let (found, args) = if given.file_name().is_some_and(|name| name == "env") {
            let mut words = rest.split_whitespace();
            let mut name = words.next();
            if name == Some("-S") {
                name = words.next();
            }
            // Options and variables of env change what is found.
            let name = name.filter(|name| !name.starts_with('-') && !name.contains(['=', '/']));
            let found = self.locate(look, state, Path::new(name.ok_or_else(unclear)?))?;
            (found, words.map(OsString::from).collect())
        } else {
            // Linux passes the rest as one argument, macOS each word of it.
            let rest = rest.trim();
            let args = if cfg!(target_os = "linux") {
                (!rest.is_empty())
                    .then(|| rest.into())
                    .into_iter()
                    .collect()
            } else {
                rest.split_whitespace().map(OsString::from).collect()
            };
            (given.to_path_buf(), args)
        };
        let real = real_file(&found)?;
        if first_line(&found, &real)?.is_some() {
            return Err(cannot_protect(
                program,
                "its interpreter is a script that chooses another program",
            ));
        }
        Ok((found, args))
    }
}

/// What a question about one or all programs looks at first, from [Programs::look]. It is for that question alone.
pub(super) struct Look {
    pub(super) closed: Fixed,
    pub(super) needed: Needed,
    path: OsString,
}

/// See [Programs::needed_folders].
pub(super) struct Needed {
    all: Vec<PathBuf>,
    /// The same without the folders for tools, and with those in the data folder that agents work in.
    files: Vec<PathBuf>,
}

impl Needed {
    pub(super) fn may_keep(&self, program: &Path, folder: &Path) -> Result<(), ProgramRefusal> {
        let folder = look_up(folder)
            .map_err(|error| unusable(program, &error))?
            .real;
        if self.all.iter().any(|needed| needed.starts_with(&folder)) {
            return Err(cannot_protect(
                program,
                "it shares its folder with files that agents have to change",
            ));
        }
        Ok(())
    }

    /// Whether `folder` holds the home folder, the one for temporary files or one that agents work in. Folders for tools do
    /// not count: people put those of single packages of Homebrew on `PATH`, and only Homebrew writes to them. `folder` is
    /// resolved.
    pub(super) fn holds_place_for_files(&self, folder: &Path) -> bool {
        self.files.iter().any(|needed| needed.starts_with(folder))
    }
}

/// Whether an entry is one of the programs that need more than others. It can have another file name.
fn tool_of(state: &State, kind: &Kind, path: &Path) -> Option<Tool> {
    let is_named = |tool: &Tool| match kind {
        Kind::Name(name) => name == tool.name(),
        Kind::Home => false,
        Kind::Program | Kind::Argument => state.name(tool.name()).is_some_and(|at| at == path),
    };
    let by_file = || Tool::at(path).filter(|_| *kind != Kind::Home);
    Tool::ALL.into_iter().find(is_named).or_else(by_file)
}

/// Read-only names do not help when the file has another one elsewhere.
pub(super) fn check_kept(program: &Path, keep: &[PathBuf]) -> Result<(), ProgramRefusal> {
    let kept = Fixed::new(keep, &[], &[]);
    if keep.iter().any(|entry| kept.lets_change(entry)) {
        return Err(cannot_protect(program, "the file has a second name"));
    }
    Ok(())
}

fn why_exposed(refusal: &ProgramRefusal) -> &'static str {
    match refusal {
        ProgramRefusal::CannotProtect { reason, .. } => reason,
        ProgramRefusal::NotRecorded { .. } => "it needs a program that GOAT does not know",
        _ => "it could not be read when an agent started",
    }
}

pub(super) fn unusable(program: &Path, error: &io::Error) -> ProgramRefusal {
    ProgramRefusal::Unusable {
        program: program.to_path_buf(),
        reason: error.to_string(),
    }
}

pub(super) fn cannot_protect(program: &Path, reason: &'static str) -> ProgramRefusal {
    ProgramRefusal::CannotProtect {
        program: program.to_path_buf(),
        reason,
    }
}

pub(super) fn real_file(program: &Path) -> Result<PathBuf, ProgramRefusal> {
    let real = look_up(program)
        .map_err(|error| unusable(program, &error))?
        .real;
    let is_chooser = |name: &OsStr| CHOOSERS.iter().any(|chooser| name == *chooser);
    // An interpreter keeps its name, also with a version after it.
    let asked = program.file_name().and_then(OsStr::to_str);
    let interpreter = asked.filter(|name| INTERPRETERS.contains(name));
    let is_another = |name: &OsStr| {
        interpreter.is_some_and(|interpreter| !name.to_string_lossy().starts_with(interpreter))
    };
    if (real.file_name()).is_some_and(|name| is_chooser(name) || is_another(name)) {
        return Err(cannot_protect(
            program,
            "it belongs to a version manager, which chooses another program",
        ));
    }
    if real.is_file() {
        return Ok(real);
    }
    Err(unusable(program, &io::Error::other("it is not a file")))
}

/// The folder in which a provider's own installer keeps its versions: `versions/<version>` or a program in it.
fn versions_folder(real: &Path) -> Option<&Path> {
    (real.ancestors().skip(1).take(3))
        .find(|dir| dir.file_name().is_some_and(|name| name == "versions"))
}

fn first_bytes(program: &Path, real: &Path) -> Result<Vec<u8>, ProgramRefusal> {
    let mut start = Vec::new();
    std::fs::File::open(real)
        .and_then(|file| file.take(MAX_FIRST_LINE).read_to_end(&mut start))
        .map_err(|error| unusable(program, &error))?;
    Ok(start)
}

/// Whether a file is a script for some interpreter. The formats of real programs have zero bytes near their start.
pub(super) fn is_text(program: &Path, real: &Path) -> Result<bool, ProgramRefusal> {
    Ok(!first_bytes(program, real)?.contains(&0))
}

/// What follows `#!`. None for a program that is not a script.
pub(super) fn first_line(program: &Path, real: &Path) -> Result<Option<String>, ProgramRefusal> {
    let start = first_bytes(program, real)?;
    let Some(rest) = start.strip_prefix(b"#!") else {
        return Ok(None);
    };
    let line = rest
        .iter()
        .position(|byte| *byte == b'\n')
        .map(|end| &rest[..end]);
    let line = line.and_then(|line| std::str::from_utf8(line).ok());
    line.map(|line| Some(line.trim().to_owned()))
        .ok_or_else(|| cannot_protect(program, "the first line of the script cannot be read"))
}

pub(super) fn own_path() -> OsString {
    std::env::var_os("PATH").unwrap_or_default()
}

/// The folders of `path` that nothing behind a policy could change.
pub(super) fn unchangeable_folders(path: &OsStr, fixed: &Fixed) -> OsString {
    let folders = path_env::executable_folders(path).filter(|folder| !fixed.lets_change(folder));
    match std::env::join_paths(folders) {
        Ok(folders) if !folders.is_empty() => folders,
        _ => SYSTEM_PATH.into(),
    }
}
