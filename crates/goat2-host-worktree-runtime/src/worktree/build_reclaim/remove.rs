//! Removing the parts of one [Output]: under the tool's own locks, only while nothing uses the
//! worktree, moved aside and checked again before anything is deleted. Whatever cannot be told keeps
//! the part. Blocking: call it from "spawn_blocking", with the worktree's lease held.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use goat2_host_core::diagnostics::reclaim::{Holder, holder_within};
use goat2_host_kit::safe_delete::safe_remove_dir_all;

use super::producers::{ASIDE_PREFIX, FINGERPRINT, Output, Tool, is_own_database, newest_change};
use crate::worktree::disk_usage;

const MAX_ENTRIES: u64 = 4_000_000;

/// Why an output stayed, or stayed in part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// A build holds one of the tool's locks, or a lock could not be tried.
    Building,
    /// A process uses the worktree, or something is mounted in it.
    InUse,
    /// What uses the worktree could not be read.
    UseUnknown,
    /// Written to since it was planned.
    Changed,
    /// Removing it would free too little for a rebuild.
    Small,
    /// Too large to read in the time given.
    TooSlow,
    /// Holds something a build may not have made.
    Holds(&'static str),
    Stopped,
    Failed(String),
}

impl Kept {
    pub fn reason(&self) -> String {
        match self {
            Self::Building => "a build is running".into(),
            Self::InUse => "a program is using the worktree".into(),
            Self::UseUnknown => "could not tell whether a program uses it".into(),
            Self::Changed => "changed since it was checked".into(),
            Self::Small => "would free too little".into(),
            Self::TooSlow => "too large to check in time".into(),
            Self::Holds(what) => format!("holds {what}"),
            Self::Stopped => "the cleanup stopped".into(),
            Self::Failed(why) => format!("could not be removed ({why})"),
        }
    }
}

/// The bytes of a file: what is gone from the disk with it alone, and what it takes up. They differ for
/// a copy that shares its blocks (APFS): alone it frees nothing, but every copy keeps the blocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bytes {
    pub frees: u64,
    pub holds: u64,
}

impl Bytes {
    fn of(path: &Path, meta: &fs::Metadata) -> Self {
        Self {
            frees: disk_usage::file_bytes(path, meta),
            holds: allocated(meta),
        }
    }

    fn plus(self, other: Self) -> Self {
        Self {
            frees: self.frees.saturating_add(other.frees),
            holds: self.holds.saturating_add(other.holds),
        }
    }
}

#[cfg(unix)]
fn allocated(meta: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::blocks(meta).saturating_mul(512)
}

#[cfg(not(unix))]
fn allocated(meta: &fs::Metadata) -> u64 {
    meta.len()
}

/// A file with several names: how many there are, how many were seen here, and its bytes.
#[derive(Debug, Clone, Copy)]
struct Link {
    names: u64,
    seen: u64,
    bytes: Bytes,
}

/// What some folders hold: what deleting all of them frees.
#[derive(Debug, Clone, Default)]
pub struct Survey {
    single: Bytes,
    links: HashMap<(u64, u64), Link>,
}

impl Survey {
    /// A file with a name elsewhere (a compiler cache, another folder) stays on disk, so it counts
    /// only once every name of it is among these folders.
    pub fn bytes(&self) -> Bytes {
        self.links
            .values()
            .filter(|link| link.seen >= link.names)
            .fold(self.single, |sum, link| sum.plus(link.bytes))
    }

    /// Counts one name of a file.
    fn count(&mut self, path: &Path, meta: &fs::Metadata) {
        let (device, inode, names) = identity(meta);
        let bytes = Bytes::of(path, meta);
        if names > 1 {
            let link = self.links.entry((device, inode)).or_insert(Link {
                names,
                seen: 0,
                bytes,
            });
            link.seen += 1;
        } else {
            self.single = self.single.plus(bytes);
        }
    }

    fn add(&mut self, other: &Self) {
        self.single = self.single.plus(other.single);
        for (key, link) in &other.links {
            self.links
                .entry(*key)
                .and_modify(|mine| mine.seen += link.seen)
                .or_insert(*link);
        }
    }
}

#[cfg(unix)]
fn identity(meta: &fs::Metadata) -> (u64, u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino(), meta.nlink())
}

#[cfg(not(unix))]
fn identity(_meta: &fs::Metadata) -> (u64, u64, u64) {
    (0, 0, 1)
}

/// A file somebody's program could keep its data in.
fn is_database(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".db", ".sqlite", ".sqlite3", ".mdb", "-wal"]
        .iter()
        .any(|end| name.ends_with(end))
}

/// The head of an object file, where a Mach-O file names its sections.
const OBJECT_HEAD: u64 = 256 * 1024;

/// Why a part of a release stays for "path" in it: the finished program stays, and this belongs to it.
fn belongs_to_program(root: &Path, path: &Path, name: &str) -> Option<&'static str> {
    const SYMBOLS: &str = "the debug symbols of a release";
    if name.ends_with(".dwo") || name.ends_with(".dwp") {
        return Some(SYMBOLS);
    }
    // Cargo's default on macOS leaves debug info in the object files. What cannot be read may be such a file.
    if name.ends_with(".o") {
        let mut head = Vec::new();
        let read = File::open(path).and_then(|file| file.take(OBJECT_HEAD).read_to_end(&mut head));
        let has_info = head.windows(7).any(|bytes| bytes == b"__DWARF");
        return (read.is_err() || has_info).then_some(SYMBOLS);
    }
    // "build/<package>/out/..." of a build script.
    let mut inside = path.strip_prefix(root).ok()?.components().skip(1);
    let is_made = inside.next().is_some_and(|step| step.as_os_str() == "out");
    let is_library = name.ends_with(".dylib") || name.ends_with(".so") || name.contains(".so.");
    (is_made && is_library).then_some("a library a release program may load")
}

/// Reads "root", a part of an output of "tool", completely, never through a link.
pub fn survey(root: &Path, tool: Tool, deadline: Option<Instant>) -> Result<Survey, Kept> {
    let unreadable = |_| Kept::Holds("a folder that cannot be read");
    let device = identity(&fs::symlink_metadata(root).map_err(unreadable)?).0;
    let mut found = Survey::default();
    let mut seen = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        for entry in fs::read_dir(&folder).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            let meta = entry.metadata().map_err(unreadable)?;
            seen += 1;
            if seen > MAX_ENTRIES
                || (seen.is_multiple_of(512) && deadline.is_some_and(|at| Instant::now() >= at))
            {
                return Err(Kept::TooSlow);
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if identity(&meta).0 != device {
                return Err(Kept::Holds("another file system"));
            }
            if name == ".git" {
                return Err(Kept::Holds("a git repository"));
            }
            let path = entry.path();
            if meta.is_dir() {
                // The link beside the finished program leads here.
                if tool == Tool::CargoRelease && name.ends_with(".dSYM") {
                    return Err(Kept::Holds("the debug symbols of a release"));
                }
                stack.push(path);
            } else if meta.is_file() {
                if is_database(&name) && !is_own_database(tool, root, &path) {
                    return Err(Kept::Holds("a database file"));
                }
                if tool == Tool::CargoRelease
                    && let Some(why) = belongs_to_program(root, &path, &name)
                {
                    return Err(Kept::Holds(why));
                }
                found.count(&path, &meta);
            } else if !meta.file_type().is_symlink() {
                return Err(Kept::Holds("a socket or pipe"));
            }
        }
    }
    Ok(found)
}

/// The tool's lock files, held until dropped.
struct Locks(Vec<(PathBuf, File)>);

impl Locks {
    fn paths(&self) -> Vec<PathBuf> {
        self.0.iter().map(|(path, _)| path.clone()).collect()
    }

    #[cfg(unix)]
    fn take(folder: &Path) -> Result<Self, Kept> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        // Each is unlocked by [Drop] from here on, also when a later one is taken.
        let mut held = Self(Vec::new());
        for name in super::producers::CARGO_LOCKS {
            let path = folder.join(name);
            let file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(&path);
            let file = match file {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(Kept::Building),
            };
            // SAFETY: the descriptor is open for the whole call and stays open in "held".
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err(Kept::Building);
            }
            held.0.push((path, file));
        }
        Ok(held)
    }

    #[cfg(not(unix))]
    fn take(_folder: &Path) -> Result<Self, Kept> {
        Err(Kept::Building)
    }
}

/// Unlocked by name, not only closed: a process this host starts at the same moment has a copy of the
/// descriptor until it runs its own program, and that copy would keep the lock.
#[cfg(unix)]
impl Drop for Locks {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        for (_, file) in &self.0 {
            // SAFETY: the descriptor is open until this value is gone.
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}

pub struct Removal<'a> {
    /// The worktree's real path.
    pub worktree: &'a Path,
    pub output: &'a Output,
    /// [newest_change] when it was planned.
    pub planned: SystemTime,
    /// Stay when it holds less than this.
    pub at_least: u64,
    pub holders: &'a dyn Fn() -> Option<Vec<Holder>>,
    pub stop: &'a dyn Fn() -> bool,
}

struct Part {
    path: PathBuf,
    aside: PathBuf,
    survey: Survey,
}

/// A finished program beside the parts.
struct Program {
    path: PathBuf,
    /// Device and inode when it was read.
    key: (u64, u64),
    survey: Survey,
}

/// The programs that go with the parts, or their bytes would stay: files at a path Cargo writes to
/// ([Output::programs]) and second names of a file in a part. None for a release, which keeps them.
fn programs_beside(output: &Output, parts: &Survey) -> Vec<Program> {
    let mut found = Vec::new();
    if output.tool == Tool::CargoRelease {
        return found;
    }
    for entry in fs::read_dir(&output.folder).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let (device, inode, _) = identity(&meta);
        let name = entry.file_name();
        let is_listed = output
            .programs
            .iter()
            .any(|program| name == program.as_str());
        if meta.is_file() && (is_listed || parts.links.contains_key(&(device, inode))) {
            let path = entry.path();
            let mut survey = Survey::default();
            survey.count(&path, &meta);
            found.push(Program {
                path,
                key: (device, inode),
                survey,
            });
        }
    }
    found
}

/// Everything of an output that may go.
struct Contents {
    parts: Vec<Part>,
    beside: Vec<Program>,
    all: Survey,
}

impl Contents {
    fn read(output: &Output, deadline: Option<Instant>) -> Result<Self, Kept> {
        let folder = &output.folder;
        let mut parts = Vec::new();
        let mut kept = None;
        // The debug info of a release example is there and in "deps" as well.
        let examples = folder.join("examples");
        let needs_deps =
            if output.tool == Tool::CargoRelease && super::producers::is_real_dir(&examples) {
                survey(&examples, output.tool, deadline).err()
            } else {
                None
            };
        for name in output.parts.iter().chain(&output.leftovers) {
            let path = folder.join(name);
            if name == "deps"
                && let Some(why) = &needs_deps
            {
                kept = Some(why.clone());
                continue;
            }
            match survey(&path, output.tool, deadline) {
                Ok(survey) => parts.push(Part {
                    aside: folder.join(format!("{ASIDE_PREFIX}{}", uuid::Uuid::new_v4().simple())),
                    path,
                    survey,
                }),
                // Without its fingerprints gone, Cargo would trust output that is not there.
                Err(why) if name == FINGERPRINT => return Err(why),
                // Not a number when time ran out: some of it was not read.
                Err(Kept::TooSlow) => return Err(Kept::TooSlow),
                Err(why) => kept = Some(why),
            }
        }
        let mut all = Survey::default();
        parts.iter().for_each(|part| all.add(&part.survey));
        let beside = programs_beside(output, &all);
        if parts.is_empty() && (beside.is_empty() || kept.is_some()) {
            return Err(kept.unwrap_or(Kept::Small));
        }
        beside.iter().for_each(|program| all.add(&program.survey));
        Ok(Self { parts, beside, all })
    }
}

/// The bytes of all of "output" that may go.
pub fn bytes(output: &Output, deadline: Option<Instant>) -> Result<Bytes, Kept> {
    Contents::read(output, deadline).map(|contents| contents.all.bytes())
}

/// The name the part "name" has now.
fn moved_name(name: &str, parts: &[Part]) -> String {
    parts
        .iter()
        .find(|part| part.path.ends_with(name))
        .and_then(|part| part.aside.file_name()?.to_str())
        .unwrap_or(name)
        .to_owned()
}

fn put_back(parts: &[Part]) {
    for part in parts {
        // A build may have made the folder again meanwhile: never over it.
        let free = fs::symlink_metadata(&part.path).is_err();
        if !free || fs::rename(&part.aside, &part.path).is_err() {
            tracing::warn!(
                "build output moved aside could not go back; a later cleanup removes it"
            );
        }
    }
}

/// What a removal did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub freed: u64,
    /// Why some of it is still there under a private name; the next pass takes it.
    pub rest: Option<Kept>,
}

impl Removal<'_> {
    fn unused(&self, own: &[PathBuf]) -> Result<(), Kept> {
        let holders = (self.holders)().ok_or(Kept::UseUnknown)?;
        match holder_within(&holders, self.worktree, own) {
            Some(_) => Err(Kept::InUse),
            None => Ok(()),
        }
    }

    /// Moves the parts to private names while a build or a run would wait, calls "moved", and only
    /// then deletes them: deleting can take minutes, and nothing finds them by name any more.
    pub fn run(&self, moved: impl FnOnce()) -> Result<Removed, Kept> {
        let folder = &self.output.folder;
        let locks = Locks::take(folder)?;
        let own = locks.paths();
        self.unused(&own)?;
        // The way to it is still made of real folders.
        if fs::canonicalize(folder).ok().as_ref() != Some(folder)
            || newest_change(self.output) != Some(self.planned)
        {
            return Err(Kept::Changed);
        }
        let Contents { parts, beside, all } = Contents::read(self.output, None)?;
        if all.bytes().holds < self.at_least && self.output.leftovers.is_empty() {
            return Err(Kept::Small);
        }
        if (self.stop)() {
            return Err(Kept::Stopped);
        }
        for at in 0..parts.len() {
            if let Err(error) = fs::rename(&parts[at].path, &parts[at].aside) {
                put_back(&parts[..at]);
                return Err(Kept::Failed(error.to_string()));
            }
        }
        // Reading it took a while: a build may have come and gone since.
        let now = Output {
            parts: self
                .output
                .parts
                .iter()
                .map(|name| moved_name(name, &parts))
                .collect(),
            ..self.output.clone()
        };
        let unused = self.unused(&own);
        let is_same = newest_change(&now) == Some(self.planned);
        if let Err(why) = unused.and(if is_same { Ok(()) } else { Err(Kept::Changed) }) {
            put_back(&parts);
            return Err(why);
        }
        let mut freed = Survey::default();
        // Programs in the profile folder: Cargo puts them there again. Still under its locks, so
        // none of them can be a new build's.
        for program in beside {
            let same = fs::symlink_metadata(&program.path).is_ok_and(|meta| {
                let (device, inode, _) = identity(&meta);
                meta.is_file() && (device, inode) == program.key
            });
            if same && fs::remove_file(&program.path).is_ok() {
                freed.add(&program.survey);
            }
        }
        drop(locks);
        moved();
        let mut rest = None;
        for part in &parts {
            if (self.stop)() {
                rest = Some(Kept::Stopped);
                break;
            }
            match safe_remove_dir_all(&part.aside, Some(self.worktree)) {
                Ok(()) => freed.add(&part.survey),
                Err(error) => rest = Some(Kept::Failed(error.to_string())),
            }
        }
        Ok(Removed {
            freed: freed.bytes().frees,
            rest,
        })
    }
}
