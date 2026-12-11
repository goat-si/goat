//! Atomic writes below a held workspace root.
use std::io::{self, Write};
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
                .any(|c| !matches!(c, Component::Normal(name) if !name.to_string_lossy().eq_ignore_ascii_case(".git")))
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
        #[cfg(not(unix))]
        {
            let mut dir = root.real.clone();
            for part in relative.parent().unwrap_or(Path::new("")).components() {
                let Component::Normal(part) = part else {
                    return Err(io::Error::from(io::ErrorKind::InvalidInput));
                };
                dir.push(part);
                match std::fs::create_dir(&dir) {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(e) => return Err(e),
                }
                let meta = std::fs::symlink_metadata(&dir)?;
                if !meta.is_dir() || meta.file_type().is_symlink() {
                    return Err(io::Error::from(io::ErrorKind::InvalidInput));
                }
            }
            let target = dir.join(name);
            let existed = match std::fs::symlink_metadata(&target) {
                Ok(m) if m.is_file() && !m.file_type().is_symlink() => true,
                Ok(_) => return Err(io::Error::from(io::ErrorKind::InvalidInput)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e),
            };
            if existed && !overwrite {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            let tmp = dir.join(format!(".goat-artifact-{}", uuid::Uuid::new_v4().simple()));
            let result = (|| {
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp)?;
                file.write_all(text.as_bytes())?;
                file.sync_all()?;
                if overwrite {
                    std::fs::rename(&tmp, &target)?;
                } else {
                    std::fs::hard_link(&tmp, &target)?;
                    std::fs::remove_file(&tmp)?;
                }
                Ok(existed)
            })();
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            result
        }
    }
}
