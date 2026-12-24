//! Safe regular-file opening (no symlinks, reparse points, or FIFO hangs), bounded streaming
//! hashing, and RAII exclusive sibling temp-file cleanup.

use super::DeltaError;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub(crate) const IO_CHUNK_BYTES: usize = 64 * 1024;

pub(crate) struct TempFileGuard {
    path: PathBuf,
    file: Option<File>,
    armed: bool,
}

impl TempFileGuard {
    pub(crate) fn create_exclusive(path: PathBuf) -> Result<Self, DeltaError> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(&path)?;
        Ok(Self {
            path,
            file: Some(file),
            armed: true,
        })
    }

    pub(crate) fn file_mut(&mut self) -> Result<&mut File, DeltaError> {
        self.file
            .as_mut()
            .ok_or_else(|| DeltaError::Io(io::Error::other("temporary file handle already closed")))
    }

    pub(crate) fn file_ref(&self) -> Result<&File, DeltaError> {
        self.file
            .as_ref()
            .ok_or_else(|| DeltaError::Io(io::Error::other("temporary file handle already closed")))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn close_file(&mut self) {
        self.file.take();
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        // Close handle before unlink so Windows never fails deletion with a sharing violation.
        self.file.take();
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn validate_and_plan_output(output_path: &Path) -> Result<(&Path, PathBuf), DeltaError> {
    let raw_parent = output_path
        .parent()
        .ok_or_else(|| DeltaError::UnsafePath("output path has no parent directory".into()))?;
    let parent_dir = if raw_parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        raw_parent
    };

    let file_name = output_path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains('/') && !n.contains('\\') && !n.contains('\0'))
        .ok_or_else(|| DeltaError::UnsafePath("output path has no valid UTF-8 file name".into()))?;

    ensure_regular_dir_safe(parent_dir)?;
    ensure_output_target_safe(output_path)?;

    let tmp_path = parent_dir.join(format!(
        ".{file_name}.delta.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    Ok((parent_dir, tmp_path))
}

fn ensure_regular_dir_safe(dir: &Path) -> Result<(), DeltaError> {
    let meta = fs::symlink_metadata(dir).map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            DeltaError::UnsafePath("output parent directory does not exist".into())
        } else {
            DeltaError::Io(err)
        }
    })?;
    if !meta.file_type().is_dir() || is_reparse_or_symlink(&meta) {
        return Err(DeltaError::UnsafePath(
            "output parent directory must be a regular directory (symlinks are refused)".into(),
        ));
    }
    Ok(())
}

fn ensure_output_target_safe(output_path: &Path) -> Result<(), DeltaError> {
    match fs::symlink_metadata(output_path) {
        Ok(meta) => {
            if !meta.file_type().is_file() || is_reparse_or_symlink(&meta) {
                return Err(DeltaError::UnsafePath(
                    "output path must not be a symlink, reparse point, or directory".into(),
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(DeltaError::Io(err)),
    }
}

pub(crate) fn open_regular_file_nofollow(path: &Path, label: &str) -> Result<File, DeltaError> {
    let pre_meta = fs::symlink_metadata(path)?;
    if !pre_meta.file_type().is_file() || is_reparse_or_symlink(&pre_meta) {
        return Err(DeltaError::UnsafePath(format!(
            "{label} {} must be a regular non-symlink file",
            path.display()
        )));
    }
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|err| {
                if err.raw_os_error() == Some(libc::ELOOP) {
                    DeltaError::UnsafePath(format!("{label} is a symlink"))
                } else {
                    DeltaError::Io(err)
                }
            })?
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?
    };
    #[cfg(not(any(unix, windows)))]
    let file = File::open(path)?;

    let fd_meta = file.metadata()?;
    if !fd_meta.file_type().is_file() || is_reparse_or_symlink(&fd_meta) {
        return Err(DeltaError::UnsafePath(format!(
            "{label} {} must be a regular non-symlink file",
            path.display()
        )));
    }
    Ok(file)
}

pub(crate) fn read_regular_file_bounded(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, DeltaError> {
    let file = open_regular_file_nofollow(path, label)?;
    let meta_len = file.metadata()?.len();
    if meta_len > max_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "{label} size {meta_len} exceeds limit {max_bytes}"
        )));
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; IO_CHUNK_BYTES];
    let mut limited = file.take(max_bytes.saturating_add(1));
    loop {
        let n = limited.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let next = (out.len() as u64)
            .checked_add(n as u64)
            .ok_or_else(|| DeltaError::LimitExceeded(format!("{label} size overflow")))?;
        if next > max_bytes {
            return Err(DeltaError::LimitExceeded(format!(
                "{label} exceeded limit {max_bytes} during read"
            )));
        }
        out.extend_from_slice(&chunk[..n]);
    }
    Ok(out)
}

pub(crate) fn hash_stream_bounded<R: Read>(
    reader: &mut R,
    max_bytes: u64,
    label: &str,
) -> Result<(u64, [u8; 32]), DeltaError> {
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    let mut buf = [0u8; IO_CHUNK_BYTES];
    let mut limited = reader.take(max_bytes.saturating_add(1));
    loop {
        let n = limited.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or_else(|| DeltaError::LimitExceeded(format!("{label} size overflow")))?;
        if total > max_bytes {
            return Err(DeltaError::LimitExceeded(format!(
                "{label} exceeded limit {max_bytes} during hash"
            )));
        }
        hasher.update(&buf[..n]);
    }
    Ok((total, hasher.finalize().into()))
}

/// The size and SHA-256 of the regular file at `path`, read in bounded memory. Symlinks, reparse
/// points and special files are [DeltaError::UnsafePath].
pub fn hash_regular_file(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<(u64, [u8; 32]), DeltaError> {
    let mut file = open_regular_file_nofollow(path, label)?;
    hash_stream_bounded(&mut file, max_bytes, label)
}

/// Whether `dir` exists. Anything there that is not a real directory (a symlink, a reparse point, a
/// file) is [DeltaError::UnsafePath].
pub fn regular_dir_exists(dir: &Path, label: &str) -> Result<bool, DeltaError> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() && !is_reparse_or_symlink(&meta) => Ok(true),
        Ok(_) => Err(DeltaError::UnsafePath(format!(
            "{label} {} is not a real directory",
            dir.display()
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(DeltaError::Io(e)),
    }
}

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}
