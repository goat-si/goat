//! The files that GOAT opens, lists or writes for a fenced agent.
//!
//! GOAT's own tools run outside the Vault fence, so they could open for an agent what the fence hides from it. A tool asks
//! [FencedCaller::of] once per call. None means that nobody is held back and the tool works as it does without the
//! fence. Otherwise it uses [FencedFiles], which asks the guard of [crate::data_folders] for every file.
//!
//! The guard follows no link, so links are followed here first, by reading them, and the guard then opens the path without
//! links once. A link that is exchanged in between makes the guard refuse. No answer says whether a name in a hidden folder
//! exists: a path that enters one is refused before anything in it counts.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

pub use goat2_engine_api::vault_fence::FolderList;
use goat2_engine_api::vault_fence::{HostFence, installed};

use crate::data_folders::{
    Access, CheckedFile, CheckedRoot, DataFolderGuard, FolderRefusal, GuardedFolders, ListedEntry,
    SkipList,
};

/// The reason code of an answer that a [FenceRule] refused.
pub const VAULT_FENCE_REASON: &str = "vault_fence";

/// Most links followed for one path, as in the kernel.
const MAX_LINKS: usize = 40;

/// The rule of the fence that refused a path. The texts name no path and do not say whether something is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum FenceRule {
    DataFolder,
    ReadOnly,
    SystemFolder,
    Link,
    GitFolder,
    NotChecked,
}

impl FenceRule {
    pub fn text(self) -> &'static str {
        match self {
            Self::DataFolder => {
                "the Vault fence refused this path: it is in one of GOAT's data folders"
            }
            Self::ReadOnly => {
                "the Vault fence refused this path: it belongs to GOAT's installation or runs at sign-in, so agents can only read it"
            }
            Self::SystemFolder => {
                "the Vault fence refused this path: it is in a system folder such as /dev or /proc, which holds no files to work on"
            }
            Self::Link => {
                "the Vault fence refused this path: a link on the way to it changed or cannot be followed"
            }
            Self::GitFolder => {
                "the Vault fence refused this path: its git folder does not belong to this work folder"
            }
            Self::NotChecked => {
                "the Vault fence refused this path: GOAT could not check where it leads"
            }
        }
    }

    /// The rule behind a refusal of the guard. None for what an unfenced agent is told as well, such as a missing file.
    pub fn of(refusal: &FolderRefusal) -> Option<Self> {
        match refusal {
            FolderRefusal::InDataFolder => Some(Self::DataFolder),
            FolderRefusal::ReadOnly => Some(Self::ReadOnly),
            FolderRefusal::SystemFolder => Some(Self::SystemFolder),
            FolderRefusal::Link => Some(Self::Link),
            FolderRefusal::NotItsGitFolder => Some(Self::GitFolder),
            FolderRefusal::BadPath
            | FolderRefusal::Missing
            | FolderRefusal::NotAFile
            | FolderRefusal::NotAFolder
            | FolderRefusal::Exists
            | FolderRefusal::Changed
            | FolderRefusal::NotConfirmed(_)
            | FolderRefusal::Io(_) => None,
        }
    }
}

type Checked<T> = Result<T, FolderRefusal>;

/// A caller whose session runs behind the fence. It asks for the folders when it opens files, not before.
#[derive(Clone)]
pub struct FencedCaller(Arc<dyn Fn() -> FolderList + Send + Sync>);

impl std::fmt::Debug for FencedCaller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FencedCaller")
    }
}

/// Two callers are equal when they came from the same question.
impl PartialEq for FencedCaller {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for FencedCaller {}

impl FencedCaller {
    /// None for a thread that is not fenced. Ask on the thread that got the call, and once.
    pub fn of(thread: &str) -> Option<Self> {
        installed()
            .filter(|fence| fence.is_fenced(thread))
            .map(Self::behind)
    }

    /// For work without a caller on files that a fenced agent can have written. None while no fence is installed.
    pub fn any() -> Option<Self> {
        installed().map(Self::behind)
    }

    fn behind(fence: Arc<dyn HostFence>) -> Self {
        Self(Arc::new(move || fence.folders()))
    }

    /// A caller from which exactly these folders are hidden.
    pub fn hiding(folders: FolderList) -> Self {
        Self(Arc::new(move || folders.clone()))
    }

    /// Reads the file system, so call it off the runtime.
    pub fn files(&self) -> Result<FencedFiles, FenceRule> {
        FencedFiles::new((self.0)())
    }

    /// [Self::files] for work without a caller. None when this machine cannot fence anybody, so that nothing is hidden.
    pub fn files_if_any(&self) -> Result<Option<FencedFiles>, FenceRule> {
        let folders = (self.0)();
        if folders.private.is_empty() {
            return Ok(None);
        }
        FencedFiles::new(folders).map(Some)
    }
}

/// The files that git names, such as the index that GOAT copies. An agent can write what git reads those names from, and can
/// lead GOAT to a file that the fence hides from it. So while a fence is installed its guard looks at each, whoever asked.
/// Without a fence these are ordinary file calls. They read the file system, so call them off the runtime.
pub mod named_by_git {
    use std::fs::File;
    use std::io::{Error, ErrorKind, Result};
    use std::path::Path;
    #[cfg(unix)]
    use std::sync::Arc;
    use std::time::SystemTime;

    use super::{FenceRule, FencedCaller, FencedFiles};
    #[cfg(unix)]
    use crate::anchored::HeldFolder;
    use crate::data_folders::FolderRefusal;

    fn files() -> Result<Option<FencedFiles>> {
        let Some(caller) = FencedCaller::any() else {
            return Ok(None);
        };
        caller.files_if_any().map_err(refused)
    }

    fn refused(rule: FenceRule) -> Error {
        Error::new(ErrorKind::PermissionDenied, rule)
    }

    fn error(refusal: FolderRefusal) -> Error {
        match (FenceRule::of(&refusal), refusal) {
            (Some(rule), _) => refused(rule),
            (None, FolderRefusal::Missing) => ErrorKind::NotFound.into(),
            (None, FolderRefusal::Io(error)) => error,
            (None, other) => Error::other(other),
        }
    }

    pub fn open(path: &Path) -> Result<File> {
        match files()? {
            None => File::open(path),
            Some(files) => files.read(path).map_err(error),
        }
    }

    /// Copy the file `from` to GOAT's own `to`. Gives the time at which `from` was changed, read before its content: a file that is
    /// written meanwhile then only gets an earlier time.
    pub fn copy(from: &Path, to: &Path) -> Result<SystemTime> {
        let Some(files) = files()? else {
            let modified = std::fs::metadata(from)?.modified()?;
            std::fs::copy(from, to)?;
            return Ok(modified);
        };
        let mut source = files.read(from).map_err(error)?;
        let modified = source.metadata()?.modified()?;
        std::io::copy(&mut source, &mut File::create(to)?)?;
        Ok(modified)
    }

    /// Hold a folder that agents may write to, before GOAT writes or removes something below it. Refused when that could reach
    /// something hidden, or something that agents cannot change.
    #[cfg(unix)]
    pub fn hold(path: &Path) -> Result<Arc<HeldFolder>> {
        match files()? {
            None => HeldFolder::at(path).map(Arc::new),
            Some(files) => (files.tree(path).map(|root| root.held())).map_err(error),
        }
    }

    /// Refuse a file whose folder is hidden, before GOAT makes, replaces or locks it.
    pub fn check_place(path: &Path) -> Result<()> {
        match (files()?, path.parent()) {
            (None, _) => Ok(()),
            (Some(files), Some(folder)) => files.folder(folder).map(drop).map_err(error),
            (Some(_), None) => Err(ErrorKind::InvalidInput.into()),
        }
    }
}

/// Opens files for one call of a fenced agent.
#[derive(Debug, Clone)]
pub struct FencedFiles {
    guard: DataFolderGuard,
    private: Vec<PathBuf>,
}

impl FencedFiles {
    pub fn new(folders: FolderList) -> Result<Self, FenceRule> {
        let private = folders.private.clone();
        // A fenced agent always has something hidden from it. An empty list would open everything.
        if private.is_empty() {
            return Err(FenceRule::NotChecked);
        }
        let guard = DataFolderGuard::new(GuardedFolders::from(folders)).map_err(|error| {
            tracing::warn!(%error, "the folders of the Vault fence could not be checked");
            FenceRule::NotChecked
        })?;
        Ok(Self { guard, private })
    }

    pub fn guard(&self) -> &DataFolderGuard {
        &self.guard
    }

    /// Hold the folder at an absolute path. Links are followed.
    pub fn folder(&self, path: &Path) -> Checked<CheckedRoot> {
        self.guard.check_root(&self.resolve(path)?)
    }

    /// [Self::folder] for [DataFolderGuard::check_tree].
    pub fn tree(&self, path: &Path) -> Checked<CheckedRoot> {
        self.guard.check_tree(&self.resolve(path)?)
    }

    /// [Self::folder] as a work folder, to open what is in it.
    pub fn work_folder(&self, path: &Path) -> Checked<FencedFolder> {
        Ok(FencedFolder {
            root: self.folder(path)?,
            files: self.clone(),
        })
    }

    /// The folder at an absolute path, made when it is missing, with the folders above it.
    pub fn make_folder(&self, path: &Path) -> Checked<CheckedRoot> {
        let real = self.resolve(path)?;
        if real.symlink_metadata().is_err() {
            // The guard makes the folders of a new file. The file itself goes again.
            self.open_resolved(&real.join(".goat-new-folder"), Access::Create)
                .map(drop)?;
        }
        self.guard.check_root(&real)
    }

    /// Open the file at an absolute path. Links are followed.
    pub fn read(&self, path: &Path) -> Checked<File> {
        self.open(path, Access::Read).map(CheckedFile::into_file)
    }

    /// The same for reading or writing.
    pub fn open(&self, path: &Path, access: Access) -> Checked<CheckedFile<'_>> {
        self.open_resolved(&self.resolve(path)?, access)
    }

    /// Open a path that [Self::resolve] returned, and follow no link any more.
    pub fn open_resolved(&self, real: &Path, access: Access) -> Checked<CheckedFile<'_>> {
        let (above, relative) = existing_above(real)?;
        self.guard.open_checked(above, relative, access)
    }

    /// Whether the file at an absolute path could be written, for work that must not start otherwise. Nothing is left
    /// behind, and the answer can change, so [Self::open] checks again.
    pub fn check_writable(&self, path: &Path) -> Checked<()> {
        let real = self.resolve(path)?;
        let (above, relative) = existing_above(&real)?;
        // The first missing folder counts as a file here, because that makes no folder.
        let first = relative.iter().next().ok_or(FolderRefusal::NotAFile)?;
        let file = self
            .guard
            .open_checked(above, Path::new(first), Access::Replace);
        file.map(drop)
    }

    /// Where an absolute path leads, without links. It never leads into a hidden folder, and something need not be there:
    /// only opening it says so.
    pub fn resolve(&self, path: &Path) -> Checked<PathBuf> {
        if !path.is_absolute() {
            return Err(FolderRefusal::BadPath);
        }
        let mut real = top_of(path);
        let mut steps = steps_of(path);
        let mut links = 0;
        while let Some(step) = steps.pop() {
            let Step::Into(name) = step else {
                self.check_visible(&real)?;
                real.pop();
                continue;
            };
            let next = real.join(&name);
            match next.symlink_metadata() {
                Ok(meta) if meta.is_symlink() => {
                    self.check_visible(&real)?;
                    links += 1;
                    if links > MAX_LINKS {
                        return Err(FolderRefusal::Link);
                    }
                    let target = std::fs::read_link(&next).map_err(|_| FolderRefusal::Changed)?;
                    if target.is_absolute() {
                        real = top_of(&target);
                    }
                    steps.extend(steps_of(&target));
                }
                Ok(_) => real = next,
                Err(_) => {
                    // Asked before anything is said about the missing name.
                    self.check_visible(&real)?;
                    let mut missing = next;
                    while let Some(step) = steps.pop() {
                        let Step::Into(name) = step else {
                            return Err(FolderRefusal::BadPath);
                        };
                        missing.push(name);
                    }
                    if self.is_hidden_name(&missing) {
                        return Err(FolderRefusal::InDataFolder);
                    }
                    return Ok(missing);
                }
            }
        }
        // The spelling of the file system, so that the answer can be compared with a folder's path.
        let real = std::fs::canonicalize(&real).unwrap_or(real);
        self.check_visible(&real)?;
        Ok(real)
    }

    /// Refuse when `path`, or the folder that holds the file there, is hidden.
    fn check_visible(&self, path: &Path) -> Checked<()> {
        let mut found = Err(FolderRefusal::Missing);
        for path in path.ancestors() {
            found = self.guard.check_root(path).map(drop);
            // A file, or gone since it was looked up. The folder above it decides.
            if !matches!(
                found,
                Err(FolderRefusal::NotAFolder | FolderRefusal::Missing)
            ) {
                break;
            }
        }
        found
    }

    /// Whether a missing path lies in a data folder that does not exist yet.
    fn is_hidden_name(&self, missing: &Path) -> bool {
        self.private.iter().any(|folder| {
            let real = folder.parent().zip(folder.file_name());
            let real = real.and_then(|(above, name)| Some(above.canonicalize().ok()?.join(name)));
            missing.starts_with(folder) || real.is_some_and(|real| missing.starts_with(real))
        })
    }
}

/// A folder that a fenced agent works in, held open since it was checked.
#[derive(Debug, Clone)]
pub struct FencedFolder {
    files: FencedFiles,
    root: CheckedRoot,
}

impl FencedFolder {
    /// Without links.
    pub fn path(&self) -> &Path {
        self.root.path()
    }

    pub fn root(&self) -> &CheckedRoot {
        &self.root
    }

    pub fn files(&self) -> &FencedFiles {
        &self.files
    }

    /// Where `relative` leads, from this folder and without links. None when it leads out of the folder.
    pub fn resolve(&self, relative: &Path) -> Checked<Option<PathBuf>> {
        let real = self.files.resolve(&self.path().join(relative))?;
        Ok(real.strip_prefix(self.path()).ok().map(Path::to_path_buf))
    }

    /// Open a path that [Self::resolve] returned, and follow no link any more.
    pub fn open(&self, relative: &Path, access: Access) -> Checked<CheckedFile<'_>> {
        self.files.guard.open_in(&self.root, relative, access)
    }

    pub fn read(&self, relative: &Path) -> Checked<File> {
        self.open(relative, Access::Read)
            .map(CheckedFile::into_file)
    }

    /// What a folder below this one holds, without what is hidden. The path is one that [Self::resolve] returned.
    pub fn list(&self, relative: &Path) -> Checked<Vec<ListedEntry>> {
        self.files.guard.list_in(&self.root, relative)
    }

    /// What a walk by path has to leave out.
    pub fn skip_list(&self) -> Checked<SkipList> {
        self.files.guard.skip_list(&self.root)
    }
}

enum Step {
    Into(OsString),
    Up,
}

/// The last folder above `real` that exists, and the rest of the path. The folders above a new file can be missing.
fn existing_above(real: &Path) -> Checked<(&Path, &Path)> {
    let parent = real.parent().ok_or(FolderRefusal::NotAFile)?;
    let above = (parent.ancestors())
        .find(|folder| folder.symlink_metadata().is_ok())
        .ok_or(FolderRefusal::Missing)?;
    let relative = real.strip_prefix(above);
    Ok((above, relative.map_err(|_| FolderRefusal::BadPath)?))
}

/// The names in `path`, the last one first.
fn steps_of(path: &Path) -> Vec<Step> {
    path.components()
        .rev()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(Step::Into(OsStr::to_os_string(name))),
            Component::ParentDir => Some(Step::Up),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => None,
        })
        .collect()
}

fn top_of(path: &Path) -> PathBuf {
    path.components()
        .take_while(|part| matches!(part, Component::RootDir | Component::Prefix(_)))
        .collect()
}

#[cfg(all(test, unix))]
#[path = "fenced_files_tests.rs"]
mod tests;
