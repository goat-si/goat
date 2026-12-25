//! The command-line programs of AWS and 1Password, `aws` and `op`.
//!
//! GOAT reads a person's secrets with them, and they need the person's sign-in, so they start without the fence. More than
//! the program itself decides what they do. `aws` runs commands that its settings name and is often a Python program, so
//! its whole installation has to stay as it is: the folder of the program, the Python environment and the Python that
//! environment is based on. Both read settings from folders in the home folder.
//!
//! Every fenced agent finds those settings read-only, whether or not the programs are there. macOS also refuses to make
//! one that is missing. Linux cannot, so there `aws` counts only when all its settings exist. `op` looks for its folder at
//! several places, and nobody has all of them. It is told with `--config` to use one that was there from the start, so
//! that a folder an agent makes at an earlier place is not used.
//!
//! The libraries that all of it loads are looked at too. Those that a module of Python names must lie in what is protected
//! already.
//!
//! Limit: what a program that `credential_process` names loads itself.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, Path, PathBuf};

use goat2_engine_api::vault_fence::{ProgramRefusal, UnfencedStart};

use super::keeper::{Keeper, check_module};
use super::programs::{
    Inspected, Look, Parts, Programs, State, cannot_protect, first_line, is_text, real_file,
    unusable,
};
use super::reach::{Fixed, look_up};

/// Most files and folders looked at in one installation. That of `aws` with its Python has about 25,000.
const MAX_ENTRIES: usize = 200_000;
/// Longest settings file that is read.
const MAX_SETTINGS: u64 = 1024 * 1024;
const VENV_SETTINGS: &str = "pyvenv.cfg";
/// Options of Python that change neither what it runs nor where that comes from.
const HARMLESS_OPTIONS: &str = "BEIPRdsu";

const SECOND_NAME: &str = "a file of its installation or settings has a second name";
const LEADS_OUT: &str =
    "a link in its installation or settings leads to something that agents could change";
const NOT_ITS_PYTHON: &str = "it is a script that does not start the Python of its own environment";
const A_SCRIPT: &str = "it is a script that starts another program";
const NO_BASE: &str = "the Python that its environment is based on was not found";
const SYSTEM_PACKAGES: &str = "its Python environment also loads packages from outside \
     (include-system-site-packages in pyvenv.cfg is not false)";
const LOADS_FROM_OUTSIDE: &str =
    "its Python environment loads modules from a folder that agents could change";
const NAMES_A_PROGRAM: &str =
    "credential_process in its settings names a program that agents could change";
const NAMES_PLUGINS: &str = "its settings load plugins from a folder that agents could change";
const UNCLEAR_SETTINGS: &str = "GOAT does not understand where it reads its settings from";
const MISSING_SETTINGS: &str = "a file or folder with its settings is missing, and on Linux only what \
     exists can be protected (it needs ~/.aws/config, ~/.aws/credentials and ~/.aws/cli, and empty ones will do)";
const NO_SETTINGS_FOLDER: &str = "it has no settings folder yet, and on Linux only what exists can be \
     protected (start op once, or make the folder ~/.config/op)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tool {
    Aws,
    Op,
}

impl Tool {
    pub(super) const ALL: [Self; 2] = [Self::Aws, Self::Op];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Aws => "aws",
            Self::Op => "op",
        }
    }

    /// By the name of the file, whatever list it is on.
    pub(super) fn at(program: &Path) -> Option<Self> {
        let name = program.file_name()?;
        Self::ALL.into_iter().find(|tool| name == tool.name())
    }
}

/// Settings of a tool as they are now.
#[derive(Default)]
struct Settings {
    /// Those that exist, in the order in which the tool looks for them.
    existing: Vec<PathBuf>,
    absent: Vec<PathBuf>,
}

/// The Python that an environment was made from.
struct Base {
    /// The program behind the environment's own.
    interpreter: PathBuf,
    /// The folder with its program, as the environment names it.
    home: PathBuf,
    /// The names of its library, such as `python3.13`. An environment has its packages below the same name. It has several
    /// after it was moved to another version, and then each has to be found.
    libraries: Vec<OsString>,
}

impl Programs {
    /// What `tool` at `program` starts with, and what has to stay unchanged for it.
    pub(super) fn inspect_tool(
        &self,
        look: &Look,
        state: &State,
        tool: Tool,
        program: &Path,
    ) -> Result<Inspected, ProgramRefusal> {
        let closed = &look.closed;
        let settings = self.settings(tool, program)?;
        let mut keeper = Keeper::new(program, look, &state.binaries);
        keeper.keep_homebrew(&real_file(program)?)?;
        keeper.keep_closely(program);
        let start = match tool {
            Tool::Aws => {
                if self.env.missing_names_stay_open && !settings.absent.is_empty() {
                    return Err(cannot_protect(program, MISSING_SETTINGS));
                }
                keeper.parts.absent = settings.absent;
                self.keep_settings(state, closed, &settings.existing, &mut keeper)?;
                for file in &settings.existing {
                    check_named_programs(program, file, closed)?;
                }
                self.aws(program, &mut keeper)?
            }
            Tool::Op => {
                // Not there when this was written down. Only on Linux can an agent have made it.
                let covers = state.covers_of(program);
                let mut existing = settings.existing;
                existing.retain(|folder| {
                    let folder = std::slice::from_ref(folder);
                    covers.is_empty()
                        || !closed.lets_change(&folder[0])
                        || state.is_covered(covers.iter().copied(), &Parts::of(folder))
                });
                if self.env.missing_names_stay_open {
                    if existing.is_empty() {
                        return Err(cannot_protect(program, NO_SETTINGS_FOLDER));
                    }
                } else {
                    keeper.parts.absent = settings.absent;
                }
                self.keep_settings(state, closed, &existing, &mut keeper)?;
                let real = real_file(program)?;
                if is_text(program, &real)? {
                    return Err(cannot_protect(program, A_SCRIPT));
                }
                keeper.keep_libraries(program)?;
                let args = match existing.into_iter().next() {
                    Some(folder) => vec!["--config".into(), folder.into_os_string()],
                    None => Vec::new(),
                };
                UnfencedStart {
                    program: program.to_path_buf(),
                    args,
                }
            }
        };
        let parts = keeper.done()?;
        Ok(Inspected { start, parts })
    }

    fn settings(&self, tool: Tool, program: &Path) -> Result<Settings, ProgramRefusal> {
        let mut out = Settings::default();
        for path in self.env.settings_of(tool) {
            // `aws` puts variables of the environment into its paths.
            let has_variable = path.as_os_str().as_encoded_bytes().contains(&b'$');
            let is_plain = path.is_absolute()
                && (tool != Tool::Aws || !has_variable)
                && !(path.components()).any(|part| part == Component::ParentDir);
            if !is_plain {
                return Err(cannot_protect(program, UNCLEAR_SETTINGS));
            }
            match path.metadata() {
                // Whoever wants no settings names this one, and nobody can put anything in it.
                Ok(_) if look_up(&path).is_ok_and(|at| at.real == Path::new("/dev/null")) => {}
                Ok(meta) if meta.is_file() || meta.is_dir() => out.existing.push(path),
                Ok(_) => return Err(cannot_protect(program, UNCLEAR_SETTINGS)),
                Err(error) if is_missing(&error) => out.absent.push(path),
                Err(error) => return Err(unusable(&path, &error)),
            }
        }
        Ok(out)
    }

    fn keep_settings(
        &self,
        state: &State,
        closed: &Fixed,
        existing: &[PathBuf],
        keeper: &mut Keeper<'_>,
    ) -> Result<(), ProgramRefusal> {
        for path in existing.iter().filter(|path| closed.lets_change(path)) {
            // They decide as much as the home of an account does.
            self.check_home_beside(state, path, keeper.needed)?;
            keeper.keep_closely(path);
        }
        Ok(())
    }

    /// The installation of `aws`: a program with its libraries beside it, or a script in a Python environment.
    fn aws(
        &self,
        program: &Path,
        keeper: &mut Keeper<'_>,
    ) -> Result<UnfencedStart, ProgramRefusal> {
        let real = real_file(program)?;
        let folder = real.parent().unwrap_or(&real);
        let Some(line) = first_line(program, &real)? else {
            if is_text(program, &real)? {
                return Err(cannot_protect(program, NOT_ITS_PYTHON));
            }
            keeper.keep_folder(folder)?;
            keeper.keep_libraries(program)?;
            return Ok(UnfencedStart {
                program: program.to_path_buf(),
                args: Vec::new(),
            });
        };
        let (python, option) = line.split_once([' ', '\t']).unwrap_or((&*line, ""));
        let (python, option) = (PathBuf::from(python), option.trim());
        let is_harmless = option.is_empty()
            || (option.strip_prefix('-'))
                .is_some_and(|all| all.chars().all(|one| HARMLESS_OPTIONS.contains(one)));
        let bin = python.parent().filter(|_| python.is_absolute());
        let environment = bin.and_then(Path::parent);
        let (Some(bin), Some(environment), true) = (bin, environment, is_harmless) else {
            return Err(cannot_protect(program, NOT_ITS_PYTHON));
        };
        // Python looks beside itself too.
        let settings = environment.join(VENV_SETTINGS);
        if !settings.is_file() || bin.join(VENV_SETTINGS).symlink_metadata().is_ok() {
            return Err(cannot_protect(program, NOT_ITS_PYTHON));
        }
        let interpreter = real_file(&python)?;
        if first_line(&python, &interpreter)?.is_some() {
            return Err(cannot_protect(program, NOT_ITS_PYTHON));
        }
        let packages = packages_in(environment);
        let library = |packages: &PathBuf| Some(packages.parent()?.file_name()?.to_os_string());
        let base = Base {
            interpreter,
            home: home_of_base(program, &settings)?,
            libraries: packages.iter().filter_map(library).collect(),
        };

        keeper.keep_homebrew(&base.interpreter)?;
        keeper.keep_folder(environment)?;
        // The administrator can have made the folder and this user what is in it.
        for packages in packages {
            keeper.keep_folder(&packages)?;
        }
        keeper.keep_folder(folder)?;
        // As they are given, for the links on the way.
        keeper.keep_closely(&python);
        keeper.keep_folder(&base.home)?;
        self.keep_base(program, &base, keeper)?;
        keeper.keep_libraries(&python)?;
        let mut args = vec![OsString::from("-I")];
        if !option.is_empty() {
            args.push(option.into());
        }
        args.push(program.into());
        // Isolated: no modules from the home folder, the working folder or the environment variables of Python.
        Ok(UnfencedStart {
            program: python,
            args,
        })
    }

    /// Keep the Python that an environment was made from: the program behind the environment's own and its library.
    fn keep_base(
        &self,
        program: &Path,
        base: &Base,
        keeper: &mut Keeper<'_>,
    ) -> Result<(), ProgramRefusal> {
        let Base {
            interpreter, home, ..
        } = base;
        let home = look_up(home).map_err(|error| unusable(home, &error))?.real;
        if base.libraries.is_empty() {
            return Err(cannot_protect(program, NO_BASE));
        }
        for name in &base.libraries {
            let mut has_library = false;
            for start in [interpreter.parent().unwrap_or(interpreter), &home] {
                let Some((prefix, libraries)) = library_above(start, name) else {
                    continue;
                };
                has_library = true;
                let all = || libraries.iter().map(PathBuf::as_path).chain([start]);
                if all().any(|part| keeper.closed.lets_change(part)) {
                    keeper.keep_folder(package_of(&prefix))?;
                }
                // Of an installation such as /usr/local this user can own a part.
                for part in all() {
                    if keeper.is_open(part) {
                        keeper.keep_folder(part)?;
                    }
                }
            }
            if !has_library {
                return Err(cannot_protect(program, NO_BASE));
            }
        }
        // The folder of the program holds links in some installations, and those have to stay too.
        for part in [interpreter, &*home] {
            if keeper.is_open(part) {
                keeper.keep_folder(package_of(part))?;
            }
        }
        Ok(())
    }

    /// What takes too long for every start behind the fence: every file in the installation. Nobody behind the fence can add
    /// a second name or a link to them later, so it is enough before the program is written down and before it starts.
    ///
    /// Package managers such as pnpm share files between installations with second names. Then whoever writes to the other
    /// one changes this one.
    pub(super) fn look_closer(
        &self,
        state: &State,
        program: &Path,
        parts: &Parts,
    ) -> Result<(), ProgramRefusal> {
        self.look_at_most(MAX_ENTRIES, state, program, parts)
    }

    /// [Self::look_closer] with another limit for the number of files.
    pub(super) fn look_at_most(
        &self,
        limit: usize,
        state: &State,
        program: &Path,
        parts: &Parts,
    ) -> Result<(), ProgramRefusal> {
        if parts.closely.is_empty() {
            return Ok(());
        }
        let mut open = super::policy::open_folders(&self.data_dir);
        open.extend(state.opened(&self.data_dir));
        let fixed =
            Fixed::new(&parts.keep, std::slice::from_ref(&self.data_dir), &open).for_one_question();
        let failed = |path: &Path, error: &io::Error| unusable(path, error);
        let mut queue = Vec::new();
        for kept in &parts.closely {
            queue.push(look_up(kept).map_err(|error| failed(kept, &error))?.real);
        }
        // Nothing here follows a link, so without these nothing comes twice.
        queue.sort();
        queue.dedup_by(|below, above| below.starts_with(&*above));
        let mut count = 0;
        // Per file: how many names it has, and how many were found.
        let mut names: BTreeMap<(u64, u64), (u64, u64)> = BTreeMap::new();
        while let Some(at) = queue.pop() {
            count += 1;
            if count > limit {
                return Err(cannot_protect(
                    program,
                    "its installation has too many files",
                ));
            }
            let meta = match at.symlink_metadata() {
                // A cache of Python or of the program itself.
                Err(error) if is_missing(&error) => continue,
                meta => meta.map_err(|error| failed(&at, &error))?,
            };
            if meta.is_symlink() {
                if !is_unused_link(&at) && fixed.lets_change(&at) {
                    return Err(cannot_protect(program, LEADS_OUT));
                }
            } else if meta.is_dir() {
                let entries = std::fs::read_dir(&at).map_err(|error| failed(&at, &error))?;
                for entry in entries {
                    queue.push(entry.map_err(|error| failed(&at, &error))?.path());
                }
            } else {
                if let Some((id, count)) = more_names(&meta) {
                    names.entry(id).or_insert((count, 0)).1 += 1;
                }
                check_module_paths(program, &at, &fixed)?;
                if can_be_loaded(&at, &meta) {
                    check_module(&state.binaries, &fixed, parts, &at)
                        .map_err(|reason| cannot_protect(program, reason))?;
                }
            }
        }
        if names.values().any(|(count, found)| count > found) {
            return Err(cannot_protect(program, SECOND_NAME));
        }
        Ok(())
    }
}

fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Whether a file can be a library or a program, from its name and its permissions. Looking into all of them takes longer.
fn can_be_loaded(file: &Path, meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    let is_program = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let is_program = meta.is_file();
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let endings = [".so", ".dylib", ".node"];
    is_program || name.contains(".so.") || endings.iter().any(|ending| name.ends_with(ending))
}

/// The folder with the program of the Python that an environment is based on, from its `pyvenv.cfg`.
fn home_of_base(program: &Path, settings: &Path) -> Result<PathBuf, ProgramRefusal> {
    let text = std::fs::read_to_string(settings).map_err(|error| unusable(settings, &error))?;
    let values = |wanted: &str| -> Vec<&str> {
        (text.lines().filter_map(|line| line.split_once('=')))
            .filter(|(key, _)| key.trim().eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.trim())
            .collect()
    };
    // Python takes a missing one for true.
    let system = values("include-system-site-packages");
    if system.is_empty()
        || !system
            .iter()
            .all(|value| value.eq_ignore_ascii_case("false"))
    {
        return Err(cannot_protect(program, SYSTEM_PACKAGES));
    }
    match values("home").as_slice() {
        [home] if Path::new(home).is_absolute() => Ok(PathBuf::from(home)),
        _ => Err(cannot_protect(program, NO_BASE)),
    }
}

/// The installation of Python above `folder` and the folders with its library `name`, found as Python does it: it passes
/// over the library of another version, and does not look in the top folder, where Linux has `/lib`.
fn library_above(folder: &Path, name: &OsStr) -> Option<(PathBuf, Vec<PathBuf>)> {
    if !name.to_string_lossy().starts_with("python3") {
        return None;
    }
    let mut prefixes = (folder.ancestors()).filter(|prefix| prefix.parent().is_some());
    prefixes.find_map(|prefix| {
        let libraries: Vec<PathBuf> = ["lib", "lib64"]
            .iter()
            .map(|folder| prefix.join(folder).join(name))
            .filter(|path| path.join("os.py").is_file())
            .collect();
        (!libraries.is_empty()).then(|| (prefix.to_path_buf(), libraries))
    })
}

/// The folders for packages of an environment.
fn packages_in(environment: &Path) -> Vec<PathBuf> {
    let library = std::fs::read_dir(environment.join("lib"));
    (library.into_iter().flatten().flatten())
        .map(|entry| entry.path().join("site-packages"))
        .filter(|packages| packages.is_dir())
        .collect()
}

/// Homebrew keeps each version of a package in `Cellar/<package>/<version>`, and more of it than Python's own folder counts.
fn package_of(path: &Path) -> &Path {
    let is_cellar = |dir: &Path| {
        dir.file_name()
            .is_some_and(|name| name == "Cellar" || name == "Caskroom")
    };
    (path.ancestors())
        .find(|dir| (dir.parent().and_then(Path::parent)).is_some_and(is_cellar))
        .unwrap_or(path)
}

/// Homebrew's Python links to the folder for packages that people install. An environment without
/// `include-system-site-packages` does not look there. Its own folder of that name is no link.
fn is_unused_link(path: &Path) -> bool {
    let is_packages = path.file_name().is_some_and(|name| name == "site-packages");
    let library = path.parent();
    is_packages && library.is_some_and(|library| library.join("os.py").is_file())
}

/// Files in an environment that make Python load modules from other folders.
fn check_module_paths(program: &Path, file: &Path, fixed: &Fixed) -> Result<(), ProgramRefusal> {
    let refused = || cannot_protect(program, LOADS_FROM_OUTSIDE);
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    // A package that is only linked to the folder in which somebody works on it.
    if name.starts_with("__editable__") {
        return Err(refused());
    }
    if !name.ends_with(".pth") {
        return Ok(());
    }
    let text = read_settings(file).map_err(|error| unusable(file, &error))?;
    let folder = file.parent().unwrap_or(file);
    let mut paths = (text.lines().map(str::trim_end))
        .filter(|line| !line.is_empty() && !line.starts_with(['#']))
        .filter(|line| !line.starts_with("import ") && !line.starts_with("import\t"));
    if paths.any(|line| fixed.lets_change(&folder.join(line))) {
        return Err(refused());
    }
    Ok(())
}

/// Refuse settings of `aws` that make it run something an agent could change. A person can have written them long ago.
fn check_named_programs(program: &Path, file: &Path, closed: &Fixed) -> Result<(), ProgramRefusal> {
    if file.is_dir() {
        return Ok(());
    }
    let text = read_settings(file).map_err(|error| unusable(file, &error))?;
    for line in text.lines().map(str::trim) {
        let Some((key, value)) = line.split_once(['=', ':']) else {
            continue;
        };
        let value = value.trim();
        let (named, reason) = match key.trim().to_ascii_lowercase().as_str() {
            "credential_process" => (first_word(value), NAMES_A_PROGRAM),
            "cli_legacy_plugin_path" => (value, NAMES_PLUGINS),
            _ => continue,
        };
        let named = Path::new(named);
        // A bare name is looked up in folders where agents can put programs.
        if !named.is_absolute() || closed.lets_change(named) {
            return Err(cannot_protect(program, reason));
        }
    }
    Ok(())
}

/// The first word of a command, which can stand in quotes.
fn first_word(command: &str) -> &str {
    match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or_default(),
        None => command.split_whitespace().next().unwrap_or_default(),
    }
}

fn read_settings(file: &Path) -> io::Result<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    (std::fs::File::open(file)?.take(MAX_SETTINGS + 1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SETTINGS {
        return Err(io::Error::other("it is too large"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Which file it is and how many names it has, when it has more than one and this user can change it.
fn more_names(meta: &std::fs::Metadata) -> Option<((u64, u64), u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: infallible query.
        let is_own = meta.uid() == unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0;
        (is_own && meta.nlink() > 1).then(|| ((meta.dev(), meta.ino()), meta.nlink()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}
