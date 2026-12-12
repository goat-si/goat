//! Reading a walked file without following links. A file the walk found inside the root can have a
//! folder on its path, or itself, swapped for a link before it is read. On Unix every read opens
//! the root from `/` and then each name below it with `O_NOFOLLOW` (as goat2-host-assets'
//! `files::anchored`), and keeps the bytes only when the opened file is the regular file the walk
//! saw (same device and inode). Anything else is skipped and never cached. Windows has no `openat`:
//! there each component is checked not to be a link before the file is opened by name (a residual
//! race, as for the host's other Windows reads).

use std::io::{self, Read};
use std::path::Path;

use crate::MAX_FILE_BYTES;
use crate::walk::Candidate;

/// Reads walked files of one root.
pub(crate) struct Reader {
    #[cfg(unix)]
    root: std::os::fd::OwnedFd,
    #[cfg(not(unix))]
    root: std::path::PathBuf,
}

impl Reader {
    /// Holds `root` (canonical), opened without following any link.
    pub(crate) fn open(root: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            Ok(Self {
                root: unix::open_root(root)?,
            })
        }
        #[cfg(not(unix))]
        {
            Ok(Self {
                root: root.to_path_buf(),
            })
        }
    }

    /// The bytes of `file` when it is still the regular file the walk saw, at most
    /// [MAX_FILE_BYTES]; `None` when it moved, turned into a link or cannot be read.
    pub(crate) fn read(&self, file: &Candidate) -> Option<Vec<u8>> {
        let rel = Path::new(&file.rel);
        #[cfg(unix)]
        let opened = {
            let (handle, identity) = unix::open_file(&self.root, rel).ok()?;
            if Some(identity) != file.identity {
                return None;
            }
            handle
        };
        #[cfg(not(unix))]
        let opened = {
            let mut path = self.root.clone();
            for part in rel.components() {
                path.push(part.as_os_str());
                if std::fs::symlink_metadata(&path)
                    .ok()?
                    .file_type()
                    .is_symlink()
                {
                    return None;
                }
            }
            std::fs::File::open(&path).ok()?
        };
        let meta = opened.metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return None;
        }
        let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
        opened
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 <= MAX_FILE_BYTES).then_some(bytes)
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Component, Path};

    fn name(segment: &OsStr) -> io::Result<CString> {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.as_bytes().contains(&b'/')
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        CString::new(segment.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    }

    fn owned(fd: libc::c_int) -> io::Result<OwnedFd> {
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by a successful open and nothing else owns it.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn open_at(dir: &OwnedFd, segment: &OsStr, flags: libc::c_int) -> io::Result<OwnedFd> {
        let segment = name(segment)?;
        // SAFETY: a valid descriptor and a NUL-terminated name.
        owned(unsafe {
            libc::openat(
                dir.as_raw_fd(),
                segment.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })
    }

    /// The canonical `root` walked from `/` one name at a time, no link followed.
    pub(super) fn open_root(root: &Path) -> io::Result<OwnedFd> {
        if !root.is_absolute() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        // SAFETY: a valid NUL-terminated string.
        let mut dir = owned(unsafe {
            libc::open(
                c"/".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        })?;
        for component in root.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(segment) => {
                    dir = open_at(&dir, segment, libc::O_RDONLY | libc::O_DIRECTORY)?;
                }
                _ => return Err(io::Error::from(io::ErrorKind::InvalidInput)),
            }
        }
        Ok(dir)
    }

    /// The file at `rel` (plain names) under `root`, opened with no link on the way (non-blocking,
    /// so a FIFO swapped in cannot hang), and its `(device, inode)`.
    pub(super) fn open_file(root: &OwnedFd, rel: &Path) -> io::Result<(File, (u64, u64))> {
        let mut parts: Vec<&OsStr> = Vec::new();
        for component in rel.components() {
            let Component::Normal(segment) = component else {
                return Err(io::Error::from(io::ErrorKind::InvalidInput));
            };
            parts.push(segment);
        }
        let Some((file, folders)) = parts.split_last() else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        let mut dir = root.try_clone()?;
        for folder in folders {
            dir = open_at(&dir, folder, libc::O_RDONLY | libc::O_DIRECTORY)?;
        }
        let handle = File::from(open_at(&dir, file, libc::O_RDONLY | libc::O_NONBLOCK)?);
        let meta = handle.metadata()?;
        Ok((handle, (meta.dev(), meta.ino())))
    }
}
