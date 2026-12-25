//! Which libraries a program loads, found the way the loader of this system finds them.
//!
//! macOS: dyld takes a name as it is, except that `@executable_path` and `@loader_path` stand for the real folder of the
//! program and of the file that names the library, and `@rpath` for each folder that this file or one of those that led to
//! it lists. Libraries of the system are in a cache and not on the disk. Older versions of macOS look in /usr/local/lib and
//! /Library/Frameworks for what is missing.
//!
//! Linux: a name with a slash is a path. Another one is looked for in the folders that the file lists, then in the cache of
//! glibc ([super::loader_cache]), then in the folders of the system. A folder can have subfolders for newer processors,
//! which come first, so what can be put anywhere in a folder counts, and not only at one name. A library for another
//! processor is passed over. What /etc/ld.so.preload names is loaded into every program.
//!
//! Nothing here decides what is allowed. That does whoever asks, for each [Place].
//!
//! Limit: a library that a program loads by a name in its code. No file says so.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use super::binary::{self, Format, Image};
use super::loader_cache::{Cache, Cached};
use super::reach::Disk;

/// Most libraries of one program, each counted once per list of folders it is looked for in.
const MAX_LIBRARIES: usize = 2000;
/// Most files whose names are remembered.
const MAX_REMEMBERED: usize = 20_000;
/// A file that changed just now can change again without another time of change.
const SETTLED: Duration = Duration::from_secs(2);

const UNCLEAR: &str = "it names a library in a way that GOAT does not understand";
pub(super) const UNREADABLE: &str = "GOAT cannot read which libraries it loads";
const TOO_MANY: &str = "it loads too many libraries";

/// Where names are looked for, in this order.
type Folders = Arc<[PathBuf]>;

/// Something on the way to a library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place<'a> {
    /// It is loaded.
    Library(&'a Path),
    /// It would be loaded if it were there.
    Missing(&'a Path),
    /// Whatever has the right name in it is loaded. It need not be there.
    Folder(&'a Path),
    /// The same for a folder of the system.
    SystemFolder(&'a Path),
    /// It loads the others.
    Loader(&'a Path),
}

/// What the loader of a system knows without the program.
#[derive(Debug)]
pub(super) struct System {
    pub(super) format: Format,
    /// Folders with the libraries of the system, whose own names need no look.
    pub(super) own: Vec<PathBuf>,
    /// Where names are looked for last.
    pub(super) folders: Vec<PathBuf>,
    /// Whether the system has this library although it is not on the disk.
    pub(super) has_cached: fn(&Path) -> bool,
    /// The cache of glibc. It can name libraries outside the folders above.
    pub(super) cache: Cache,
    /// The file with the libraries that glibc loads into every program.
    pub(super) preload: Option<PathBuf>,
}

impl System {
    pub(super) fn of_this_machine() -> &'static Self {
        static THIS: LazyLock<System> = LazyLock::new(|| {
            let all = |names: &[&str]| names.iter().map(PathBuf::from).collect();
            if cfg!(target_os = "macos") {
                System {
                    format: Format::MachO,
                    // Not all of /System: /System/Volumes/Data is another name for the folders of users.
                    own: all(&["/usr/lib", "/System/Library", "/System/iOSSupport"]),
                    folders: Vec::new(),
                    has_cached,
                    cache: Cache::default(),
                    preload: None,
                }
            } else {
                System {
                    format: Format::Elf,
                    own: all(&[
                        "/lib",
                        "/lib32",
                        "/lib64",
                        "/usr/lib",
                        "/usr/lib32",
                        "/usr/lib64",
                    ]),
                    folders: folders_of_linux(Path::new("/etc")),
                    has_cached,
                    cache: Cache::at("/etc/ld.so.cache"),
                    preload: Some("/etc/ld.so.preload".into()),
                }
            }
        });
        &THIS
    }

    fn is_own(&self, path: &Path) -> bool {
        self.own.iter().any(|folder| path.starts_with(folder)) && !climbs(path)
    }

    /// The names in the file for every program. They are separated by white space or colons, and `#` starts a comment.
    fn preloaded(&self) -> Result<Vec<PathBuf>, &'static str> {
        let Some(file) = &self.preload else {
            return Ok(Vec::new());
        };
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(UNREADABLE),
        };
        let names = (text.lines())
            .flat_map(|line| line.split('#').next())
            .flat_map(|line| line.split(|one: char| one == ':' || one.is_ascii_whitespace()));
        Ok(names
            .filter(|name| !name.is_empty())
            .map(PathBuf::from)
            .collect())
    }
}

#[cfg(target_os = "macos")]
fn has_cached(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn _dyld_shared_cache_contains_path(path: *const libc::c_char) -> bool;
    }
    std::ffi::CString::new(path.as_os_str().as_bytes())
        // SAFETY: the name is NUL-terminated, and the call only reads it.
        .is_ok_and(|name| unsafe { _dyld_shared_cache_contains_path(name.as_ptr()) })
}

#[cfg(not(target_os = "macos"))]
fn has_cached(_path: &Path) -> bool {
    false
}

/// The folders that glibc and musl know, and those that the administrator listed in `etc`.
fn folders_of_linux(etc: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = ["/lib", "/usr/lib", "/lib64", "/usr/lib64", "/usr/local/lib"]
        .iter()
        .map(PathBuf::from)
        .collect();
    let processor = std::env::consts::ARCH;
    for folder in ["/lib", "/usr/lib"] {
        out.push(Path::new(folder).join(format!("{processor}-linux-gnu")));
    }
    let mut files = vec![etc.join("ld.so.conf")];
    files.push(etc.join(format!("ld-musl-{processor}.path")));
    let mut seen = HashSet::new();
    while let Some(file) = files.pop() {
        if seen.len() > 1000 || !seen.insert(file.clone()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if let Some(pattern) = line.strip_prefix("include ") {
                files.extend(matching(&etc.join(pattern.trim())));
            } else {
                out.extend(
                    line.split([':', ' '])
                        .filter(|name| name.starts_with('/'))
                        .map(PathBuf::from),
                );
            }
        }
    }
    let mut seen = HashSet::new();
    out.retain(|folder| seen.insert(folder.clone()));
    out
}

/// The files that a pattern such as `/etc/ld.so.conf.d/*.conf` stands for.
fn matching(pattern: &Path) -> Vec<PathBuf> {
    let name = pattern
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let Some((start, end)) = name.split_once('*') else {
        return vec![pattern.to_path_buf()];
    };
    let entries = pattern
        .parent()
        .and_then(|folder| std::fs::read_dir(folder).ok());
    (entries.into_iter().flatten().flatten())
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.len() >= start.len() + end.len() && name.starts_with(start) && name.ends_with(end)
        })
        .map(|entry| entry.path())
        .collect()
}

/// A file and everything that changes with what is in it. Nobody but the administrator can set the time of change back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct FileState {
    device: u64,
    file: u64,
    size: u64,
    changed: (i64, i64),
}

impl FileState {
    pub(super) fn of(meta: &std::fs::Metadata) -> Option<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Some(Self {
                device: meta.dev(),
                file: meta.ino(),
                size: meta.size(),
                changed: (meta.ctime(), meta.ctime_nsec()),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
            None
        }
    }

    pub(super) fn is_settled(&self) -> bool {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let changed = u64::try_from(self.changed.0).map(Duration::from_secs);
        matches!((now, changed), (Ok(now), Ok(changed)) if now > changed + SETTLED)
    }
}

/// What files name, for as long as they are the same.
#[derive(Debug, Default)]
pub(super) struct Binaries(Mutex<HashMap<FileState, Arc<[Image]>>>);

impl Binaries {
    /// Everything counts anew.
    pub(super) fn forget(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// As if `path` had been read long ago.
    #[cfg(all(test, unix))]
    pub(super) fn remember(&self, path: &Path, images: Vec<Image>) {
        let state = FileState::of(&path.metadata().unwrap()).unwrap();
        self.0.lock().unwrap().insert(state, images.into());
    }

    /// What the file at `path` names. Empty for one that is neither a program nor a library.
    pub(super) fn read(&self, path: &Path) -> io::Result<Arc<[Image]>> {
        let known = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let meta = path.metadata()?;
        if !meta.is_file() {
            return Err(io::Error::other("it is not a file"));
        }
        if let Some(images) = FileState::of(&meta).and_then(|state| known().get(&state).cloned()) {
            return Ok(images);
        }
        let mut file = std::fs::File::open(path)?;
        let state = FileState::of(&file.metadata()?);
        let images: Arc<[Image]> = binary::read(&mut file)?.into();
        let is_same = state == FileState::of(&file.metadata()?);
        if let Some(state) = state.filter(|state| is_same && state.is_settled()) {
            let mut known = known();
            if known.len() >= MAX_REMEMBERED {
                known.clear();
            }
            known.insert(state, images.clone());
        }
        Ok(images)
    }
}

/// Go through everything that `start` loads, and everything that those load, and ask `judge` about each place. It stops
/// at the first reason why something does not count. `program` runs, and `start` is that program or a library it loads
/// later.
pub(super) fn follow(
    system: &System,
    binaries: &Binaries,
    disk: &Disk,
    program: &Path,
    start: &Path,
    judge: &mut dyn FnMut(Place<'_>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let real = |path: &Path| {
        disk.look_up(path)
            .map(|found| found.real.clone())
            .map_err(|_| UNREADABLE)
    };
    let program = real(program)?;
    let start = real(start)?;
    let cached = system.cache.read().map_err(|error| {
        tracing::debug!(%error, "the cache of the loader cannot be read");
        UNREADABLE
    })?;
    let mut walk = Walk {
        system,
        follows_system: (cached.folders.iter()).any(|folder| !system.is_own(folder)),
        cached,
        binaries,
        disk,
        folder: program.parent().unwrap_or(&program).to_path_buf(),
        judge,
        found: Vec::new(),
        asked: HashSet::new(),
        loader_folder: None,
        passes_on_runpaths: false,
    };
    // No system loads the other format.
    let is_ours = |image: &&Image| image.format == system.format;
    let mut inherited: Folders = Arc::new([]);
    for image in walk.images(&program)?.iter().filter(is_ours) {
        for folder in &image.first {
            let folder = walk.expand(image.format, folder, &program)?;
            (walk.judge)(Place::Folder(&folder))?;
        }
        if let Some(loader) = &image.interpreter {
            walk.loader(loader)?;
        }
        if start != program {
            inherited = walk.lists(image, &program, &inherited)?.1;
        }
    }
    if start == program {
        for image in walk.images(&program)?.iter().filter(is_ours) {
            let (folders, passed_on) = walk.lists(image, &program, &inherited)?;
            for name in system.preloaded()? {
                walk.elf(&name, &program, image, &folders, &passed_on)?;
            }
        }
    }
    let mut seen = HashSet::new();
    walk.found.push((start, inherited));
    while let Some((path, inherited)) = walk.found.pop() {
        if !seen.insert((path.clone(), inherited.clone())) {
            continue;
        }
        if seen.len() > MAX_LIBRARIES {
            return Err(TOO_MANY);
        }
        for image in walk.images(&path)?.iter().filter(is_ours) {
            let (folders, passed_on) = walk.lists(image, &path, &inherited)?;
            for name in &image.needed {
                match image.format {
                    Format::MachO => walk.macho(name, &path, &folders, &passed_on)?,
                    Format::Elf => walk.elf(name, &path, image, &folders, &passed_on)?,
                }
            }
        }
    }
    Ok(())
}

struct Walk<'a> {
    system: &'a System,
    cached: Arc<Cached>,
    /// The cache names a library outside the folders of the system, and then one of the system can load it.
    follows_system: bool,
    binaries: &'a Binaries,
    disk: &'a Disk,
    /// The real folder of the program.
    folder: PathBuf,
    judge: &'a mut dyn FnMut(Place<'_>) -> Result<(), &'static str>,
    /// Libraries to look at, each with the folders that those before it list.
    found: Vec<(PathBuf, Folders)>,
    /// What was asked about before. What stays as it is then still does.
    asked: HashSet<(PathBuf, Folders)>,
    /// Where a loader that is not the system's looks too.
    loader_folder: Option<PathBuf>,
    /// musl uses the folders of DT_RUNPATH for the libraries of libraries too. glibc does not.
    passes_on_runpaths: bool,
}

impl Walk<'_> {
    /// What `path` names.
    fn images(&self, path: &Path) -> Result<Arc<[Image]>, &'static str> {
        self.binaries.read(path).map_err(|error| {
            tracing::debug!(?path, %error, "the names of libraries cannot be read");
            UNREADABLE
        })
    }

    fn loader(&mut self, loader: &Path) -> Result<(), &'static str> {
        if !loader.is_absolute() {
            return Err(UNCLEAR);
        }
        if !self.disk.has(loader) {
            return (self.judge)(Place::Missing(loader));
        }
        (self.judge)(Place::Loader(loader))?;
        let real = self
            .disk
            .look_up(loader)
            .map_err(|_| UNREADABLE)?
            .real
            .clone();
        let name = real.file_name().unwrap_or_default().to_string_lossy();
        self.passes_on_runpaths =
            name.contains("musl") || loader.to_string_lossy().contains("ld-musl");
        if !self.system.is_own(&real) {
            self.loader_folder = real.parent().map(Path::to_path_buf);
        }
        Ok(())
    }

    /// In which folders the names of `image` are looked for, and which of them count for the libraries it loads.
    fn lists(
        &self,
        image: &Image,
        path: &Path,
        inherited: &Folders,
    ) -> Result<(Folders, Folders), &'static str> {
        let expand = |folders: &[PathBuf]| -> Result<Vec<PathBuf>, &'static str> {
            (folders.iter())
                .map(|folder| self.expand(image.format, folder, path))
                .collect()
        };
        let before = |own: Vec<PathBuf>| -> Folders {
            if own.is_empty() {
                return inherited.clone();
            }
            let mut all: Vec<PathBuf> = Vec::new();
            for folder in own.into_iter().chain(inherited.iter().cloned()) {
                if !all.contains(&folder) {
                    all.push(folder);
                }
            }
            all.into()
        };
        Ok(match &image.runpaths {
            Some(runpaths) if self.passes_on_runpaths => {
                let all = before(expand(runpaths)?);
                (all.clone(), all)
            }
            // Then DT_RPATH of the file itself does not count.
            Some(runpaths) => (expand(runpaths)?.into(), inherited.clone()),
            None => {
                let all = before(expand(&image.rpaths)?);
                (all.clone(), all)
            }
        })
    }

    /// A path with the words that stand for folders replaced. Relative ones depend on where the program is started, and
    /// agents work there.
    fn expand(&self, format: Format, name: &Path, path: &Path) -> Result<PathBuf, &'static str> {
        let beside = path.parent().unwrap_or(path);
        let out = match format {
            Format::MachO => match (
                name.strip_prefix("@executable_path"),
                name.strip_prefix("@loader_path"),
            ) {
                (Ok(rest), _) => self.folder.join(rest),
                (_, Ok(rest)) => beside.join(rest),
                _ => name.to_path_buf(),
            },
            Format::Elf => {
                let rest =
                    (name.strip_prefix("$ORIGIN")).or_else(|_| name.strip_prefix("${ORIGIN}"));
                rest.map_or_else(|_| name.to_path_buf(), |rest| beside.join(rest))
            }
        };
        let has_word = format == Format::Elf && out.as_os_str().as_encoded_bytes().contains(&b'$');
        if !out.is_absolute() || has_word {
            return Err(UNCLEAR);
        }
        Ok(out)
    }

    fn macho(
        &mut self,
        name: &Path,
        path: &Path,
        folders: &[PathBuf],
        passed_on: &Folders,
    ) -> Result<(), &'static str> {
        let candidates = match name.strip_prefix("@rpath") {
            Ok(rest) => folders.iter().map(|folder| folder.join(rest)).collect(),
            Err(_) => vec![self.expand(Format::MachO, name, path)?],
        };
        for candidate in candidates.into_iter().chain(fallbacks(name)) {
            if self.system.is_own(&candidate) {
                if (self.system.has_cached)(&candidate) || self.disk.has(&candidate) {
                    return Ok(());
                }
            } else if self.disk.has(&candidate) {
                if !self.asked.insert((candidate.clone(), passed_on.clone())) {
                    return Ok(());
                }
                (self.judge)(Place::Library(&candidate))?;
                // dyld knows a library by its real path.
                let real = self
                    .disk
                    .look_up(&candidate)
                    .map_err(|_| UNREADABLE)?
                    .real
                    .clone();
                self.found.push((real, passed_on.clone()));
                return Ok(());
            } else {
                (self.judge)(Place::Missing(&candidate))?;
            }
        }
        Ok(())
    }

    fn elf(
        &mut self,
        name: &Path,
        path: &Path,
        image: &Image,
        folders: &[PathBuf],
        passed_on: &Folders,
    ) -> Result<(), &'static str> {
        let processor = image.processor;
        if name.as_os_str().as_encoded_bytes().contains(&b'/') {
            let library = self.expand(Format::Elf, name, path)?;
            return self.load_elf(&library, processor, passed_on).map(drop);
        }
        for folder in folders {
            if self.search(
                &|path| Place::Folder(path),
                folder,
                name,
                processor,
                passed_on,
            )? {
                return Ok(());
            }
        }
        // What the cache names comes next, and the administrator can have written the cache long ago. So the folders of the
        // system count too.
        for library in self.cached.clone().named(name) {
            self.load_elf(library, processor, passed_on)?;
        }
        let of_system = self.loader_folder.iter().chain(&self.system.folders);
        for folder in of_system.cloned().collect::<Vec<_>>() {
            if self.search(
                &|path| Place::SystemFolder(path),
                &folder,
                name,
                processor,
                passed_on,
            )? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Look for `name` in a folder and its subfolders for newer processors. Whether the loader looks no further then.
    fn search(
        &mut self,
        place: &dyn for<'p> Fn(&'p Path) -> Place<'p>,
        folder: &Path,
        name: &Path,
        processor: (u8, u16),
        passed_on: &Folders,
    ) -> Result<bool, &'static str> {
        (self.judge)(place(folder))?;
        let newer = folder.join("glibc-hwcaps");
        let entries = std::fs::read_dir(&newer).into_iter().flatten().flatten();
        let subfolders: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
        // A link stays with the folder, but not what it leads to.
        for link in subfolders.iter().chain([&newer]) {
            if link.is_symlink() {
                (self.judge)(place(link))?;
            }
        }
        // Also a link that leads nowhere yet.
        let is_there = |library: &PathBuf| library.symlink_metadata().is_ok();
        let libraries = subfolders.iter().map(|subfolder| subfolder.join(name));
        for library in libraries.filter(is_there) {
            // This processor may not be new enough for it.
            self.load_elf(&library, processor, passed_on)?;
        }
        let library = folder.join(name);
        Ok(is_there(&library) && self.load_elf(&library, processor, passed_on)?)
    }

    /// The loader takes this file, unless it is for another processor. Whether it does.
    fn load_elf(
        &mut self,
        library: &Path,
        processor: (u8, u16),
        passed_on: &Folders,
    ) -> Result<bool, &'static str> {
        if !self.disk.has(library) {
            return (self.judge)(Place::Missing(library)).map(|()| false);
        }
        let is_new = (self.asked).insert((library.to_path_buf(), passed_on.clone()));
        if is_new {
            // Also one that is passed over, because whoever can change it can make it fit.
            (self.judge)(Place::Library(library))?;
        }
        let is_other = |image: &Image| image.format == Format::Elf && image.processor != processor;
        if self.images(library)?.iter().any(is_other) {
            return Ok(false);
        }
        // What a library of the system needs is the system's too, unless this program lists folders for it or the cache
        // names something else.
        let real = &self.disk.look_up(library).map_err(|_| UNREADABLE)?.real;
        let is_system = passed_on.is_empty() && !self.follows_system && self.system.is_own(real);
        if is_new && !is_system {
            self.found.push((library.to_path_buf(), passed_on.clone()));
        }
        Ok(true)
    }
}

/// Where older versions of macOS look for a library that is not at its place.
fn fallbacks(name: &Path) -> Vec<PathBuf> {
    let is_framework = |part: &OsStr| part.to_string_lossy().ends_with(".framework");
    let parts: Vec<&OsStr> = name.iter().collect();
    match parts.iter().rposition(|part| is_framework(part)) {
        Some(at) => {
            vec![Path::new("/Library/Frameworks").join(parts[at..].iter().collect::<PathBuf>())]
        }
        None => name
            .file_name()
            .map(|leaf| Path::new("/usr/local/lib").join(leaf))
            .into_iter()
            .collect(),
    }
}

fn climbs(path: &Path) -> bool {
    path.components().any(|part| part == Component::ParentDir)
}

#[cfg(all(test, unix))]
#[path = "libraries_tests.rs"]
mod tests;
