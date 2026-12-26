//! The folder that holds the finished downloads of one agent tab.
//!
//! The agent gets the path of each file, so it may write here and can put a link in the place of any folder. GOAT runs
//! without the Vault fence. On Unix it therefore holds the folder open and opens what is below without following a link:
//! a path would lead it wherever the agent likes. The fence does not run on Windows.

use super::ops_download::temp_dir;
#[cfg(unix)]
use goat2_host_kit::anchored::HeldFolder;
#[cfg(unix)]
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

/// A private folder (0700 on Unix) removed with its owner.
#[derive(Debug)]
pub(crate) struct TabFolder {
    path: PathBuf,
    #[cfg(unix)]
    dir: HeldFolder,
}

impl TabFolder {
    pub(crate) fn create() -> io::Result<Self> {
        let (parent, name) = (
            temp_dir()?,
            format!("goat2-dl-{}", uuid::Uuid::new_v4().simple()),
        );
        let path = parent.join(&name);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path)?;
        Ok(Self {
            #[cfg(unix)]
            dir: HeldFolder::at(&parent)?.child(OsStr::new(&name))?,
            path,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Moves the file into a new folder `id` of its own.
    #[cfg(unix)]
    pub(crate) fn take(&self, from: &Path, id: &str, name: &str) -> io::Result<()> {
        let (Some(source), Some(file)) = (from.parent(), from.file_name()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        self.dir.make_child(OsStr::new(id))?;
        let folder = self.dir.child(OsStr::new(id))?;
        folder.take(&HeldFolder::at(source)?, file, OsStr::new(name))
    }

    #[cfg(not(unix))]
    pub(crate) fn take(&self, from: &Path, id: &str, name: &str) -> io::Result<()> {
        let folder = self.path.join(id);
        std::fs::create_dir(&folder)?;
        std::fs::rename(from, folder.join(name))
    }

    /// Gives the file in the folder `id` another name.
    #[cfg(unix)]
    pub(crate) fn rename(&self, id: &str, from: &str, to: &str) -> io::Result<()> {
        let folder = self.dir.child(OsStr::new(id))?;
        folder.rename_over(OsStr::new(from), OsStr::new(to))
    }

    #[cfg(not(unix))]
    pub(crate) fn rename(&self, id: &str, from: &str, to: &str) -> io::Result<()> {
        let folder = self.path.join(id);
        std::fs::rename(folder.join(from), folder.join(to))
    }
}

impl Drop for TabFolder {
    fn drop(&mut self) {
        // Of a link only the link itself goes.
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(all(test, unix))]
#[path = "download_folder_tests.rs"]
mod tests;
