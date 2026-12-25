//! What has to stay unchanged so that one program stays what it is, collected piece by piece.
//!
//! A program loads libraries. In an installation of Homebrew they lie in packages of their own, and every package belongs to
//! the person. So when anything of a program lies in such an installation, all of its packages stay as they are, with the
//! links to them and the settings: `<prefix>/Cellar`, `opt`, `lib`, `etc` and `Frameworks`. `etc` belongs to it because
//! OpenSSL of Homebrew reads `etc/openssl@3/openssl.cnf` in every program that uses it, and that file can name modules to
//! load. The loader of Homebrew on Linux has its settings there too. `bin` stays open, because people and agents put
//! programs there.
//!
//! Elsewhere the libraries that a program names are kept one by one ([super::libraries]).

use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::ProgramRefusal;

use super::libraries::{Binaries, Place, System, UNREADABLE, follow};
use super::programs::{Look, Needed, Parts, cannot_protect, unusable};
use super::reach::{Fixed, without_climbs};

const HOMEBREW: &[&str] = &["Cellar", "opt", "lib", "etc", FRAMEWORKS];
const FRAMEWORKS: &str = "Frameworks";

const HOLDS_NEEDED: &str = "its Homebrew folder also holds the home folder, the folder for temporary files or a folder \
     that agents work in";
const INCOMPLETE: &str = "its Homebrew folder has no opt, lib, etc or Frameworks, and agents could make one \
     (brew doctor names what is missing)";
const LIBRARY_OPEN: &str = "a library it loads has a second name";
const LOOKED_FOR: &str = "it looks for a library in a folder that agents could change";
const OWN_LOADER: &str = "it starts with a loader for libraries that agents could change";

pub(super) struct Keeper<'a> {
    program: &'a Path,
    pub(super) needed: &'a Needed,
    binaries: &'a Binaries,
    pub(super) system: &'a System,
    /// What stays as it is without this program.
    pub(super) closed: &'a Fixed,
    /// The same with everything that was kept so far.
    fixed: Fixed,
    pub(super) parts: Parts,
}

impl<'a> Keeper<'a> {
    pub(super) fn new(program: &'a Path, look: &'a Look, binaries: &'a Binaries) -> Self {
        let Look { closed, needed, .. } = look;
        Self {
            program,
            needed,
            binaries,
            system: System::of_this_machine(),
            closed,
            fixed: closed.clone(),
            parts: Parts::default(),
        }
    }

    fn refused<T>(&self, reason: &'static str) -> Result<T, ProgramRefusal> {
        Err(cannot_protect(self.program, reason))
    }

    /// Whether agents could still change it.
    pub(super) fn is_open(&self, path: &Path) -> bool {
        self.fixed.lets_change(path)
    }

    /// Keep a file, a link or a folder that agents could change.
    pub(super) fn keep(&mut self, path: &Path) {
        if self.is_open(path) && !self.parts.keep.iter().any(|kept| kept == path) {
            self.fixed.protect(path);
            self.parts.keep.push(path.to_path_buf());
        }
    }

    /// Keep it, and look at every file in it before the program counts.
    pub(super) fn keep_closely(&mut self, path: &Path) {
        self.keep(path);
        if self.closed.lets_change(path) && !self.parts.closely.iter().any(|kept| kept == path) {
            self.parts.closely.push(path.to_path_buf());
        }
    }

    /// The same for a folder. Refused when agents have to write to it.
    pub(super) fn keep_folder(&mut self, folder: &Path) -> Result<(), ProgramRefusal> {
        if self.is_open(folder) {
            self.needed.may_keep(self.program, folder)?;
        }
        self.keep_closely(folder);
        Ok(())
    }

    /// Keep the libraries of a program or library that runs. It is kept itself already.
    pub(super) fn keep_libraries(&mut self, start: &Path) -> Result<(), ProgramRefusal> {
        let real = self
            .fixed
            .disk()
            .look_up(start)
            .map_err(|error| unusable(start, &error))?
            .real
            .clone();
        self.keep_homebrew(&real)?;
        let mut refusal = None;
        let (system, binaries) = (self.system, self.binaries);
        let disk = self.fixed.disk();
        let result = follow(system, binaries, &disk, start, start, &mut |place| {
            self.keep_place(place).map_err(|why| {
                tracing::debug!(program = ?self.program, ?place, %why, "a library stands in the way");
                refusal = Some(why);
                ""
            })
        });
        self.parts.runs = Some(start.to_path_buf());
        result.or_else(|reason| match refusal {
            Some(refusal) => Err(refusal),
            None => self.refused(reason),
        })
    }

    fn keep_place(&mut self, place: Place<'_>) -> Result<(), ProgramRefusal> {
        match place {
            Place::Library(path) => {
                if self.is_open(path) {
                    let real = self
                        .fixed
                        .disk()
                        .look_up(path)
                        .map_err(|error| unusable(path, &error))?
                        .real
                        .clone();
                    self.keep_homebrew(&real)?;
                    self.keep(&without_climbs(path));
                    if self.is_open(path) {
                        return self.refused(LIBRARY_OPEN);
                    }
                }
            }
            Place::Missing(path) => {
                if self.fixed.lets_appear(path) {
                    return self.refused(LOOKED_FOR);
                }
            }
            Place::Folder(folder) => {
                if folder.is_dir() && self.is_open(folder) {
                    if self.needed.may_keep(self.program, folder).is_err() {
                        return self.refused(LOOKED_FOR);
                    }
                    self.keep(&without_climbs(folder));
                }
                if self.fixed.lets_appear(folder) {
                    return self.refused(LOOKED_FOR);
                }
            }
            Place::SystemFolder(folder) => {
                if self.fixed.lets_appear(folder) {
                    return self.refused(LOOKED_FOR);
                }
            }
            Place::Loader(path) => {
                // Where else it looks is written in it.
                if self.is_open(path) {
                    return self.refused(OWN_LOADER);
                }
            }
        }
        Ok(())
    }

    /// Keep all packages of the installation of Homebrew in which `real` lies, if it lies in one.
    pub(super) fn keep_homebrew(&mut self, real: &Path) -> Result<(), ProgramRefusal> {
        let Some(prefix) = homebrew_of(real) else {
            return Ok(());
        };
        let folders = || HOMEBREW.iter().map(|name| prefix.join(name));
        // One that belongs to somebody else needs nothing.
        if !folders().any(|folder| self.fixed.lets_appear(&folder)) {
            return Ok(());
        }
        for folder in folders() {
            if !folder.is_dir() {
                // Homebrew makes it only on macOS.
                if folder.ends_with(FRAMEWORKS) && !cfg!(target_os = "macos") {
                    continue;
                }
                return self.refused(INCOMPLETE);
            }
            let found = self
                .fixed
                .disk()
                .look_up(&folder)
                .map_err(|error| unusable(&folder, &error))?;
            if self.needed.holds_place_for_files(&found.real) {
                return self.refused(HOLDS_NEEDED);
            }
            if !self.parts.homebrew.contains(&found.real) {
                self.parts.homebrew.push(found.real.clone());
            }
            self.keep(&folder);
        }
        Ok(())
    }

    /// Everything that has to stay. Names that are read-only do not help when a file has another one elsewhere.
    pub(super) fn done(self) -> Result<Parts, ProgramRefusal> {
        if self.parts.keep.iter().any(|entry| self.is_open(entry)) {
            return self.refused("the file has a second name");
        }
        Ok(self.parts)
    }
}

/// Refuse a program whose Homebrew folders hold one of these folders, in which an agent is about to work. `work` is
/// resolved.
pub(super) fn check_work(
    program: &Path,
    parts: &Parts,
    work: &[PathBuf],
) -> Result<(), ProgramRefusal> {
    let holds = |folder: &PathBuf| work.iter().any(|work| super::reach::is_in(work, folder));
    if parts.homebrew.iter().any(holds) {
        return Err(cannot_protect(program, HOLDS_NEEDED));
    }
    Ok(())
}

/// The folder of the installation of Homebrew that `real` lies in, from `<prefix>/Cellar/<package>/<version>/...`.
fn homebrew_of(real: &Path) -> Option<&Path> {
    let is_cellar = |dir: &&Path| {
        let below = real
            .strip_prefix(dir)
            .map_or(0, |rest| rest.components().count());
        dir.file_name().is_some_and(|name| name == "Cellar") && below >= 3
    };
    real.ancestors().find(is_cellar)?.parent()
}

/// Whether a library or program in an installation, which is loaded or started later, needs nothing that agents could
/// change.
pub(super) fn check_module(
    binaries: &Binaries,
    fixed: &Fixed,
    parts: &Parts,
    module: &Path,
) -> Result<(), &'static str> {
    const OPEN: &str = "a module in its installation loads a library that agents could change";
    let images = binaries.read(module).map_err(|_| UNREADABLE)?;
    if images.is_empty() {
        return Ok(());
    }
    let mut judge = |place: Place<'_>| {
        let is_open = match place {
            Place::Library(path) | Place::Loader(path) => fixed.lets_change(path),
            Place::Missing(path) | Place::Folder(path) | Place::SystemFolder(path) => {
                fixed.lets_appear(path)
            }
        };
        if is_open {
            tracing::debug!(?module, ?place, "a library stands in the way");
            return Err(OPEN);
        }
        Ok(())
    };
    let mut check = |runs: &Path| {
        let system = System::of_this_machine();
        follow(system, binaries, &fixed.disk(), runs, module, &mut judge)
    };
    // A file for Linux can be both, and then it finds its libraries in two ways.
    if parts.starts_programs && images.iter().any(|image| image.is_program) {
        check(module)?;
    }
    if images.iter().any(|image| image.is_library) {
        check(parts.runs.as_deref().unwrap_or(module))?;
    }
    Ok(())
}
