//! What is in a skill folder, and a hash of all of it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use goat2_host_store::safe_files::{file_sha256, is_link_like};
use sha2::{Digest, Sha256};

use super::state::Files;

/// A skill folder with more in it is left alone.
const MAX_ENTRIES: usize = 4096;
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Entry {
    Folder { mode: u32 },
    File { sha256: String, mode: u32 },
    Link(PathBuf),
}

/// Everything in a folder by relative path. The folder itself has the empty path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Tree {
    pub(super) entries: BTreeMap<PathBuf, Entry>,
}

impl Tree {
    pub(super) fn sha_of(&self, rel: &str) -> Option<&String> {
        match self.entries.get(Path::new(rel)) {
            Some(Entry::File { sha256, .. }) => Some(sha256),
            _ => None,
        }
    }

    pub(super) fn holds(&self, files: &Files) -> bool {
        files.iter().all(|(rel, sha)| self.sha_of(rel) == Some(sha))
    }

    /// Covers names, kinds, modes, contents and where links lead.
    pub(super) fn hash(&self) -> String {
        let mut digest = Sha256::new();
        let mut add = |bytes: &[u8]| {
            digest.update((bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        };
        for (path, entry) in &self.entries {
            add(path.as_os_str().as_encoded_bytes());
            match entry {
                Entry::Folder { mode } => {
                    add(b"folder");
                    add(&mode.to_le_bytes());
                }
                Entry::File { sha256, mode } => {
                    add(b"file");
                    add(&mode.to_le_bytes());
                    add(sha256.as_bytes());
                }
                Entry::Link(to) => {
                    add(b"link");
                    add(to.as_os_str().as_encoded_bytes());
                }
            }
        }
        format!("{:x}", digest.finalize())
    }
}

/// Reads the folder at `root`, None when nothing is there. Links in it are noted and not followed. A link at `root`, a
/// pipe, socket or device, and a folder with too much in it are errors.
pub(super) fn scan(root: &Path) -> io::Result<Option<Tree>> {
    let meta = match fs::symlink_metadata(root) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if is_link_like(&meta) || !meta.is_dir() {
        return Err(refused("the skill is not a folder"));
    }
    let mut entries = BTreeMap::from([(PathBuf::new(), Entry::Folder { mode: mode(&meta) })]);
    let mut folders = vec![PathBuf::new()];
    let mut bytes = 0u64;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(root.join(&folder))? {
            let rel = folder.join(entry?.file_name());
            let path = root.join(&rel);
            let meta = fs::symlink_metadata(&path)?;
            let entry = if is_link_like(&meta) {
                Entry::Link(fs::read_link(&path)?)
            } else if meta.is_dir() {
                folders.push(rel.clone());
                Entry::Folder { mode: mode(&meta) }
            } else if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
                if bytes > MAX_BYTES {
                    return Err(refused("the skill folder is too large"));
                }
                Entry::File {
                    sha256: file_sha256(&path)?,
                    mode: mode(&meta),
                }
            } else {
                return Err(refused("the skill folder holds a special file"));
            };
            entries.insert(rel, entry);
            if entries.len() > MAX_ENTRIES {
                return Err(refused("the skill folder holds too many files"));
            }
        }
    }
    Ok(Some(Tree { entries }))
}

/// `root` with a `/` separated path below it. Windows does not split a `/` in every form of path.
pub(super) fn below(root: &Path, rel: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    path.extend(rel.split('/'));
    path
}

#[cfg(unix)]
fn mode(meta: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn mode(_meta: &fs::Metadata) -> u32 {
    0
}

fn refused(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}
