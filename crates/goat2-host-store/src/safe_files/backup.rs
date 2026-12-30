//! Private copies of what a person wrote, made before GOAT replaces it. A record of a backup is only a claim: the file
//! belongs to the person, who may move, change or link it, so it is checked before each use and never deleted here.

use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use goat2_host_kit::durable_fs::{sync_file_durable, sync_parent_dir};
use goat2_host_kit::primitives::sha256_hex;
use serde::{Deserialize, Serialize};

use super::{create_private, file_sha256, is_link_like};

/// Names tried when files with other content have the first ones.
const MAX_NAMES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupRecord {
    /// The name of the file in the folder of its record.
    pub file: String,
    pub sha256: String,
}

/// Copies `bytes` to a new file in `folder` with mode 0600. The name is made from `stem` and the content, so that the
/// same content is kept once. Never writes over a file and refuses a link at the name.
pub fn create_backup(folder: &Path, stem: &str, bytes: &[u8]) -> io::Result<BackupRecord> {
    let sha256 = sha256_hex(bytes);
    for number in 0..MAX_NAMES {
        let suffix = if number == 0 {
            String::new()
        } else {
            format!(".{number}")
        };
        let record = BackupRecord {
            file: format!("{stem}{}{suffix}", &sha256[..16]),
            sha256: sha256.clone(),
        };
        let path = sibling(folder, &record.file)?;
        match create_private(&path) {
            Ok(mut file) => {
                let written = file
                    .write_all(bytes)
                    .and_then(|()| sync_file_durable(&file));
                drop(file);
                if let Err(error) = written.and_then(|()| sync_parent_dir(folder)) {
                    let _ = std::fs::remove_file(&path);
                    return Err(error);
                }
                return Ok(record);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if is_link_like(&std::fs::symlink_metadata(&path)?) {
                    return Err(invalid("a link is in the way of the backup"));
                }
                if verified_backup(folder, &record).is_ok() {
                    return Ok(record);
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free name for the backup",
    ))
}

/// The path of a recorded backup, when it is a regular file right in `folder`, no link, with the recorded content.
pub(super) fn verified_backup(folder: &Path, record: &BackupRecord) -> io::Result<PathBuf> {
    let path = sibling(folder, &record.file)?;
    if file_sha256(&path)? != record.sha256 {
        return Err(invalid("the backup was changed"));
    }
    Ok(path)
}

/// Forgets the records whose file is gone, linked or changed, and returns how many. Leaves every file where it is.
pub fn prune_backups(folder: &Path, records: &mut Vec<BackupRecord>) -> usize {
    let before = records.len();
    records.retain(|record| verified_backup(folder, record).is_ok());
    before - records.len()
}

fn sibling(folder: &Path, name: &str) -> io::Result<PathBuf> {
    let mut parts = Path::new(name).components();
    let plain = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(part)), None) if part == name
    );
    if !plain || name.contains(['/', '\\', ':']) || name.chars().any(char::is_control) {
        return Err(invalid("the backup is not a file of this folder"));
    }
    Ok(folder.join(name))
}

fn invalid(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}
