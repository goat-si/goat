//! Removing the parts of one [Output]: under the tool's own locks, only while nothing uses the
//! worktree, moved aside and checked again before anything is deleted. Whatever cannot be told keeps
//! the part. Blocking: call it from "spawn_blocking", with the worktree's lease held.

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use goat2_host_core::diagnostics::reclaim::{Holder, holder_within};
use goat2_host_kit::safe_delete::safe_remove_dir_all;

use super::producers::{ASIDE_PREFIX, FINGERPRINT, Output, newest_change};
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

/// A file with several names: how many there are, how many were seen here, and its bytes.
#[derive(Debug, Clone, Copy)]
struct Link {
    names: u64,
    seen: u64,
    bytes: u64,
}

/// What some folders hold: what deleting all of them frees.
#[derive(Debug, Clone, Default)]
pub struct Survey {
    single: u64,
    links: HashMap<(u64, u64), Link>,
}

impl Survey {
    /// A file with a name elsewhere (a compiler cache, another folder) stays on disk, so it counts
    /// only once every name of it is among these folders.
    pub fn frees(&self) -> u64 {
        self.links
            .values()
            .filter(|link| link.seen >= link.names)
            .fold(self.single, |sum, link| sum.saturating_add(link.bytes))
    }

    fn add(&mut self, other: &Self) {
        self.single = self.single.saturating_add(other.single);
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

/// Reads "root" completely, never through a link.
pub fn survey(root: &Path, deadline: Option<Instant>) -> Result<Survey, Kept> {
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
            let (on, inode, names) = identity(&meta);
            if on != device {
                return Err(Kept::Holds("another file system"));
            }
            if name == ".git" {
                return Err(Kept::Holds("a git repository"));
            }
            let path = entry.path();
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if is_database(&name) {
                    return Err(Kept::Holds("a database file"));
                }
                let bytes = disk_usage::file_bytes(&path, &meta);
                if names > 1 {
                    let link = found.links.entry((on, inode)).or_insert(Link {
                        names,
                        seen: 0,
                        bytes,
                    });
                    link.seen += 1;
                } else {
                    found.single = found.single.saturating_add(bytes);
                }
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
    /// Stay when less than this would be freed.
    pub at_least: u64,
    pub holders: &'a dyn Fn() -> Option<Vec<Holder>>,
    pub stop: &'a dyn Fn() -> bool,
}

struct Part {
    path: PathBuf,
    aside: PathBuf,
    survey: Survey,
}

/// Files beside the parts that are the same file as one in them (Cargo links the finished program
/// there): they go too, or its bytes would stay.
fn linked_beside(folder: &Path, parts: &Survey) -> Vec<(PathBuf, (u64, u64), Link)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let (device, inode, _) = identity(&meta);
        if let Some(link) = parts.links.get(&(device, inode))
            && meta.is_file()
        {
            found.push((entry.path(), (device, inode), Link { seen: 1, ..*link }));
        }
    }
    found
}

/// Everything of an output that may go.
struct Contents {
    parts: Vec<Part>,
    beside: Vec<(PathBuf, (u64, u64), Link)>,
    all: Survey,
}

impl Contents {
    fn read(output: &Output, deadline: Option<Instant>) -> Result<Self, Kept> {
        let folder = &output.folder;
        let mut parts = Vec::new();
        let mut kept = None;
        for name in output.parts.iter().chain(&output.leftovers) {
            let path = folder.join(name);
            match survey(&path, deadline) {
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
        if parts.is_empty() {
            return Err(kept.unwrap_or(Kept::Small));
        }
        let mut all = Survey::default();
        parts.iter().for_each(|part| all.add(&part.survey));
        let beside = linked_beside(folder, &all);
        for (_, key, link) in &beside {
            all.add(&Survey {
                single: 0,
                links: HashMap::from([(*key, *link)]),
            });
        }
        Ok(Self { parts, beside, all })
    }
}

/// The bytes removing "output" would free.
pub fn frees(output: &Output, deadline: Option<Instant>) -> Result<u64, Kept> {
    Contents::read(output, deadline).map(|contents| contents.all.frees())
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
        if all.frees() < self.at_least && self.output.leftovers.is_empty() {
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
        if let Err(why) = self.unused(&own) {
            put_back(&parts);
            return Err(why);
        }
        let mut freed = Survey::default();
        // Second names in the profile folder: Cargo links them again. Still under its locks, so
        // none of them can be a new build's.
        for (path, key, link) in beside {
            let same = fs::symlink_metadata(&path).is_ok_and(|meta| {
                let (device, inode, _) = identity(&meta);
                meta.is_file() && (device, inode) == key
            });
            if same && fs::remove_file(&path).is_ok() {
                freed.add(&Survey {
                    single: 0,
                    links: HashMap::from([(key, link)]),
                });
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
            freed: freed.frees(),
            rest,
        })
    }
}
