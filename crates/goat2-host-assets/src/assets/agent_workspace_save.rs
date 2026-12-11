//! Atomic writes below a held workspace root.
use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path};

use super::Roots;

impl Roots {
    /// Writes UTF-8 into the workspace, returning whether an existing file was replaced.
    pub fn save_workspace_text(&self, path: &str, text: &str, overwrite: bool) -> io::Result<bool> {
        let relative = Path::new(path);
        if path.is_empty()
            || path.contains('\\')
            || relative
                .components()
                .any(|c| !matches!(c, Component::Normal(name) if !refused_name(name)))
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let root = self
            .held
            .iter()
            .find(|r| r.workspace)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let name = relative
            .file_name()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        #[cfg(unix)]
        {
            use crate::files::anchored;
            use std::io::Write as _;
            let mut dir = root.fd.try_clone()?;
            for part in relative.parent().unwrap_or(Path::new("")).components() {
                let Component::Normal(part) = part else {
                    return Err(io::Error::from(io::ErrorKind::InvalidInput));
                };
                match anchored::mkdir_at(&dir, part) {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(e) => return Err(e),
                }
                dir = anchored::open_dir_at(&dir, part)?;
            }
            let existed = match anchored::identity_at(&dir, name) {
                Ok((_, _, true)) => true,
                Ok(_) => return Err(io::Error::from(io::ErrorKind::InvalidInput)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e),
            };
            if existed && !overwrite {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            let tmp = format!(".goat-artifact-{}", uuid::Uuid::new_v4().simple());
            let tmp = std::ffi::OsStr::new(&tmp);
            let result = (|| {
                let mut file = anchored::create_new_at(&dir, tmp, 0o600)?;
                file.write_all(text.as_bytes())?;
                file.sync_all()?;
                if overwrite {
                    anchored::rename_at(&dir, tmp, name)?;
                } else {
                    anchored::link_at(&dir, tmp, name)?;
                    anchored::unlink_at(&dir, tmp)?;
                }
                Ok(existed)
            })();
            if result.is_err() {
                let _ = anchored::unlink_at(&dir, tmp);
            }
            result
        }
        // Windows has no write anchored to the held folder here yet: checking each folder and then
        // writing by name would let a folder swapped in between redirect the write. Refuse instead.
        #[cfg(not(unix))]
        {
            let _ = (root, name, text, overwrite);
            Err(io::Error::from(io::ErrorKind::Unsupported))
        }
    }
}

/// A path component the workspace save refuses on every system: `.git` in any case, and names
/// Windows reads as another one or as an NTFS stream (a trailing dot or space, the `git~N` short
/// name, a colon), so a project folder later opened on Windows never finds the write in `.git`.
fn refused_name(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    let lower = name.to_ascii_lowercase();
    lower == ".git"
        || name.ends_with('.')
        || name.ends_with(' ')
        || name.contains(':')
        || lower
            .strip_prefix("git~")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}
