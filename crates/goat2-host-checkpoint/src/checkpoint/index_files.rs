//! Reading git's index of a work folder, and writing the private copy of it.
//!
//! An agent can write what git is asked for the place of the index. With a link or a file named .git it can lead GOAT to a
//! file that the Vault fence hides, and the copy would then lie where the agent reads. So while a fence is installed its
//! guard opens the index and makes the copy. Nobody asks for a checkpoint, and a list of changes shows what some agent left, so
//! the files decide here and not a caller.

use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use goat2_host_kit::anchored::{EntryKind, HeldFolder, plain_names};
use goat2_host_kit::data_folders::{Access, CheckedFile, FolderRefusal};
use goat2_host_kit::fenced_files::{FenceRule, FencedCaller, FencedFiles};

#[derive(Debug, Clone, Default)]
pub(super) struct IndexFiles {
    fence: Option<FencedCaller>,
    /// GOAT's private git folder of the work folder. The guard refuses it, because it lies in the data folder.
    private: Option<PathBuf>,
}

impl IndexFiles {
    /// Ask before the first await, on the thread that has the work.
    pub(super) fn of(work_folder: &Path) -> Self {
        let Some(fence) = FencedCaller::any() else {
            return Self::default();
        };
        Self {
            fence: Some(fence),
            private: super::shadow::lookup(work_folder).map(|(_, git_folder)| git_folder),
        }
    }

    pub(super) fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        #[cfg(test)]
        super::capture::io_probe::hit("metadata", path);
        match self.guarded()? {
            None => std::fs::metadata(path),
            Some(files) => self.open(&files, path)?.metadata(),
        }
    }

    pub(super) fn copy(&self, from: &Path, to: &Path) -> io::Result<u64> {
        #[cfg(test)]
        super::capture::io_probe::hit("copy", from);
        let Some(files) = self.guarded()? else {
            return std::fs::copy(from, to);
        };
        let mut source = self.open(&files, from)?;
        if let Some((folder, name)) = self.in_private(to)? {
            return io::copy(&mut source, &mut folder.create_new(name, true)?);
        }
        let mut copy = files.open(to, Access::Create).map_err(io_error)?;
        let bytes = io::copy(&mut source, copy.file())?;
        copy.commit().map_err(io_error)?;
        Ok(bytes)
    }

    pub(super) fn set_mtime(&self, path: &Path, secs: u64) -> io::Result<()> {
        #[cfg(test)]
        super::capture::io_probe::hit("set_mtime", path);
        let at = UNIX_EPOCH + Duration::from_secs(secs);
        let file = match self.guarded()? {
            None => File::options().write(true).open(path)?,
            Some(files) => self.open(&files, path)?,
        };
        file.set_times(std::fs::FileTimes::new().set_accessed(at).set_modified(at))
    }

    /// None when nothing is hidden from anybody.
    fn guarded(&self) -> io::Result<Option<FencedFiles>> {
        match &self.fence {
            None => Ok(None),
            Some(fence) => fence.files_if_any().map_err(refused),
        }
    }

    fn open(&self, files: &FencedFiles, path: &Path) -> io::Result<File> {
        let Some((folder, name)) = self.in_private(path)? else {
            let file = files.open(path, Access::Read).map_err(io_error)?;
            return Ok(CheckedFile::into_file(file));
        };
        match folder.entry(name)?.map(|entry| entry.kind) {
            None => Err(io::ErrorKind::NotFound.into()),
            Some(EntryKind::File) => folder.open_file(name),
            Some(_) => Err(refused(FenceRule::Link)),
        }
    }

    /// The private git folder, held without following links, when `path` names a file right in it. Git's own programs can
    /// write there while they run for a checkpoint, and an agent can make them run its filters.
    fn in_private<'p>(&self, path: &'p Path) -> io::Result<Option<(HeldFolder, &'p OsStr)>> {
        let (Some(private), Some(parent), Some(name)) =
            (&self.private, path.parent(), path.file_name())
        else {
            return Ok(None);
        };
        // Agents cannot write to the folders above it.
        let (Some(above), Some(own)) = (private.parent(), private.file_name()) else {
            return Ok(None);
        };
        let above = above.canonicalize()?;
        if parent != private && parent != above.join(own) {
            return Ok(None);
        }
        let mut folder = HeldFolder::top_of(&above)?;
        let below_top: PathBuf = above
            .components()
            .filter(|part| matches!(part, std::path::Component::Normal(_)))
            .collect();
        for step in plain_names(&below_top).ok_or(io::ErrorKind::InvalidInput)? {
            folder = folder.child(&step)?;
        }
        Ok(Some((folder.child(own)?, name)))
    }
}

fn refused(rule: FenceRule) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, rule)
}

fn io_error(refusal: FolderRefusal) -> io::Error {
    if let Some(rule) = FenceRule::of(&refusal) {
        return refused(rule);
    }
    match refusal {
        FolderRefusal::Missing => io::ErrorKind::NotFound.into(),
        FolderRefusal::Exists => io::ErrorKind::AlreadyExists.into(),
        FolderRefusal::Io(error) => error,
        other => io::Error::other(other),
    }
}

#[cfg(all(test, unix))]
#[path = "index_files_tests.rs"]
mod tests;
