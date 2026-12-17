//! The cross-host lock of an attach or detach: one file inside each home `ocx-child` changes, so every GOAT host that
//! reaches the same home directory under any name takes the same lock (see the module docs of
//! [super] and the devlog `docs/design/devlog/2026-12-17-opencodex-child-link-rpc.md`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Refusal;

/// The lock file inside one of the homes `ocx-child` changes (`<home>/.goat2-child-link.lock`). Every GOAT host that
/// reaches the same home directory, through whatever `$HOME`, variable, `..` or symlinked ancestor, opens the same
/// file (the same inode) and so takes the same lock.
#[must_use]
pub fn home_lock_file(home: &Path) -> PathBuf {
    home.join(".goat2-child-link.lock")
}

/// The cross-host locks of one attach or detach, held while it lives.
pub(super) struct HomeLock {
    _files: Vec<std::fs::File>,
}

/// How long each lock is waited for. A process this host is starting can hold a copy of a lock's descriptor until it
/// execs (a fork from another thread), so a just released lock may look held for a moment; a lock another host holds
/// for its own attach or detach is still held past this.
pub(super) const HOME_LOCK_WAIT: Duration = Duration::from_secs(2);

/// Opens a home for its lock as `ocx-child` would use it: a symlinked home is refused (`ocx-child` refuses it too), a
/// missing one is created this user's alone ([create_private_leaf]), and an existing one keeps its permissions. The lock file itself is opened
/// without following a link, and anything but a regular file is refused.
fn open_home_lock(home: &Path) -> Result<std::fs::File, Refusal> {
    let is_folder = |meta: &std::fs::Metadata| meta.is_dir() && !is_link(meta);
    match std::fs::symlink_metadata(home) {
        Ok(meta) if !is_folder(&meta) => return Err(Refusal::HomeUnusable),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            create_private_leaf(home)?;
            match std::fs::symlink_metadata(home) {
                Ok(meta) if is_folder(&meta) => {}
                _ => return Err(Refusal::HomeUnusable),
            }
        }
        Err(_) => return Err(Refusal::HomeUnusable),
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    #[cfg(windows)]
    {
        /// FILE_FLAG_OPEN_REPARSE_POINT: open a link put in its place as itself, never its target.
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, OPEN_REPARSE_POINT);
    }
    let file = options
        .open(home_lock_file(home))
        .map_err(|_| Refusal::HomeUnusable)?;
    match file.metadata() {
        Ok(meta) if meta.is_file() && !is_link(&meta) => Ok(file),
        _ => Err(Refusal::HomeUnusable),
    }
}

/// Creates the missing home itself, and only it, this user's alone: missing parents are created first (existing ones,
/// and their permissions, are left as they are), then the home with an exclusive create (Unix `mkdir` 0700; Windows the
/// owner-only descriptor set by the creating handle, `owner_acl::Pinned::create`). When something got there first
/// (`AlreadyExists`) nothing is changed: the caller only checks it again.
fn create_private_leaf(home: &Path) -> Result<(), Refusal> {
    if let Some(parent) = home.parent().filter(|p| !p.as_os_str().is_empty()) {
        let mut parents = std::fs::DirBuilder::new();
        parents.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut parents, 0o700);
        parents.create(parent).map_err(|_| Refusal::HomeUnusable)?;
    }
    #[cfg(unix)]
    let created = {
        let mut leaf = std::fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut leaf, 0o700);
        leaf.create(home)
    };
    #[cfg(windows)]
    let created =
        goat2_engine_api::owner_acl::Pinned::create(home, goat2_engine_api::owner_acl::Kind::Dir)
            .map(|_pinned| ());
    #[cfg(not(any(unix, windows)))]
    let created: std::io::Result<()> = Err(std::io::Error::other("unsupported platform"));
    match created {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(Refusal::HomeUnusable),
    }
}

/// A symlink, or on Windows any reparse point (a junction too), as `ocx-child`'s `reject_symlink` refuses them.
fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        /// FILE_ATTRIBUTE_REPARSE_POINT
        const REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// The identity of a home's lock: one directory reached twice (the same home under two names) is locked once. Unix:
/// the lock file's device and inode; elsewhere the home's canonical path (it exists by now).
fn file_identity(file: &std::fs::File, home: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = file.metadata() {
            return format!("{}:{}", meta.dev(), meta.ino());
        }
    }
    let _ = file;
    std::fs::canonicalize(home)
        .unwrap_or_else(|_| home.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub(super) async fn home_lock(homes: &[PathBuf]) -> Result<HomeLock, Refusal> {
    let mut opened: Vec<(String, std::fs::File)> = Vec::with_capacity(homes.len());
    for home in homes {
        let file = open_home_lock(home)?;
        let identity = file_identity(&file, home);
        if !opened.iter().any(|(seen, _)| *seen == identity) {
            opened.push((identity, file));
        }
    }
    // A fixed order across hosts: by identity.
    opened.sort_by(|a, b| a.0.cmp(&b.0));
    let mut files = Vec::with_capacity(opened.len());
    for (_, file) in opened {
        let deadline = tokio::time::Instant::now() + HOME_LOCK_WAIT;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock)
                    if tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(_) => return Err(Refusal::Busy),
            }
        }
        files.push(file);
    }
    Ok(HomeLock { _files: files })
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    /// A missing home under a folder anyone may write to is created this user's alone (the descriptor ocx-child
    /// gives a home it creates), never with the parent's inherited entries.
    #[tokio::test]
    async fn a_missing_home_is_created_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("opencodex-home");
        drop(home_lock(std::slice::from_ref(&home)).await.unwrap());
        assert!(goat2_engine_api::owner_acl::is_owner_only(&home).unwrap());
        // One home named twice is locked once.
        let alias = dir
            .path()
            .join("opencodex-home")
            .join("..")
            .join("opencodex-home");
        assert!(home_lock(&[home.clone(), alias]).await.is_ok());
    }
}
