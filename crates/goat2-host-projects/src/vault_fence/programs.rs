//! The programs GOAT starts without the fence although agents run behind it: those of providers whose sign-in is in the
//! system's store, or that GOAT cannot fence yet.
//!
//! Such a program must be the one a person installed. So when the fence is turned on, GOAT writes down where the
//! providers' programs are, and every fenced agent finds those read-only. From then on a name stands for the program that
//! was written down, and one that somebody put earlier on `PATH` is not used. The list lies in the data folder, which the
//! fence hides, and is kept until the setting goes off. A program that is not on it is used only from a folder that this
//! user cannot change.
//!
//! Limits: libraries that an interpreter loads from a folder of this user, and an interpreter that only chooses another
//! one, as version managers have.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use goat2_engine_api::path_env;
use goat2_host_kit::durable_fs::write_file_atomic_with_mode;

use super::reach::{Fixed, look_up};

const FILE: &str = "vault-fence-programs.json";
/// The providers' programs, and the interpreters they are written for.
const NAMES: &[&str] = &[
    "agy",
    "claude",
    "codex",
    "cursor-agent",
    "fx",
    "gemini",
    "grok",
    "opencode",
    "omo",
    "pi",
];
const INTERPRETERS: &[&str] = &["bun", "deno", "node", "python3"];
/// Folders of the system, for a `PATH` on which no other folder is left.
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// Longest first line of a script that is read.
const MAX_FIRST_LINE: u64 = 512;

/// Why GOAT does not start a program without the fence. The texts are for the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProgramRefusal {
    #[error("GOAT could not use {}: {reason}", .program.display())]
    Unusable { program: PathBuf, reason: String },
    #[error(
        "{name} was not there when the Vault fence was turned on, so GOAT cannot tell whether an agent put it there. If you installed it, turn the Vault fence off and on again."
    )]
    NotRecorded { name: String },
    #[error(
        "GOAT cannot keep agents from changing {}, because {reason}. So it does not start it while the Vault fence is on.",
        .program.display()
    )]
    CannotProtect {
        program: PathBuf,
        reason: &'static str,
    },
    #[error(
        "Agents that are still running could change {}, which GOAT starts without the Vault fence. Wait until they are done or stop them, then try again.",
        .program.display()
    )]
    AgentsRunning { program: PathBuf },
}

/// How to start a program without the fence: `program`, then `args`, then the caller's own arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnfencedStart {
    /// A full path. For a script this is its interpreter.
    pub program: PathBuf,
    /// The interpreter's own arguments and the script. Empty for a program that is not a script.
    pub args: Vec<OsString>,
}

/// A sign-in check without the fence. The folder is removed when this is dropped.
#[derive(Debug)]
pub struct SignInCheck {
    pub start: UnfencedStart,
    /// `PATH` for the check. An agent can change none of its folders.
    pub path: OsString,
    pub(super) folder: PathBuf,
}

impl SignInCheck {
    /// An empty folder to run the check in.
    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

impl Drop for SignInCheck {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// A program, and what must stay unchanged so that it stays that program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Inspected {
    pub(super) start: UnfencedStart,
    /// Files, links and folders for a policy.
    pub(super) keep: Vec<PathBuf>,
}

pub(super) struct Programs {
    data_dir: PathBuf,
    home: Option<PathBuf>,
    state: Mutex<State>,
}

type Names = BTreeMap<String, PathBuf>;

#[derive(Default)]
struct State {
    /// None while nothing was written down.
    recorded: Option<Names>,
    /// Recorded programs that went away while agents could make new ones.
    lost: Names,
    /// Other programs GOAT started without the fence, by full path, and those of them that went away.
    others: BTreeSet<PathBuf>,
    lost_others: BTreeSet<PathBuf>,
    /// Programs that agents could change since something started behind the fence, and why. None of them counts again
    /// before the setting goes off.
    exposed: BTreeMap<PathBuf, &'static str>,
    /// The names of those that were recorded.
    exposed_names: Names,
    /// The homes of accounts whose sessions run without the fence.
    homes: BTreeSet<PathBuf>,
}

impl State {
    fn name(&self, name: &str) -> Option<&PathBuf> {
        self.recorded.as_ref()?.get(name)
    }
}

impl Programs {
    /// A list that cannot be read counts as empty and stays as it is. Making a new one could write down a program that an
    /// agent put there.
    pub(super) fn load(data_dir: &Path, home: Option<&Path>) -> Self {
        let recorded = match std::fs::read(data_dir.join(FILE)) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, "the list of the providers' programs cannot be read");
                Names::new()
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                tracing::warn!(%error, "the list of the providers' programs cannot be read");
                Some(Names::new())
            }
        };
        Self {
            data_dir: data_dir.to_path_buf(),
            home: home.map(Path::to_path_buf),
            state: Mutex::new(State {
                recorded,
                ..State::default()
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, names: &Names) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(names)?;
        write_file_atomic_with_mode(&self.data_dir.join(FILE), &bytes, 0o600)
    }

    /// Write down where the programs are on `path`, unless that was done before.
    pub(super) fn record(&self, path: &OsStr) -> io::Result<()> {
        let mut state = self.state();
        if state.recorded.is_some() {
            return Ok(());
        }
        let found = NAMES.iter().chain(INTERPRETERS).filter_map(|name| {
            let mut all = path_env::executable_candidates(Path::new(name), Some(path)).into_iter();
            Some(((*name).to_owned(), all.next()?))
        });
        let names: Names = found.collect();
        let saved = self.save(&names);
        state.recorded = Some(names);
        saved
    }

    /// Forget the list of a host whose setting is off.
    pub(super) fn forget(data_dir: &Path) {
        match std::fs::remove_file(data_dir.join(FILE)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(%error, "the list of the providers' programs was not removed");
            }
            _ => {}
        }
    }

    /// Everything a policy has to keep unchanged now. What cannot be protected is left out, and [Self::claim] refuses it.
    pub(super) fn keep(&self) -> Vec<PathBuf> {
        let state = self.state();
        let own = own_path();
        let recorded = state.recorded.iter().flatten();
        // A person, or an agent before the fence was there, may have put something else in place of a home.
        let homes = (state.homes.iter())
            .filter(|home| home.is_dir() && self.may_keep(home, home, &own).is_ok());
        let mut out: Vec<PathBuf> = recorded
            .filter_map(|(name, path)| self.inspect_recorded(&state, name, path).ok())
            .chain((state.others.iter()).filter_map(|path| {
                let inspected = self.inspect(&state, path, &own).ok()?;
                Some(inspected.keep)
            }))
            .flatten()
            .chain(homes.cloned())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Before something starts behind the fence: what is not there, or cannot be protected, can be an agent's from now on.
    /// So its name no longer counts.
    pub(super) fn let_go_of_unprotected(&self) {
        let mut state = self.state();
        let is_missing = |path: &Path| look_up(path).is_err();
        let State {
            recorded,
            lost,
            others,
            lost_others,
            ..
        } = &mut *state;
        lost_others.extend(others.extract_if(.., |path| is_missing(path)));
        let gone: Names = (recorded.iter_mut())
            .flat_map(|names| names.extract_if(.., |_, path| is_missing(path)))
            .collect();
        let mut is_changed = !gone.is_empty();
        lost.extend(gone);

        // The interpreters first, because a script needs its own to be protected.
        for of_interpreters in [true, false] {
            let names = state.recorded.iter().flatten();
            let refused: Vec<(String, PathBuf, &str)> = names
                .filter(|(name, _)| INTERPRETERS.contains(&name.as_str()) == of_interpreters)
                .filter_map(|(name, path)| {
                    let refusal = self.inspect_recorded(&state, name, path).err()?;
                    Some((name.clone(), path.clone(), why_exposed(&refusal)))
                })
                .collect();
            for (name, path, reason) in refused {
                state.recorded.as_mut().and_then(|all| all.remove(&name));
                state.exposed.insert(path.clone(), reason);
                state.exposed_names.insert(name, path);
                is_changed = true;
            }
        }
        let own = own_path();
        let refused: Vec<(PathBuf, &str)> = (state.others.iter())
            .filter_map(|path| {
                let refusal = self.inspect(&state, path, &own).err()?;
                Some((path.clone(), why_exposed(&refusal)))
            })
            .collect();
        for (path, reason) in refused {
            state.others.remove(&path);
            state.exposed.insert(path, reason);
        }
        if let (true, Some(names)) = (is_changed, &state.recorded)
            && let Err(error) = self.save(names)
        {
            tracing::warn!(%error, "the list of the providers' programs was not saved");
        }
    }

    /// What has to stay unchanged for a recorded program. An interpreter is kept from the start, because a script that is
    /// claimed later starts with it.
    fn inspect_recorded(
        &self,
        state: &State,
        name: &str,
        path: &Path,
    ) -> Result<Vec<PathBuf>, ProgramRefusal> {
        if !INTERPRETERS.contains(&name) {
            return Ok(self.inspect(state, path, &own_path())?.keep);
        }
        let real = real_file(path)?;
        if first_line(path, &real)?.is_some() {
            return Err(cannot_protect(
                path,
                "it is a script that chooses another program",
            ));
        }
        let keep: Vec<PathBuf> = (Fixed::default().lets_change(path))
            .then(|| path.to_path_buf())
            .into_iter()
            .collect();
        check_kept(path, &keep)?;
        Ok(keep)
    }

    /// GOAT itself updated `name`. It counts again where it was before.
    pub(super) fn updated(&self, name: &str) -> io::Result<()> {
        let mut state = self.state();
        let Some(path) = state.lost.remove(name) else {
            return Ok(());
        };
        let names = state.recorded.get_or_insert_default();
        names.insert(name.to_owned(), path);
        self.save(names)
    }

    /// Find `program`, a name or a full path, and protect it from every start after this.
    pub(super) fn claim(&self, program: &Path, path: &OsStr) -> Result<Inspected, ProgramRefusal> {
        let mut state = self.state();
        let found = locate(&state, program, path)?;
        let inspected = self.inspect(&state, &found, path)?;
        if !inspected.keep.is_empty() {
            state.others.insert(found);
        }
        Ok(inspected)
    }

    /// Protect the home folder of an account whose sessions run without the fence. One in the data folder is hidden anyway.
    pub(super) fn claim_home(&self, home: &Path) -> Result<(), ProgramRefusal> {
        if home.starts_with(&self.data_dir) || !Fixed::default().lets_change(home) {
            return Ok(());
        }
        if let Ok(lookup) = look_up(home) {
            self.may_keep(home, &lookup.real, &own_path())?;
        }
        self.state().homes.insert(home.to_path_buf());
        Ok(())
    }

    fn inspect(
        &self,
        state: &State,
        program: &Path,
        path: &OsStr,
    ) -> Result<Inspected, ProgramRefusal> {
        let nothing = Fixed::default();
        let real = real_file(program)?;
        let mut keep = Vec::new();
        let mut add = |entry: &Path| {
            if nothing.lets_change(entry) {
                keep.push(entry.to_path_buf());
            }
        };
        add(program);
        if let Some(versions) = versions_folder(&real) {
            self.may_keep(program, versions, path)?;
            add(versions);
        }
        let mut start = UnfencedStart {
            program: program.to_path_buf(),
            args: Vec::new(),
        };
        if let Some(line) = first_line(program, &real)? {
            let (interpreter, args) = interpreter(state, program, &line, path)?;
            add(&interpreter);
            let package = self.package_folder(&real);
            if nothing.lets_change(package) {
                self.may_keep(program, package, path)?;
                add(package);
            }
            start = UnfencedStart {
                program: interpreter,
                args,
            };
            start.args.push(program.into());
        }
        check_kept(program, &keep)?;
        Ok(Inspected { start, keep })
    }

    /// The nearest folder with a `package.json`, or the script's own folder.
    fn package_folder<'a>(&self, real: &'a Path) -> &'a Path {
        let holds_home = |dir: &Path| self.home.as_ref().is_some_and(|home| home.starts_with(dir));
        (real.ancestors().skip(1).take_while(|dir| !holds_home(dir)))
            .find(|dir| dir.join("package.json").is_file())
            .or_else(|| real.parent())
            .unwrap_or(real)
    }

    /// Refuse when `folder` holds something agents have to write to.
    fn may_keep(&self, program: &Path, folder: &Path, path: &OsStr) -> Result<(), ProgramRefusal> {
        let real = |path: &Path| look_up(path).map(|lookup| lookup.real);
        let folder = real(folder).map_err(|error| unusable(program, &error))?;
        let own = own_path();
        let tools = path_env::executable_folders(path).chain(path_env::executable_folders(&own));
        let mut needed = (tools.chain([std::env::temp_dir()]).chain(self.home.clone()))
            .filter_map(|needed| real(&needed).ok());
        if needed.any(|needed| needed.starts_with(&folder)) {
            return Err(cannot_protect(
                program,
                "it shares its folder with files that agents have to change",
            ));
        }
        Ok(())
    }
}

/// Read-only names do not help when the file has another one elsewhere.
fn check_kept(program: &Path, keep: &[PathBuf]) -> Result<(), ProgramRefusal> {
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

fn unusable(program: &Path, error: &io::Error) -> ProgramRefusal {
    ProgramRefusal::Unusable {
        program: program.to_path_buf(),
        reason: error.to_string(),
    }
}

fn cannot_protect(program: &Path, reason: &'static str) -> ProgramRefusal {
    ProgramRefusal::CannotProtect {
        program: program.to_path_buf(),
        reason,
    }
}

fn real_file(program: &Path) -> Result<PathBuf, ProgramRefusal> {
    let real = look_up(program)
        .map_err(|error| unusable(program, &error))?
        .real;
    if real.is_file() {
        return Ok(real);
    }
    Err(unusable(program, &io::Error::other("it is not a file")))
}

/// A full path as it is. A name as it was written down, or from a folder that this user cannot change.
fn locate(state: &State, program: &Path, path: &OsStr) -> Result<PathBuf, ProgramRefusal> {
    let unknown = || ProgramRefusal::NotRecorded {
        name: program.display().to_string(),
    };
    let exposed = |path: &Path| {
        let reason = state.exposed.get(path)?;
        Some(cannot_protect(path, reason))
    };
    if program.is_absolute() {
        if let Some(refusal) = exposed(program) {
            return Err(refusal);
        }
        let is_lost =
            state.lost_others.contains(program) || state.lost.values().any(|lost| lost == program);
        return (!is_lost)
            .then(|| program.to_path_buf())
            .ok_or_else(unknown);
    }
    if let Some(name) = program.to_str() {
        if let Some(recorded) = state.name(name) {
            return Ok(recorded.clone());
        }
        if let Some(refusal) = (state.exposed_names.get(name)).and_then(|path| exposed(path)) {
            return Err(refusal);
        }
    }
    let nothing = Fixed::default();
    (path_env::executable_candidates(program, Some(path)).into_iter())
        .find(|found| !nothing.lets_change(found))
        .ok_or_else(unknown)
}

/// The folder in which a provider's own installer keeps its versions: `versions/<version>` or a program in it.
fn versions_folder(real: &Path) -> Option<&Path> {
    (real.ancestors().skip(1).take(3))
        .find(|dir| dir.file_name().is_some_and(|name| name == "versions"))
}

/// What follows `#!`. None for a program that is not a script.
fn first_line(program: &Path, real: &Path) -> Result<Option<String>, ProgramRefusal> {
    let mut start = Vec::new();
    std::fs::File::open(real)
        .and_then(|file| file.take(MAX_FIRST_LINE).read_to_end(&mut start))
        .map_err(|error| unusable(program, &error))?;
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

/// The interpreter a first line asks for, by full path, and its own arguments.
fn interpreter(
    state: &State,
    program: &Path,
    line: &str,
    path: &OsStr,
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
        let found = locate(state, Path::new(name.ok_or_else(unclear)?), path)?;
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
