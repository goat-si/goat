//! Faster worktree stat for status reads (PERF-P1-07): a private, refreshed copy of a worktree's index.
//!
//! The host runs every git with GIT_OPTIONAL_LOCKS=0, so a status read never writes the stat data
//! it refreshed back to the index: that write takes index.lock, which an agent's own git may need at
//! the same moment. Where the index's stat data is stale (a fresh checkout's racily clean entries,
//! files a build touched or copied, an APFS clone), every read hashes those files again. On a
//! 21,259-file checkout on macOS (devlog 2026-12-10-p4-e2-apfs-gitstatus-paging) one porcelain read
//! took about 355 ms on a new worktree and 1.5-1.65 s after a touch of every file, and 57 ms once the
//! stat data was fresh.
//!
//! After a slow read the host copies the index once into its own folder, refreshes the copy
//! (update-index -q --refresh with GIT_INDEX_FILE naming the copy) and points later status reads
//! at the copy for as long as the real index is still the file it copied (same device, inode, size,
//! modification and change time). The real index is never locked or written. Any change to it (an
//! agent's add, commit or checkout) retires the copy until the next slow read. A split index
//! (sharedindex.* beside the index) is left alone. Unix only: elsewhere reads use the real index.
//!
//! Git reads a missing GIT_INDEX_FILE as an empty index and still succeeds (every tracked file
//! "deleted"), so a copy file is never removed while a read holds it: each install has its own file
//! name, [IndexCopy] pins it, and the file goes when the last pin does. A read also checks that its
//! copy is still the file installed ([IndexCopy::intact]) and otherwise answers from the real index,
//! for a temp-folder cleaner that removes files behind the host's back.
//!
//! Off unless GOAT2_STATUS_INDEX_COPY=1 (owner decision pending, devlog "Review round 2"): a
//! refreshed copy trusts stat data the stale real index would have re-hashed, so an equal-size edit
//! that restores the file's old mtime (and, with core.trustctime=false, any later such edit) reads
//! clean through the copy while the real index reports it modified, as it would after any git that
//! refreshes the real index. A copy is trusted for at most [MAX_AGE], which bounds that window.

#[cfg(unix)]
pub(super) use imp::*;

#[cfg(not(unix))]
mod fallback {
    use std::path::Path;
    use std::time::Duration;
    pub(in crate::forge::git_actions) const RESTAT_AFTER: Duration = Duration::MAX;
    pub(in crate::forge::git_actions) enum IndexCopy {}
    /// Like the Unix copy, dropping one releases its pin, so a caller's early `drop(copy)` reads
    /// the same on every platform (there is never a value here to drop).
    impl Drop for IndexCopy {
        fn drop(&mut self) {
            match *self {}
        }
    }
    impl IndexCopy {
        pub(in crate::forge::git_actions) fn path(&self) -> &Path {
            match *self {}
        }
        pub(in crate::forge::git_actions) fn intact(&self) -> bool {
            match *self {}
        }
    }
    pub(in crate::forge::git_actions) fn current_copy(_index: &Path) -> Option<IndexCopy> {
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
    use std::sync::{Arc, LazyLock, Mutex, Once};
    use std::time::Duration;

    use sha2::{Digest, Sha256};

    use super::super::{Git, GitOptions, QUICK_TIMEOUT, non_interactive_env};

    /// A status porcelain read at least this slow starts a refresh of the copy.
    pub(in crate::forge::git_actions) const RESTAT_AFTER: Duration = Duration::from_millis(100);
    /// Copies kept at once (each the size of its index); the oldest goes first.
    const MAX_COPIES: usize = 32;
    /// How long a copy is trusted before the next slow read refreshes a new one from the real index
    /// (which re-hashes whatever the copy's stat data was hiding).
    pub(in crate::forge::git_actions) const MAX_AGE: Duration = Duration::from_secs(30);

    /// GOAT2_STATUS_INDEX_COPY=1 turns copies on (read once per process); tests always use them.
    fn enabled() -> bool {
        if cfg!(test) {
            return true;
        }
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ENABLED.get_or_init(|| {
            std::env::var_os("GOAT2_STATUS_INDEX_COPY").is_some_and(|value| value == "1")
        })
    }

    /// What identifies one written file: git replaces the index by renaming a new file over it, so
    /// any write changes the inode, and the times and size catch an in-place rewrite.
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

    /// One installed copy file; removed when the last holder lets go.
    struct CopyFile {
        path: PathBuf,
        written: Identity,
    }

    impl Drop for CopyFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// A pinned copy: its file stays on disk while this is held.
    #[derive(Clone)]
    pub(in crate::forge::git_actions) struct IndexCopy(Arc<CopyFile>);

    impl IndexCopy {
        pub(in crate::forge::git_actions) fn path(&self) -> &Path {
            &self.0.path
        }

        /// Whether the file is still the one installed. Checked after a read through it: if it is
        /// not, git may have read nothing (an empty index) and the answer is not used.
        pub(in crate::forge::git_actions) fn intact(&self) -> bool {
            identity(&self.0.path) == Some(self.0.written)
        }
    }

    struct Installed {
        source: Identity,
        copy: IndexCopy,
        order: u64,
        at: std::time::Instant,
    }

    #[derive(Default)]
    struct Copies {
        by_index: HashMap<PathBuf, Installed>,
        refreshing: HashSet<PathBuf>,
        installs: u64,
    }

    static COPIES: LazyLock<Mutex<Copies>> = LazyLock::new(Mutex::default);

    fn copies() -> std::sync::MutexGuard<'static, Copies> {
        COPIES.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The refreshed copy to read instead of index, when the real index is still the one copied.
    pub(in crate::forge::git_actions) fn current_copy(index: &Path) -> Option<IndexCopy> {
        if !enabled() {
            return None;
        }
        let now = identity(index)?;
        let copies = copies();
        let installed = copies.by_index.get(index)?;
        (installed.source == now && installed.at.elapsed() < MAX_AGE)
            .then(|| installed.copy.clone())
    }

    /// Stop using the copy for index; its file goes once no read holds it.
    pub(in crate::forge::git_actions) fn forget(index: &Path) {
        let removed = copies().by_index.remove(index);
        drop(removed);
    }

    /// Whether a slow read of index should start a refresh: none running and no current copy.
    pub(in crate::forge::git_actions) fn wants_refresh(index: &Path) -> bool {
        enabled() && !copies().refreshing.contains(index) && current_copy(index).is_none()
    }

    struct Refreshing(PathBuf);
    impl Drop for Refreshing {
        fn drop(&mut self) {
            copies().refreshing.remove(&self.0);
        }
    }

    /// A private folder: created 0700, and refused unless it is a real folder this user owns with
    /// no access for others (a shared temp folder must not hand the copy to anyone).
    fn private_dir(dir: &Path, uid: u32) -> Result<(), &'static str> {
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("copy folder unavailable"),
        }
        let meta = std::fs::symlink_metadata(dir).map_err(|_| "copy folder unavailable")?;
        if !meta.is_dir() || meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 {
            return Err("copy folder not private");
        }
        Ok(())
    }

    /// This host process's folder for copies, inside the user's: <temp>/goat2-status-index-<uid>/<pid>.
    /// Once per process, folders of host processes that are gone are removed.
    fn copies_dir() -> Result<PathBuf, &'static str> {
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let base = std::env::temp_dir().join(format!("goat2-status-index-{uid}"));
        private_dir(&base, uid)?;
        static SWEEP: Once = Once::new();
        SWEEP.call_once(|| sweep_gone_processes(&base));
        let own = base.join(std::process::id().to_string());
        private_dir(&own, uid)?;
        Ok(own)
    }

    fn sweep_gone_processes(base: &Path) {
        let Ok(entries) = std::fs::read_dir(base) else {
            return;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<libc::pid_t>().ok())
                .filter(|pid| *pid > 0 && *pid as u32 != std::process::id())
            else {
                continue;
            };
            // SAFETY: signal 0 only checks that the process exists.
            let gone = unsafe { libc::kill(pid, 0) } == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            if gone {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    fn copy_name(index: &Path, install: u64) -> String {
        let digest = Sha256::digest(index.as_os_str().as_encoded_bytes());
        let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
        format!("{hex}.{install}")
    }

    /// Copy index and refresh the copy's stat data. The caller holds the status read permit, so
    /// the refresh counts against the same two concurrent index walks as status reads.
    pub(in crate::forge::git_actions) async fn refresh(
        git: &Git,
        root: &Path,
        index: &Path,
    ) -> Result<(), &'static str> {
        let install = {
            let mut copies = copies();
            if !copies.refreshing.insert(index.to_owned()) {
                return Err("already refreshing");
            }
            copies.installs += 1;
            copies.installs
        };
        let _refreshing = Refreshing(index.to_owned());
        let index = index.to_owned();
        let root = root.to_owned();
        let prepared =
            tokio::task::spawn_blocking(move || prepare(&index, install).map(|p| (index, p)))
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
        let Some(written) = identity(&path) else {
            let _ = std::fs::remove_file(&path);
            return Err("copy vanished");
        };
        let copy = IndexCopy(Arc::new(CopyFile { path, written }));
        let mut copies = copies();
        let replaced = copies.by_index.insert(
            index,
            Installed {
                source,
                copy,
                order: install,
                at: std::time::Instant::now(),
            },
        );
        let mut retired = vec![replaced];
        while copies.by_index.len() > MAX_COPIES {
            let Some(oldest) = copies
                .by_index
                .iter()
                .min_by_key(|(_, installed)| installed.order)
                .map(|(index, _)| index.clone())
            else {
                break;
            };
            retired.push(copies.by_index.remove(&oldest));
        }
        drop(copies);
        // Files of retired copies go here, or later when the last read holding one finishes.
        drop(retired);
        Ok(())
    }

    /// Snapshot the index into a private temporary file: (identity copied, temporary, final path).
    fn prepare(index: &Path, install: u64) -> Result<(Identity, PathBuf, PathBuf), &'static str> {
        goat2_host_kit::fenced_files::named_by_git::check_place(index)
            .map_err(|_| "Vault fence refused the index folder")?;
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
        let mut source = goat2_host_kit::fenced_files::named_by_git::open(index)
            .map_err(|_| "index unreadable or refused by the Vault fence")?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut source, &mut bytes).map_err(|_| "index unreadable")?;
        if identity(index) != Some(before) || bytes.len() as u64 != before.len {
            return Err("index changed while copying");
        }
        let copies = copies_dir()?;
        let name = copy_name(index, install);
        let path = copies.join(&name);
        let tmp = copies.join(format!("{name}.tmp"));
        let _ = std::fs::remove_file(&tmp);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|_| "copy not writable")?;
        if std::io::Write::write_all(&mut file, &bytes).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err("copy not writable");
        }
        Ok((before, tmp, path))
    }

    #[cfg(test)]
    pub(in crate::forge::git_actions) fn copy_path_for_tests(index: &Path) -> Option<PathBuf> {
        copies()
            .by_index
            .get(index)
            .map(|installed| installed.copy.path().to_owned())
    }

    /// Make the copy of index look older than [MAX_AGE].
    #[cfg(test)]
    pub(in crate::forge::git_actions) fn expire_copy_for_tests(index: &Path) {
        if let Some(installed) = copies().by_index.get_mut(index) {
            installed.at -= MAX_AGE;
        }
    }
}
