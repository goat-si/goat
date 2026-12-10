//! Faster worktree stat for status reads (PERF-P1-07): a private, refreshed copy of a worktree's index.
//!
//! The host runs every git with `GIT_OPTIONAL_LOCKS=0`, so a status read never writes the stat data
//! it refreshed back to the index: that write takes `index.lock`, which an agent's own git may need at
//! the same moment. Where the index's stat data is stale (a fresh checkout's racily clean entries,
//! files a build touched or copied, an APFS clone), every read hashes those files again. On a
//! 21,259-file checkout on macOS (devlog 2026-12-10-p4-e2-apfs-gitstatus-paging) one porcelain read
//! took about 355 ms on a new worktree and 1.5-1.65 s after a touch of every file, and 57 ms once the
//! stat data was fresh.
//!
//! After a slow read the host copies the index once into its own folder, refreshes the copy
//! (`update-index -q --refresh` with `GIT_INDEX_FILE` naming the copy) and points later status reads
//! at the copy for as long as the real index is still the file it copied (same device, inode, size,
//! modification and change time). The real index is never locked or written. Any change to it (an
//! agent's add, commit or checkout) retires the copy until the next slow read. A split index
//! (`sharedindex.*` beside the index) is left alone. Unix only: elsewhere reads use the real index.

#[cfg(unix)]
pub(super) use imp::*;

#[cfg(not(unix))]
mod fallback {
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    pub(in crate::forge::git_actions) const RESTAT_AFTER: Duration = Duration::MAX;
    pub(in crate::forge::git_actions) fn current_copy(_index: &Path) -> Option<PathBuf> {
        None
    }
    pub(in crate::forge::git_actions) fn forget(_index: &Path) {}
    pub(in crate::forge::git_actions) fn wants_refresh(_index: &Path) -> bool {
        false
    }
    pub(in crate::forge::git_actions) async fn refresh(
        _git: &super::super::Git,
        _root: &Path,
        _index: &Path,
    ) -> Result<(), &'static str> {
        Err("unsupported")
    }
}
#[cfg(not(unix))]
pub(super) use fallback::*;

#[cfg(unix)]
mod imp {
    use std::collections::{HashMap, HashSet};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    use sha2::{Digest, Sha256};

    use super::super::{Git, GitOptions, QUICK_TIMEOUT, non_interactive_env};

    /// A status porcelain read at least this slow starts a refresh of the copy.
    pub(in crate::forge::git_actions) const RESTAT_AFTER: Duration = Duration::from_millis(100);
    /// Copies kept at once (each the size of its index); the oldest goes first.
    const MAX_COPIES: usize = 32;

    /// What identifies one written index file: git replaces the index by renaming a new file over
    /// it, so any write changes the inode, and the times and size catch an in-place rewrite.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    struct Identity {
        dev: u64,
        ino: u64,
        len: u64,
        mtime: (i64, i64),
        ctime: (i64, i64),
    }

    fn identity(path: &Path) -> Option<Identity> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        meta.is_file().then(|| Identity {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        })
    }

    struct Copy {
        source: Identity,
        path: PathBuf,
        installed: u64,
    }

    #[derive(Default)]
    struct Copies {
        by_index: HashMap<PathBuf, Copy>,
        refreshing: HashSet<PathBuf>,
        installs: u64,
    }

    static COPIES: LazyLock<Mutex<Copies>> = LazyLock::new(Mutex::default);

    fn copies() -> std::sync::MutexGuard<'static, Copies> {
        COPIES.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The refreshed copy to read instead of `index`, when the real index is still the one copied.
    pub(in crate::forge::git_actions) fn current_copy(index: &Path) -> Option<PathBuf> {
        let now = identity(index)?;
        let copies = copies();
        let copy = copies.by_index.get(index)?;
        (copy.source == now).then(|| copy.path.clone())
    }

    /// Stop using the copy for `index` (a read through it failed); the file is overwritten by the
    /// next refresh.
    pub(in crate::forge::git_actions) fn forget(index: &Path) {
        copies().by_index.remove(index);
    }

    /// Whether a slow read of `index` should start a refresh: none running and no current copy.
    pub(in crate::forge::git_actions) fn wants_refresh(index: &Path) -> bool {
        !copies().refreshing.contains(index) && current_copy(index).is_none()
    }

    struct Refreshing(PathBuf);
    impl Drop for Refreshing {
        fn drop(&mut self) {
            copies().refreshing.remove(&self.0);
        }
    }

    /// The host's own folder for copies: created 0700, and refused unless it is a real folder this
    /// user owns with no access for others (a shared temp folder must not hand the copy to anyone).
    fn copies_dir() -> Result<PathBuf, &'static str> {
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let dir = std::env::temp_dir().join(format!("goat2-status-index-{uid}"));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("copy folder unavailable"),
        }
        let meta = std::fs::symlink_metadata(&dir).map_err(|_| "copy folder unavailable")?;
        if !meta.is_dir() || meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 {
            return Err("copy folder not private");
        }
        Ok(dir)
    }

    fn copy_name(index: &Path) -> String {
        let digest = Sha256::digest(index.as_os_str().as_encoded_bytes());
        digest[..16].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Copy `index` and refresh the copy's stat data. The caller holds the status read permit, so
    /// the refresh counts against the same two concurrent index walks as status reads.
    pub(in crate::forge::git_actions) async fn refresh(
        git: &Git,
        root: &Path,
        index: &Path,
    ) -> Result<(), &'static str> {
        if !copies().refreshing.insert(index.to_owned()) {
            return Err("already refreshing");
        }
        let _refreshing = Refreshing(index.to_owned());
        let index = index.to_owned();
        let root = root.to_owned();
        let prepared = tokio::task::spawn_blocking(move || prepare(&index).map(|p| (index, p)))
            .await
            .map_err(|_| "copy task stopped")??;
        let (index, (source, tmp, path)) = prepared;
        let mut env = non_interactive_env();
        env.push(("GIT_INDEX_FILE".to_owned(), tmp.display().to_string()));
        let out = git
            .run(
                "git_actions.status.restat_index",
                &root,
                &["update-index", "-q", "--refresh"],
                GitOptions {
                    allow_non_zero_exit: true,
                    env,
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await;
        // Exit 1 is "needs update/merge" for some entry; the copy is still written for the rest.
        let refreshed = out.is_ok_and(|out| matches!(out.exit_code, Some(0 | 1)));
        if !refreshed || identity(&index) != Some(source) || std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err("refresh did not finish on an unchanged index");
        }
        let mut copies = copies();
        copies.installs += 1;
        let installed = copies.installs;
        copies.by_index.insert(
            index,
            Copy {
                source,
                path,
                installed,
            },
        );
        while copies.by_index.len() > MAX_COPIES {
            let Some(oldest) = copies
                .by_index
                .iter()
                .min_by_key(|(_, copy)| copy.installed)
                .map(|(index, _)| index.clone())
            else {
                break;
            };
            if let Some(copy) = copies.by_index.remove(&oldest) {
                let _ = std::fs::remove_file(copy.path);
            }
        }
        Ok(())
    }

    /// Snapshot the index into a private temporary file: (identity copied, temporary, final path).
    fn prepare(index: &Path) -> Result<(Identity, PathBuf, PathBuf), &'static str> {
        let dir = index.parent().ok_or("no index folder")?;
        let shared = std::fs::read_dir(dir)
            .map_err(|_| "index folder unreadable")?
            .flatten()
            .any(|entry| {
                entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"sharedindex.")
            });
        if shared {
            return Err("split index");
        }
        let mut lock = index.as_os_str().to_owned();
        lock.push(".lock");
        if Path::new(&lock).exists() {
            return Err("index locked");
        }
        let before = identity(index).ok_or("no index")?;
        let bytes = std::fs::read(index).map_err(|_| "index unreadable")?;
        if identity(index) != Some(before) || bytes.len() as u64 != before.len {
            return Err("index changed while copying");
        }
        let copies = copies_dir()?;
        let name = copy_name(index);
        let path = copies.join(&name);
        let tmp = copies.join(format!("{name}.{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|_| "copy not writable")?;
        std::io::Write::write_all(&mut file, &bytes).map_err(|_| "copy not writable")?;
        Ok((before, tmp, path))
    }

    #[cfg(test)]
    pub(in crate::forge::git_actions) fn copy_path_for_tests(index: &Path) -> Option<PathBuf> {
        copies().by_index.get(index).map(|copy| copy.path.clone())
    }
}
