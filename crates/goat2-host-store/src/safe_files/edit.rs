//! Changing a file that someone else may change at the same time.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use goat2_host_kit::durable_fs::{rename_durable, sync_file_durable, sync_parent_dir};

use super::{create_private, is_link_like, open_regular};

/// How often an edit starts over because the file changed under it.
pub const EDIT_ATTEMPTS: usize = 8;
/// Links followed from the path to the file.
const MAX_LINKS: usize = 40;

/// What was at a path at one moment. Two equal snapshots mean that nobody changed the file or where its links lead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The file itself, behind any links.
    pub target: PathBuf,
    /// Each link on the way, and where it led.
    pub links: Vec<(PathBuf, PathBuf)>,
    /// None when there is no file.
    pub bytes: Option<Vec<u8>>,
    mode: Option<u32>,
}

/// What an edit wants on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Keep,
    Write(Vec<u8>),
}

#[derive(Debug, thiserror::Error)]
pub enum EditError {
    #[error("the file kept changing while it was edited")]
    Conflict,
    #[error("not a regular file")]
    NotRegular,
    #[error("the file is too large")]
    TooLarge,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Reads the file at `path`, lets `edit` decide on the new content and replaces the file atomically. Right before the
/// rename the content and the links are read again. When they are not what `edit` saw, it is asked again with the new
/// ones, [EDIT_ATTEMPTS] times in all, and then the file stays as it is. A linked file is changed where it lies, so the
/// link stays. A new file gets mode 0600, an existing one keeps its mode. True when the file was written.
pub fn edit_file<E: From<EditError>>(
    path: &Path,
    max_bytes: usize,
    mut edit: impl FnMut(&Snapshot) -> Result<Edit, E>,
) -> Result<bool, E> {
    for _ in 0..EDIT_ATTEMPTS {
        let seen = read(path, max_bytes)?;
        let Edit::Write(bytes) = edit(&seen)? else {
            return Ok(false);
        };
        if publish(path, max_bytes, &seen, &bytes)? {
            return Ok(true);
        }
    }
    Err(EditError::Conflict.into())
}

fn read(path: &Path, max_bytes: usize) -> Result<Snapshot, EditError> {
    let mut target = path.to_path_buf();
    let mut links = Vec::new();
    loop {
        match std::fs::symlink_metadata(&target) {
            Ok(meta) if is_link_like(&meta) => {
                if links.len() == MAX_LINKS {
                    return Err(EditError::NotRegular);
                }
                let to = std::fs::read_link(&target)?;
                let next = target.parent().unwrap_or(Path::new("")).join(&to);
                links.push((std::mem::replace(&mut target, next), to));
            }
            Ok(meta) if !meta.is_file() => return Err(EditError::NotRegular),
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Snapshot {
                    target,
                    links,
                    bytes: None,
                    mode: None,
                });
            }
            Err(error) => return Err(error.into()),
        }
    }
    let file = open_regular(&target)?;
    let mode = mode_of(&file)?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(EditError::TooLarge);
    }
    Ok(Snapshot {
        target,
        links,
        bytes: Some(bytes),
        mode,
    })
}

#[cfg(unix)]
fn mode_of(file: &std::fs::File) -> io::Result<Option<u32>> {
    use std::os::unix::fs::PermissionsExt;
    Ok(Some(file.metadata()?.permissions().mode() & 0o7777))
}

#[cfg(not(unix))]
fn mode_of(_file: &std::fs::File) -> io::Result<Option<u32>> {
    Ok(None)
}

/// False, with nothing changed, when the file is no longer what was seen.
fn publish(
    path: &Path,
    max_bytes: usize,
    seen: &Snapshot,
    bytes: &[u8],
) -> Result<bool, EditError> {
    let (Some(folder), Some(name)) = (seen.target.parent(), seen.target.file_name()) else {
        return Err(EditError::NotRegular);
    };
    // The form that durable_fs::sweep_stale_temps looks for.
    let temp = folder.join(format!(
        ".{}.{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let published = (|| {
        write_private(&temp, bytes, seen.mode)?;
        match read(path, max_bytes) {
            Ok(now) if now == *seen => {}
            Ok(_) | Err(EditError::NotRegular | EditError::TooLarge) => return Ok(false),
            Err(error) => return Err(error),
        }
        rename_durable(&temp, &seen.target)?;
        Ok(true)
    })();
    if !matches!(published, Ok(true)) {
        let _ = std::fs::remove_file(&temp);
        return published;
    }
    // The new content is in place, so this is no failure of the edit.
    if let Err(error) = sync_parent_dir(folder) {
        tracing::warn!(%error, "could not sync the folder of an edited file");
    }
    Ok(true)
}

fn write_private(path: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    let mut file = create_private(path)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    sync_file_durable(&file)
}
