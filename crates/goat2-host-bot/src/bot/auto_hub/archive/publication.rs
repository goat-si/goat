//! Create-only publication of the operation and its receipts.
#[cfg(windows)]
use goat2_host_kit::durable_fs::windows_links;
use goat2_host_kit::durable_fs::{sync_file_durable, sync_parent_dir};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

fn physical_directory(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.is_dir()
}

pub fn sync(dir: &Path) -> Result<(), String> {
    sync_parent_dir(dir).map_err(|_| "cannot sync archive directory".into())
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
            Ok(m) if physical_directory(&m) => (),
            Err(e) if !create && e.kind() == ErrorKind::NotFound => return Ok(path.to_owned()),
            _ => return Err("unsafe archive directory".into()),
        }
    }
    Ok(dir)
}

// A crash after create-only hard_link can leave exactly two names. Complete
// the unlink only for our own sibling on the same device and inode. Readers
// (including the first receipt lookup after restart) still require one link.
#[cfg(any(unix, windows))]
fn finish_publication(
    path: &Path,
    #[cfg(unix)] target: &fs::Metadata,
    #[cfg(windows)] target: windows_links::FileId,
) -> Result<(), String> {
    let parent = path.parent().ok_or("missing parent")?;
    for entry in fs::read_dir(parent).map_err(|_| "cannot inspect archive directory")? {
        let entry = entry.map_err(|_| "cannot inspect archive entry")?;
        let name = entry.file_name();
        let Some(nonce) = name
            .to_str()
            .and_then(|s| s.strip_prefix(".hub-"))
            .and_then(|s| s.strip_suffix(".tmp"))
            .and_then(|s| uuid::Uuid::parse_str(s).ok())
        else {
            continue;
        };
        if nonce.get_version_num() != 4
            || name != format!(".hub-{nonce}.tmp").as_str()
            || entry.path() == path
        {
            continue;
        }
        #[cfg(windows)]
        if windows_links::remove_matching_second_link(&entry.path(), target)
            .map_err(|_| "cannot inspect or unlink archive temporary file")?
        {
            return sync(parent);
        }
        #[cfg(unix)]
        let meta = fs::symlink_metadata(entry.path())
            .map_err(|_| "cannot inspect archive temporary file")?;
        #[cfg(unix)]
        if meta.is_file()
            && meta.nlink() == 2
            && meta.dev() == target.dev()
            && meta.ino() == target.ino()
        {
            fs::remove_file(entry.path()).map_err(|_| "cannot unlink archive temporary file")?;
            return sync(parent);
        }
    }
    Err("linked archive file".into())
}

pub fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
    let file = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() && m.len() <= limit as u64 => {
            #[cfg(unix)]
            {
                if m.nlink() == 2 {
                    finish_publication(path, &m)?;
                } else if m.nlink() != 1 {
                    return Err("linked archive file".into());
                }
            }
            #[cfg(windows)]
            let file = {
                let open =
                    || windows_links::open_read(path).map_err(|_| "cannot inspect archive file");
                let (file, id, links) = open()?;
                match links {
                    1 => file,
                    2 => {
                        drop(file);
                        finish_publication(path, id)?;
                        let (file, reopened, links) = open()?;
                        if reopened != id || links != 1 {
                            return Err("linked or changed archive file".into());
                        }
                        file
                    }
                    _ => return Err("linked archive file".into()),
                }
            };
            #[cfg(not(windows))]
            let file = File::open(path).map_err(|_| "cannot open archive file")?;
            #[cfg(unix)]
            {
                let opened = file.metadata().map_err(|_| "cannot inspect archive file")?;
                if opened.nlink() != 1 || opened.dev() != m.dev() || opened.ino() != m.ino() {
                    return Err("linked or changed archive file".into());
                }
            }
            file
        }
        _ => return Err("unsafe or excessive archive file".into()),
    };
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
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
        .and_then(|_| sync_file_durable(&file))
        .and_then(|_| fs::hard_link(&tmp, path));
    drop(file);
    fs::remove_file(&tmp).map_err(|_| "cannot unlink archive temporary file")?;
    result.map_err(|_| "cannot publish immutable archive")?;
    sync(parent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(unix, windows))]
    #[test]
    fn interrupted_publication_recovers_only_the_matching_temporary_link() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("active");
        let tmp = dir
            .path()
            .join(format!(".hub-{}.tmp", uuid::Uuid::new_v4()));
        let other = dir.path().join("other");
        fs::write(&tmp, b"receipt").unwrap();
        fs::hard_link(&tmp, &target).unwrap();
        fs::hard_link(&target, &other).unwrap();
        assert!(read(&target, 7).is_err());
        assert!(tmp.exists());
        fs::remove_file(&other).unwrap();
        assert_eq!(read(&target, 7).unwrap().unwrap(), b"receipt");
        assert!(!tmp.exists());
        publish(&target, b"receipt").unwrap();
        assert!(publish(&target, b"another").is_err());
        fs::hard_link(&target, &other).unwrap();
        fs::write(&tmp, b"receipt").unwrap();
        assert!(publish(&target, b"receipt").is_err());
        assert!(other.exists() && tmp.exists());
    }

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
