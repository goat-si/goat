//! The folder that holds the finished downloads of one agent tab.
//!
//! The agent gets the path of each file, so it may write here and can put a link in the place of any folder. GOAT runs
//! without the Vault fence. On Unix it therefore holds the folder open and opens what is below without following a link:
//! a path would lead it wherever the agent likes. The fence does not run on Windows.

use super::ops_download::temp_dir;
use std::io;
use std::path::{Path, PathBuf};

/// A private folder (0700 on Unix) removed with its owner.
#[derive(Debug)]
pub(crate) struct TabFolder {
    path: PathBuf,
    #[cfg(unix)]
    dir: std::fs::File,
}

impl TabFolder {
    pub(crate) fn create() -> io::Result<Self> {
        let path = temp_dir()?.join(format!("goat2-dl-{}", uuid::Uuid::new_v4().simple()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path)?;
        Ok(Self {
            #[cfg(unix)]
            dir: at::open_dir(None, path.as_os_str())?,
            path,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Moves the file into a new folder `id` of its own.
    #[cfg(unix)]
    pub(crate) fn take(&self, from: &Path, id: &str, name: &str) -> io::Result<()> {
        at::make_dir(&self.dir, id)?;
        at::take(from, &self.open(id)?, name)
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
        let folder = self.open(id)?;
        at::rename(Some(&folder), from.as_ref(), &folder, to)
    }

    #[cfg(not(unix))]
    pub(crate) fn rename(&self, id: &str, from: &str, to: &str) -> io::Result<()> {
        let folder = self.path.join(id);
        std::fs::rename(folder.join(from), folder.join(to))
    }

    #[cfg(unix)]
    fn open(&self, id: &str) -> io::Result<std::fs::File> {
        at::open_dir(Some(&self.dir), id.as_ref())
    }
}

impl Drop for TabFolder {
    fn drop(&mut self) {
        // Of a link only the link itself goes.
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(unix)]
mod at {
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::path::Path;

    fn fd(dir: Option<&File>) -> libc::c_int {
        dir.map_or(libc::AT_FDCWD, |dir| dir.as_raw_fd())
    }

    fn c_text(text: &OsStr) -> io::Result<CString> {
        CString::new(text.as_bytes()).map_err(io::Error::other)
    }

    /// One name, so that it cannot lead out of the folder.
    fn c_name(name: &str) -> io::Result<CString> {
        if matches!(name, "" | "." | "..") || name.contains('/') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        c_text(name.as_ref())
    }

    fn done(result: libc::c_int) -> io::Result<()> {
        (result == 0)
            .then_some(())
            .ok_or_else(io::Error::last_os_error)
    }

    fn open(dir: Option<&File>, name: &OsStr, flags: libc::c_int) -> io::Result<File> {
        let name = c_text(name)?;
        let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `name` ends with a zero byte and lives through the call.
        let opened = unsafe { libc::openat(fd(dir), name.as_ptr(), flags, 0o600 as libc::c_uint) };
        if opened < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call above just opened it, and nothing else owns it.
        Ok(unsafe { File::from_raw_fd(opened) })
    }

    pub(super) fn open_dir(dir: Option<&File>, name: &OsStr) -> io::Result<File> {
        open(dir, name, libc::O_RDONLY | libc::O_DIRECTORY)
    }

    pub(super) fn make_dir(dir: &File, name: &str) -> io::Result<()> {
        let name = c_name(name)?;
        // SAFETY: `name` ends with a zero byte and lives through the call.
        done(unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) })
    }

    /// Without a `from_dir`, `from` is a whole path. A link at `to` is replaced, not followed.
    pub(super) fn rename(
        from_dir: Option<&File>,
        from: &OsStr,
        dir: &File,
        to: &str,
    ) -> io::Result<()> {
        let (from, to) = (c_text(from)?, c_name(to)?);
        // SAFETY: both names end with a zero byte and live through the call.
        done(unsafe { libc::renameat(fd(from_dir), from.as_ptr(), dir.as_raw_fd(), to.as_ptr()) })
    }

    pub(super) fn take(from: &Path, dir: &File, name: &str) -> io::Result<()> {
        match rename(None, from.as_os_str(), dir, name) {
            // The data folder and the temporary folder can lie on different disks.
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => copy(from, dir, name)?,
            moved => return moved,
        }
        std::fs::remove_file(from)
    }

    pub(super) fn copy(from: &Path, dir: &File, name: &str) -> io::Result<()> {
        let mut from = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(from)?;
        c_name(name)?;
        let new = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
        let mut to = open(Some(dir), name.as_ref(), new)?;
        io::copy(&mut from, &mut to).map(|_| ())
    }
}

#[cfg(test)]
#[path = "download_folder_tests.rs"]
mod tests;
