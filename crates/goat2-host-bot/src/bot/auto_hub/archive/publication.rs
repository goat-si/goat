//! Create-only publication of the operation and its receipts.
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

pub fn sync(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    File::open(dir)
        .and_then(|f| f.sync_all())
        .map_err(|_| "cannot sync archive directory")?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Walk only below the configured data root. Reject links even on an identical replay.
pub fn directory(root: &Path, path: &Path, create: bool) -> Result<PathBuf, String> {
    let mut dir = root.to_owned();
    for part in path
        .strip_prefix(root)
        .map_err(|_| "outside archive root")?
        .components()
    {
        let std::path::Component::Normal(part) = part else {
            return Err("invalid archive component".into());
        };
        dir.push(part);
        if create {
            match fs::create_dir(&dir) {
                Ok(()) => sync(dir.parent().ok_or("missing parent")?)?,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                Err(_) => return Err("cannot create archive directory".into()),
            }
        }
        match dir.symlink_metadata() {
            Ok(m) if m.is_dir() => (),
            Err(e) if !create && e.kind() == ErrorKind::NotFound => return Ok(path.to_owned()),
            _ => return Err("unsafe archive directory".into()),
        }
    }
    Ok(dir)
}

pub fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() && m.len() <= limit as u64 => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if m.nlink() != 1 {
                    return Err("linked archive file".into());
                }
            }
        }
        _ => return Err("unsafe or excessive archive file".into()),
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| "cannot read archive file")?;
    if bytes.len() > limit {
        return Err("archive exceeds limit".into());
    }
    Ok(Some(bytes))
}

pub fn publish(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("missing parent")?;
    if let Some(prior) = read(path, data.len())? {
        if prior != data {
            return Err("archive identity conflict".into());
        }
        return sync(parent);
    }
    let tmp = parent.join(format!(".hub-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = File::create_new(&tmp).map_err(|_| "cannot create archive temporary file")?;
    let result = file
        .write_all(data)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::hard_link(&tmp, path));
    drop(file);
    fs::remove_file(&tmp).map_err(|_| "cannot unlink archive temporary file")?;
    result.map_err(|_| "cannot publish immutable archive")?;
    sync(parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_replay_only_and_no_follow() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let path = dir.join("receipt");
        publish(&path, b"first").unwrap();
        publish(&path, b"first").unwrap();
        assert!(publish(&path, b"different").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&path, dir.join("linked")).unwrap();
            assert!(publish(&dir.join("linked"), b"first").is_err());
        }
    }
}
