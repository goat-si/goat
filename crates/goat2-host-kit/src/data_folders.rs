//! Which folders a fenced agent must not reach through the host, and opening files outside them.
//!
//! The Vault fence hides GOAT's data folders from an agent, but the host can still open them. Before the host
//! opens, makes or replaces a file for a fenced agent, [DataFolderGuard] checks where that file really lies.
//! Folders are compared by what they are, not by their names, so another spelling, a link or a second mount of
//! the same folder is recognised. Files are opened once, relative to held folders ([crate::anchored]), and used
//! through that handle, so swapping a folder for a link after a check changes nothing.
//!
//! System folders such as `/dev` and `/proc` are refused whole, because names in them can stand for files the
//! host has open and for the memory and environment of other processes.
//!
//! With no folders to guard ([GuardedFolders::default]) only the handling of files applies: they are opened once
//! and no link is followed.
//!
//! Limits: a folder inside a data folder that is itself mounted elsewhere is not recognised there. A second
//! name (hard link) of a file in a data folder is not either. The fence refuses to start a session when a
//! secret has one. A file system that a program serves, such as FUSE or a network share of this machine, can
//! show a data folder under numbers of its own, and is not recognised.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_engine_api::vault_fence::FolderList;

use crate::anchored::{Entry, EntryKind, HeldFolder, PlaceId, Stamp, plain_names};
#[cfg(unix)]
use crate::held_tree::HeldTree;

#[path = "data_folders_system.rs"]
mod system;
use system::SystemFolders;
#[path = "data_folders_git.rs"]
mod git;
#[path = "data_folders_list.rs"]
mod list;
pub use list::{ListedEntry, SkipList};

/// Subfolders of a data folder in which people and agents work, and how many levels below them that starts:
/// `worktrees/<project>/<worktree>`, `projects/<project>` and `repos/<host>/<owner>/<repository>`, which are GOAT's own
/// copies of repositories. Git's own folders of managed worktrees lie in those. An owner can be several folders deep, and
/// then the third level is one of them.
const WORK_FOLDERS: [(&str, usize); 3] = [("worktrees", 2), ("projects", 1), ("repos", 3)];

/// Most links followed for one protected path, as in the kernel.
const MAX_LINKS: usize = 40;

/// The folders to guard, as absolute paths.
#[derive(Debug, Clone, Default)]
pub struct GuardedFolders {
    /// Data folders that must exist, such as the running host's own. A missing one refuses everything.
    pub required: Vec<PathBuf>,
    /// Data folders that may be missing, such as those of the other release channels. Nobody can make one.
    pub optional: Vec<PathBuf>,
    /// Folders and files that are read but never written, such as the installation. They may be missing, and
    /// nobody can make one then.
    pub read_only: Vec<PathBuf>,
}

/// What the fence hides, as the guard needs it. Both the list and this crate's guard are used far above, and this crate may
/// depend on `goat2-engine-api`, which lies in the layer below. The other direction is not allowed.
///
/// The guard finds the work folders by their names in the data folders. So a list that names another one opens nothing.
impl From<FolderList> for GuardedFolders {
    fn from(list: FolderList) -> Self {
        let FolderList {
            private,
            worktrees: _,
            projects: _,
            repositories: _,
            read_only,
            is_incomplete: _,
        } = list;
        let mut private = private.into_iter();
        Self {
            // The running host's own comes first.
            required: private.next().into_iter().collect(),
            optional: private.collect(),
            read_only,
        }
    }
}

/// What a file is opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    /// Make a file that does not exist yet, and the folders above it.
    Create,
    /// Replace a file, or make it and the folders above it.
    Replace,
}

impl Access {
    fn writes(self) -> bool {
        self != Self::Read
    }
}

/// Why a folder or file was refused. The texts name no path.
#[derive(Debug, thiserror::Error)]
pub enum FolderRefusal {
    #[error("the path is not usable here")]
    BadPath,
    #[error("the file or folder does not exist")]
    Missing,
    #[error("the path is in GOAT's data folder")]
    InDataFolder,
    #[error("the path belongs to GOAT's installation or runs at sign-in, so it cannot be changed")]
    ReadOnly,
    #[error(
        "the path is in a system folder such as /dev or /proc, which holds no files to work on"
    )]
    SystemFolder,
    #[error("the path leads through a link, which is not followed")]
    Link,
    #[error("the path is not a regular file")]
    NotAFile,
    #[error("the path is not a folder")]
    NotAFolder,
    #[error("the .git file does not lead to this work tree's own folder in its repository")]
    NotItsGitFolder,
    #[error("the file exists already")]
    Exists,
    #[error("the file or its folder changed in the meantime")]
    Changed,
    /// The file is in place.
    #[error("the file was saved, but the disk did not confirm it: {0}")]
    NotConfirmed(#[source] io::Error),
    #[error("the path could not be checked or used: {0}")]
    Io(#[from] io::Error),
}

type Checked<T> = Result<T, FolderRefusal>;

/// See the module's text. A guard looks at the file system again for every file, so it can be kept.
#[derive(Debug, Clone)]
pub struct DataFolderGuard {
    folders: GuardedFolders,
    /// What was there when the guard was made. It stays guarded when it is moved.
    first: Known,
}

/// A folder that was checked and is held open.
#[derive(Debug, Clone)]
pub struct CheckedRoot {
    path: PathBuf,
    folder: Arc<HeldFolder>,
    /// It is a managed worktree, a project or a repository in a data folder.
    is_work: bool,
}

impl CheckedRoot {
    /// The path without links. [DataFolderGuard::open_checked] takes this one.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl DataFolderGuard {
    pub fn new(folders: GuardedFolders) -> Checked<Self> {
        let all = (folders.required.iter()).chain(&folders.optional);
        if all
            .chain(&folders.read_only)
            .any(|path| !path.is_absolute())
        {
            return Err(FolderRefusal::BadPath);
        }
        let mut guard = Self {
            folders,
            first: Known::default(),
        };
        guard.first = guard.look()?;
        Ok(guard)
    }

    /// Check and hold the folder an agent wants to work in. Links on the way are followed. Refused when it is a
    /// data folder or lies in one, unless it is a managed worktree, a project or a repository, or lies in one of those.
    pub fn check_root(&self, root: &Path) -> Checked<CheckedRoot> {
        if !root.is_absolute() {
            return Err(FolderRefusal::BadPath);
        }
        let real = std::fs::canonicalize(root).map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => FolderRefusal::Missing,
            io::ErrorKind::NotADirectory => FolderRefusal::NotAFolder,
            _ => FolderRefusal::Io(err),
        })?;
        self.hold_root(&real)
    }

    /// Open the file `relative` below `root`. No link is followed, not even above the root, so `root` must be a path
    /// without links, such as [CheckedRoot::path]. A folder that became a link since that check is refused.
    pub fn open_checked(
        &self,
        root: &Path,
        relative: &Path,
        access: Access,
    ) -> Checked<CheckedFile<'_>> {
        self.open_in(&self.hold_root(root)?, relative, access)
    }

    /// [Self::open_checked] below a root that is still held from its check.
    pub fn open_in(
        &self,
        root: &CheckedRoot,
        relative: &Path,
        access: Access,
    ) -> Checked<CheckedFile<'_>> {
        self.open_with_policy(root, relative, access, false)
    }

    /// Stage a new private file under an existing directory. Keep the entire
    /// chain anchored to the admitted root for the commit-time recheck.
    /// Windows files inherit the destination directory's ACL.
    pub fn create_private(&self, root: &Path, relative: &Path) -> Checked<CheckedFile<'_>> {
        self.open_with_policy(&self.hold_root(root)?, relative, Access::Create, true)
    }

    fn open_with_policy(
        &self,
        root: &CheckedRoot,
        relative: &Path,
        access: Access,
        private: bool,
    ) -> Checked<CheckedFile<'_>> {
        let mut folders = plain_names(relative).ok_or(FolderRefusal::BadPath)?;
        let name = folders.pop().ok_or(FolderRefusal::BadPath)?;
        let mut known = self.look()?;
        known.check_folder(root, &root.folder, access)?;
        let mut folder = Arc::clone(&root.folder);
        for step in &folders {
            let next = match known.system.step(&folder, step) {
                Err(FolderRefusal::Missing) if access.writes() && !private => {
                    known = self.look()?;
                    known.check_folder(root, &folder, access)?;
                    known.check_free_name(&folder, step)?;
                    match folder.make_child(step) {
                        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => {
                            return Err(err.into());
                        }
                        _ => {}
                    }
                    // The new folder can be one that is guarded.
                    known = self.look()?;
                    known.system.step(&folder, step)?
                }
                next => next?,
            };
            // Checked at every step, so that an answer about a name in a hidden folder is never given.
            known.check_step(&next.id()?, access)?;
            folder = Arc::new(next);
        }
        known.check_folder(root, &folder, access)?;

        let found = folder.entry(&name)?;
        if let Some(entry) = &found {
            match entry.kind {
                EntryKind::Link => return Err(FolderRefusal::Link),
                EntryKind::File => known.check_step(&entry.id, access)?,
                EntryKind::Folder | EntryKind::Other => return Err(FolderRefusal::NotAFile),
            }
        }
        let place = FilePlace {
            guard: self,
            root: root.clone(),
            folders,
            folder,
            name,
        };
        match (access, found) {
            (Access::Read, None) => Err(FolderRefusal::Missing),
            (Access::Read, Some(entry)) => Ok(CheckedFile {
                file: place.open(&known, &entry, access)?,
                pending: None,
            }),
            (Access::Create, Some(_)) => Err(FolderRefusal::Exists),
            (Access::Create, None) => place.stage(None, FolderRefusal::Exists, private),
            (Access::Replace, None) => place.stage(None, FolderRefusal::Changed, false),
            (Access::Replace, Some(entry)) => {
                let old = place.open(&known, &entry, access)?;
                if old.metadata()?.permissions().readonly() {
                    return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
                }
                place.stage(Some(old), FolderRefusal::Changed, true)
            }
        }
    }

    /// Hold `path`, which must be absolute and without links.
    fn hold_root(&self, path: &Path) -> Checked<CheckedRoot> {
        if !path.is_absolute() {
            return Err(FolderRefusal::BadPath);
        }
        let system = self.system_folders()?;
        let mut folder = HeldFolder::top_of(path)?;
        let below_top = path
            .components()
            .skip_while(|part| {
                use std::path::Component::{Prefix, RootDir};
                matches!(part, Prefix(_) | RootDir)
            })
            .collect::<PathBuf>();
        for step in plain_names(&below_top).ok_or(FolderRefusal::BadPath)? {
            // Checked at every step, because a name in a system folder can lead out of it again.
            folder = system.step(&folder, &step)?;
        }
        let place = self.look()?.place(&folder.levels()?);
        if place == Place::Private {
            return Err(FolderRefusal::InDataFolder);
        }
        Ok(CheckedRoot {
            path: path.to_path_buf(),
            folder: Arc::new(folder),
            is_work: place == Place::Work,
        })
    }

    /// The system folders as they are now. None are refused when there is nothing to guard.
    fn system_folders(&self) -> io::Result<SystemFolders> {
        let GuardedFolders {
            required,
            optional,
            read_only,
        } = &self.folders;
        if required.is_empty() && optional.is_empty() && read_only.is_empty() {
            return Ok(SystemFolders::default());
        }
        SystemFolders::look()
    }

    /// [Self::check_root] for a folder in which GOAT changes or removes whatever an agent named, however deep. It may not lie in
    /// something that agents cannot change, and what is guarded below it stays closed.
    #[cfg(unix)]
    pub fn check_tree(&self, root: &Path) -> Checked<HeldTree> {
        let root = self.check_root(root)?;
        let known = self.look()?;
        if (root.folder.levels()?.iter()).any(|id| known.read_only.contains(id)) {
            return Err(FolderRefusal::ReadOnly);
        }
        let mut above = Above::default();
        let data = (self.folders.required.iter()).chain(&self.folders.optional);
        for path in data.chain(&self.folders.read_only) {
            above.add(path)?;
        }
        let mut closed = above.ids;
        closed.extend(known.data);
        closed.extend(known.read_only);
        let folder = HeldFolder::at(&root.path)?;
        if folder.id()? != root.folder.id()? {
            return Err(FolderRefusal::Changed);
        }
        Ok(HeldTree::new(folder, Arc::new(closed))?)
    }

    /// Find the guarded folders as they are now, together with those found first.
    fn look(&self) -> Checked<Known> {
        let mut known = Known {
            free: Vec::new(),
            system: self.system_folders()?,
            ..self.first.clone()
        };
        for path in &self.folders.required {
            match find(path, MAX_LINKS)? {
                Found::At(id) => known.add_data_folder(path, id)?,
                Found::Free(_) | Found::Nowhere => return Err(FolderRefusal::Missing),
            }
        }
        for path in &self.folders.optional {
            match find(path, MAX_LINKS)? {
                Found::At(id) => known.add_data_folder(path, id)?,
                Found::Free(name) => known.free.push((name, Guarded::Data)),
                Found::Nowhere => {}
            }
        }
        for path in &self.folders.read_only {
            match find(path, MAX_LINKS)? {
                Found::At(id) => {
                    known.read_only.insert(id);
                }
                Found::Free(name) => known.free.push((name, Guarded::ReadOnly)),
                Found::Nowhere => {}
            }
        }
        Ok(known)
    }
}

/// The folders above some paths. Links are followed one at a time, because whoever changes a folder with one of them changes where
/// the path leads. Of a path that does not exist yet, the folders that exist count.
#[cfg(unix)]
#[derive(Default)]
struct Above {
    ids: HashSet<PlaceId>,
    seen: HashSet<PathBuf>,
}

#[cfg(unix)]
impl Above {
    fn add(&mut self, path: &Path) -> io::Result<()> {
        use std::path::Component;

        let steps = |path: &Path| -> Vec<OsString> {
            let steps = path.components().rev().filter_map(|step| match step {
                Component::Normal(name) => Some(name.to_os_string()),
                Component::ParentDir => Some("..".into()),
                _ => None,
            });
            steps.collect()
        };
        let mut at = PathBuf::from("/");
        // The next one is the last.
        let mut left = steps(path);
        let mut links = 0;
        while let Some(name) = left.pop() {
            if name == ".." {
                at.pop();
                continue;
            }
            if self.seen.insert(at.clone()) {
                self.ids.insert(PlaceId::of(&at)?);
            }
            let next = at.join(&name);
            let is_link = match next.symlink_metadata() {
                Ok(meta) => meta.is_symlink(),
                Err(err) if is_missing(&err) => return Ok(()),
                Err(err) => return Err(err),
            };
            if !is_link {
                at = next;
                continue;
            }
            links += 1;
            if links > MAX_LINKS {
                return Err(io::Error::other("too many links"));
            }
            let target = std::fs::read_link(&next)?;
            if target.is_absolute() {
                at = PathBuf::from("/");
            }
            left.extend(steps(&target));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
enum Guarded {
    Data,
    ReadOnly,
}

impl Guarded {
    fn refusal(self) -> FolderRefusal {
        match self {
            Self::Data => FolderRefusal::InDataFolder,
            Self::ReadOnly => FolderRefusal::ReadOnly,
        }
    }
}

/// A name nobody has taken in a folder that exists.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FreeName {
    folder: PlaceId,
    name: String,
}

impl FreeName {
    fn new(folder: PlaceId, name: &OsStr) -> Self {
        Self {
            folder,
            name: fold(name),
        }
    }
}

/// Names that are equal on a file system that ignores case are equal here. Going through upper case also catches
/// letters such as `ſ` and `ﬁ`, which APFS takes for `s` and `fi`. Other file systems lose a few names nobody uses.
fn fold(name: &OsStr) -> String {
    let lower = name.to_string_lossy().to_lowercase();
    lower.to_uppercase().to_lowercase()
}

/// A subfolder of a data folder in which work is allowed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkFolder {
    id: PlaceId,
    /// How many levels below it work starts.
    depth: usize,
    /// The data folder it lies in. None when it is a link, because it then lies elsewhere.
    data_folder: Option<PlaceId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Outside,
    /// In a managed worktree, a project or a repository of a data folder.
    Work,
    Private,
}

/// The guarded folders at one moment.
#[derive(Debug, Clone, Default)]
struct Known {
    data: HashSet<PlaceId>,
    work: Vec<WorkFolder>,
    read_only: HashSet<PlaceId>,
    /// Guarded paths that do not exist.
    free: Vec<(FreeName, Guarded)>,
    system: SystemFolders,
}

impl Known {
    fn add_data_folder(&mut self, path: &Path, id: PlaceId) -> Checked<()> {
        for (name, depth) in WORK_FOLDERS {
            let path = path.join(name);
            let is_link = match path.symlink_metadata() {
                Ok(meta) => meta.is_symlink(),
                Err(err) if is_missing(&err) => continue,
                Err(err) => return Err(err.into()),
            };
            let work = match PlaceId::of(&path) {
                Ok(work) => work,
                Err(err) if is_missing(&err) => continue,
                Err(err) => return Err(err.into()),
            };
            let folder = WorkFolder {
                id: work,
                depth,
                data_folder: (!is_link).then(|| id.clone()),
            };
            if !self.work.contains(&folder) {
                self.work.push(folder);
            }
        }
        self.data.insert(id);
        Ok(())
    }

    /// Where a folder lies. `levels` are the folder and all folders above it.
    fn place(&self, levels: &[PlaceId]) -> Place {
        let mut place = Place::Outside;
        // Levels are counted from here. It moves up with every data folder that was left behind.
        let mut start = 0;
        let mut at = 0;
        while let Some(id) = levels.get(at) {
            if self.data.contains(id) {
                return Place::Private;
            }
            let above = levels.get(at + 1);
            let mut is_in_data_folder = false;
            let mut is_work_folder = false;
            for work in self.work.iter().filter(|work| work.id == *id) {
                if at - start < work.depth {
                    return Place::Private;
                }
                is_work_folder = true;
                is_in_data_folder |=
                    work.data_folder.is_some() && work.data_folder.as_ref() == above;
            }
            if is_work_folder {
                place = Place::Work;
            }
            at += 1;
            if is_in_data_folder {
                // Its own data folder does not count. That one can lie in another data folder, which does:
                // otherwise a data folder that is a link into another one would open parts of it.
                start = at;
                at += 1;
            }
        }
        place
    }

    /// Refuse a file or folder that was reached by one step from a checked folder.
    fn check_step(&self, id: &PlaceId, access: Access) -> Checked<()> {
        if self.data.contains(id) || self.work.iter().any(|work| work.id == *id) {
            return Err(FolderRefusal::InDataFolder);
        }
        if access.writes() && self.read_only.contains(id) {
            return Err(FolderRefusal::ReadOnly);
        }
        Ok(())
    }

    /// Refuse a folder below `root` by where it lies now.
    fn check_folder(&self, root: &CheckedRoot, folder: &HeldFolder, access: Access) -> Checked<()> {
        let levels = folder.levels()?;
        self.system.check_folder(folder, &levels)?;
        match self.place(&levels) {
            Place::Outside => {}
            Place::Work if root.is_work => {}
            Place::Work | Place::Private => return Err(FolderRefusal::InDataFolder),
        }
        if !levels.contains(&root.folder.id()?) {
            return Err(FolderRefusal::Changed);
        }
        if access.writes() && levels.iter().any(|id| self.read_only.contains(id)) {
            return Err(FolderRefusal::ReadOnly);
        }
        Ok(())
    }

    /// Refuse to make `name` when it would become a guarded path.
    fn check_free_name(&self, folder: &HeldFolder, name: &OsStr) -> Checked<()> {
        let wanted = FreeName::new(folder.id()?, name);
        match self.free.iter().find(|(free, _)| *free == wanted) {
            Some((_, guarded)) => Err(guarded.refusal()),
            None => Ok(()),
        }
    }
}

fn is_missing(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// What a guarded path leads to.
enum Found {
    At(PlaceId),
    /// Nothing, but one new name would change that.
    Free(FreeName),
    /// Nothing, and several folders are missing. The next look sees when one of them is made.
    Nowhere,
}

/// Find `path` through links. A link to something missing leads to the name that is missing.
fn find(path: &Path, links: usize) -> io::Result<Found> {
    match PlaceId::of(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        id => return Ok(Found::At(id?)),
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(Found::Nowhere);
    };
    match std::fs::read_link(path) {
        Ok(target) => match links.checked_sub(1) {
            Some(links) => find(&parent.join(target), links),
            None => Err(io::Error::other("too many links")),
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => match PlaceId::of(parent) {
            Ok(folder) => Ok(Found::Free(FreeName::new(folder, name))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Found::Nowhere),
            Err(err) => Err(err),
        },
        // It was made just now, or it cannot be read.
        Err(_) => PlaceId::of(path).map(Found::At),
    }
}

/// The folder `name` in `folder`.
fn child(folder: &HeldFolder, name: &OsStr) -> Checked<HeldFolder> {
    let next = folder.child(name).map_err(|err| match folder.entry(name) {
        Ok(None) => FolderRefusal::Missing,
        Ok(Some(entry)) if entry.kind == EntryKind::Link => FolderRefusal::Link,
        Ok(Some(entry)) if entry.kind != EntryKind::Folder => FolderRefusal::NotAFolder,
        _ => FolderRefusal::Io(err),
    })?;
    #[cfg(test)]
    between::run(between::Moment::AfterFolderOpen, name);
    Ok(next)
}

/// A name in a checked folder.
#[derive(Debug)]
struct FilePlace<'g> {
    guard: &'g DataFolderGuard,
    root: CheckedRoot,
    /// The names from the root to `folder`.
    folders: Vec<OsString>,
    folder: Arc<HeldFolder>,
    name: OsString,
}

impl<'g> FilePlace<'g> {
    /// Open the file that was found as `entry` and check what was opened.
    fn open(&self, known: &Known, entry: &Entry, access: Access) -> Checked<File> {
        #[cfg(test)]
        between::run(between::Moment::BeforeFileOpen, &self.name);
        let file = self.folder.open_file(&self.name).map_err(|err| {
            match self.folder.entry(&self.name) {
                Ok(None) => FolderRefusal::Missing,
                Ok(Some(entry)) if entry.kind == EntryKind::Link => FolderRefusal::Link,
                _ => FolderRefusal::Io(err),
            }
        })?;
        if !file.metadata()?.is_file() {
            return Err(FolderRefusal::NotAFile);
        }
        known.system.check_file(&file, entry)?;
        known.check_step(&PlaceId::of_file(&file)?, access)?;
        Ok(file)
    }

    /// Make the file that will take the name.
    fn stage(
        self,
        old: Option<File>,
        taken: FolderRefusal,
        private: bool,
    ) -> Checked<CheckedFile<'g>> {
        let known = self.guard.look()?;
        if old.is_none() {
            known.check_free_name(&self.folder, &self.name)?;
        }
        let old = match old {
            Some(file) => Some((Stamp::of(&file)?, file)),
            None => None,
        };
        // Short, so that it fits whatever the length of the name.
        let name = OsString::from(format!(".goat-tmp-{}", uuid::Uuid::new_v4().simple()));
        let file = self.folder.create_new(&name, private)?;
        Ok(CheckedFile {
            pending: Some(Pending {
                staged: Staged {
                    stamp: Stamp::of(&file)?,
                    folder: Arc::clone(&self.folder),
                    name,
                },
                place: self,
                old,
                taken,
            }),
            file,
        })
    }

    /// Check again, right before the file gets its name. Much time can have passed since it was opened.
    fn check_again(&self, access: Access) -> Checked<Known> {
        let known = self.guard.look()?;
        known.check_folder(&self.root, &self.folder, access)?;
        // The way from the root must still lead to this folder, or the file would appear elsewhere.
        let mut now = Arc::clone(&self.root.folder);
        for step in &self.folders {
            now = Arc::new(
                known
                    .system
                    .step(&now, step)
                    .map_err(|refusal| match refusal {
                        FolderRefusal::Io(err) => FolderRefusal::Io(err),
                        _ => FolderRefusal::Changed,
                    })?,
            );
        }
        if now.id()? != self.folder.id()? {
            return Err(FolderRefusal::Changed);
        }
        Ok(known)
    }
}

/// A new file under a name of its own, which is removed unless the file was given its final name.
#[derive(Debug)]
struct Staged {
    folder: Arc<HeldFolder>,
    name: OsString,
    stamp: Stamp,
}

impl Staged {
    /// Whether `name` is this file.
    fn is_at(&self, name: &OsStr) -> io::Result<bool> {
        Ok((self.folder.entry(name)?).is_some_and(|entry| {
            entry.kind == EntryKind::File && entry.stamp.is_same_file(&self.stamp)
        }))
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if self.is_at(&self.name).unwrap_or(false)
            && let Err(err) = self.folder.remove(&self.name)
        {
            tracing::warn!("an unfinished file could not be removed: {err}");
        }
    }
}

#[derive(Debug)]
struct Pending<'g> {
    place: FilePlace<'g>,
    staged: Staged,
    /// The file to replace, as it was when it was opened.
    old: Option<(Stamp, File)>,
    /// What to answer when someone else takes the free name first.
    taken: FolderRefusal,
}

/// A file outside all guarded folders. One opened for writing is a new file beside the final name, which
/// [Self::commit] gives it. Without that, nothing is left behind.
#[derive(Debug)]
#[must_use]
pub struct CheckedFile<'g> {
    /// Before `pending`, so that it is closed when the unfinished file is removed.
    file: File,
    pending: Option<Pending<'g>>,
}

impl CheckedFile<'_> {
    /// The open file. For writing, it is new and empty.
    pub fn file(&mut self) -> &mut File {
        &mut self.file
    }

    /// The file that will be replaced, open for reading. A caller that expects a certain version checks it here:
    /// [Self::commit] refuses when the file changed after it was opened.
    pub fn existing(&mut self) -> Option<&mut File> {
        let old = self.pending.as_mut()?.old.as_mut()?;
        Some(&mut old.1)
    }

    /// The open file alone. What was opened for writing and not committed is removed.
    pub fn into_file(self) -> File {
        self.file
    }

    /// Give a written file its name, in one step. A file opened for reading needs nothing.
    pub fn commit(self) -> Checked<()> {
        let Self { file, pending } = self;
        let Some(pending) = pending else {
            return Ok(());
        };
        let Pending {
            place,
            staged,
            old,
            taken,
        } = pending;
        if let Some((_, old)) = &old {
            file.set_permissions(old.metadata()?.permissions())?;
        }
        crate::durable_fs::sync_file_durable(&file)?;
        // Windows cannot rename over an open file.
        drop(file);
        let old = old.map(|(stamp, _)| stamp);

        let known = place.check_again(Access::Replace)?;
        let (folder, name) = (&place.folder, &place.name);
        if !staged.is_at(&staged.name)? {
            return Err(FolderRefusal::Changed);
        }
        match old {
            None => {
                known.check_free_name(folder, name)?;
                folder.publish_new(&staged.name, name).map_err(|err| {
                    if err.kind() == io::ErrorKind::AlreadyExists {
                        taken
                    } else {
                        err.into()
                    }
                })?;
            }
            Some(old) => {
                let is_old = |entry: Option<crate::anchored::Entry>| {
                    entry.is_some_and(|entry| entry.kind == EntryKind::File && entry.stamp == old)
                };
                let now = folder.entry(name)?;
                if let Some(entry) = &now {
                    known.check_step(&entry.id, Access::Replace)?;
                }
                if !is_old(now) {
                    return Err(FolderRefusal::Changed);
                }
                #[cfg(test)]
                between::run(between::Moment::BeforeExchange, name);
                match folder.exchange(&staged.name, name) {
                    Ok(()) => {
                        // Another writer can have been faster than the check above. It gets its file back.
                        if !is_old(folder.entry(&staged.name)?) {
                            folder.exchange(&staged.name, name)?;
                            return Err(FolderRefusal::Changed);
                        }
                        // The new file is in place, so this is not a failed save.
                        if let Err(err) = folder.remove(&staged.name) {
                            tracing::warn!("a replaced file could not be removed: {err}");
                        }
                    }
                    // Another writer can then lose a file it saved since the check above.
                    Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                        folder.rename_over(&staged.name, name)?;
                    }
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {
                        return Err(FolderRefusal::Changed);
                    }
                    Err(err) => return Err(err.into()),
                }
            }
        }
        // Windows gives a new file the age of the one it replaced, so this says nothing there.
        if cfg!(unix) && !staged.is_at(name)? {
            return Err(FolderRefusal::Changed);
        }
        folder.sync().map_err(FolderRefusal::NotConfirmed)
    }
}

/// Lets a test act as another writer at a moment that it could not hit from outside.
#[cfg(test)]
mod between {
    use std::cell::RefCell;
    use std::ffi::OsStr;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Moment {
        AfterFolderOpen,
        BeforeFileOpen,
        BeforeExchange,
    }

    type Step = (Moment, &'static str, Box<dyn FnOnce()>);

    thread_local! {
        static STEP: RefCell<Option<Step>> = const { RefCell::new(None) };
    }

    // The tests that need it make links.
    #[cfg_attr(not(unix), allow(dead_code))]
    /// Run `step` once, when `moment` comes for the file or folder `name`.
    pub fn set(moment: Moment, name: &'static str, step: impl FnOnce() + 'static) {
        STEP.with(|slot| *slot.borrow_mut() = Some((moment, name, Box::new(step))));
    }

    pub fn run(moment: Moment, name: &OsStr) {
        let is_now = |step: &mut Step| step.0 == moment && name == step.1;
        if let Some((_, _, step)) = STEP.with(|slot| slot.borrow_mut().take_if(is_now)) {
            step();
        }
    }
}

#[cfg(test)]
#[path = "data_folders_tests.rs"]
mod tests;
