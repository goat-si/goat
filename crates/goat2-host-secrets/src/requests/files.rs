//! Values delivered as files: one owner-only folder per thread, each file gone within an hour.
//!
//! The folder is `<data dir>/secret-files/<thread>/`, beside `secrets/`, so a sandbox can show an
//! agent its own thread's folder and keep the secret store and other threads' files hidden.

use super::*;
use crate::store::write_exclusive;
use goat2_engine_api::private_fs;
use sha2::{Digest, Sha256};

pub(crate) const TURN_FILES_FOLDER: &str = "secret-files";
const PARTIAL_SUFFIX: &str = ".partial";
/// How often a waiting timer looks at the wall clock.
const FILE_AGE_CHECK: std::time::Duration = std::time::Duration::from_secs(60);

/// Where delivered files live.
pub(super) struct TurnFiles {
    root: PathBuf,
    /// The one flat folder earlier versions used. Only swept.
    earlier: PathBuf,
}

impl TurnFiles {
    /// Beside a store folder named `secrets`; inside any other store folder, so nothing is ever
    /// created next to a folder this service does not know.
    pub(super) fn for_store(store_dir: &Path) -> Self {
        let beside = store_dir
            .file_name()
            .filter(|name| *name == "secrets")
            .and_then(|_| store_dir.parent());
        Self {
            root: beside.unwrap_or(store_dir).join(TURN_FILES_FOLDER),
            earlier: store_dir.join("files"),
        }
    }

    pub(super) fn thread_dir(&self, thread_id: &ThreadId) -> PathBuf {
        self.root.join(thread_folder(thread_id.as_str()))
    }

    fn ensure(&self, thread_id: &ThreadId) -> std::io::Result<PathBuf> {
        let dir = self.thread_dir(thread_id);
        for folder in [&self.root, &dir] {
            refuse_link_or_file(folder)?;
            private_fs::create_private_dir_all(folder)?;
            refuse_link_or_file(folder)?;
        }
        Ok(dir)
    }

    /// Every folder that may hold delivered files. Links are never followed.
    fn folders(&self) -> Vec<PathBuf> {
        let mut folders = vec![self.earlier.clone()];
        if refuse_link_or_file(&self.root).is_ok()
            && let Ok(entries) = std::fs::read_dir(&self.root)
        {
            folders.extend(entries.flatten().map(|entry| entry.path()));
        }
        folders.retain(|folder| {
            std::fs::symlink_metadata(folder)
                .is_ok_and(|m| m.is_dir() && !private_fs::is_link_or_reparse_point(&m))
        });
        folders
    }

    pub(super) fn sweep(&self, now: i64) -> usize {
        self.folders()
            .iter()
            .map(|folder| sweep_files(folder, now))
            .sum()
    }
}

/// The thread id when it is a plain lower-case name, else its digest: an id can neither leave the
/// folder nor meet another id on a file system that ignores case.
fn thread_folder(id: &str) -> String {
    let plain = (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'));
    if plain {
        return id.to_owned();
    }
    let digest = Sha256::digest(id.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("t-{hex}")
}

fn refuse_link_or_file(folder: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(folder) {
        Ok(meta) if meta.is_dir() && !private_fs::is_link_or_reparse_point(&meta) => Ok(()),
        Ok(_) => Err(std::io::Error::other("expected a folder")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The names this service writes: 32 lower-case hex digits, and the same with `.partial`.
fn is_delivered_name(name: &str) -> bool {
    let hex = name.strip_suffix(PARTIAL_SUFFIX).unwrap_or(name);
    hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn delivered_files(dir: &Path) -> Vec<std::fs::DirEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(is_delivered_name))
        .collect()
}

/// A fresh `.partial` opened exclusively and owner-only, then renamed into place (v1 :580-593).
pub(super) fn write_value_file(file: &Path, value: &[u8]) -> std::io::Result<()> {
    let mut partial = file.as_os_str().to_owned();
    partial.push(PARTIAL_SUFFIX);
    let partial = PathBuf::from(partial);
    match std::fs::remove_file(&partial) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // A write or rename failure removes the partial copy at once: nothing of the value stays
    // outside the store (v1 left it to the retry or the sweep).
    let written =
        write_exclusive(&partial, value, false).and_then(|()| std::fs::rename(&partial, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// Files (and partial copies) past their time, by modification time (v1 `sweepExpiredFiles`).
fn sweep_files(dir: &Path, now: i64) -> usize {
    let mut removed = 0;
    for entry in delivered_files(dir) {
        // A partial copy is left only by a write that ended badly: gone after a minute.
        let partial = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with(PARTIAL_SUFFIX));
        let keep_for = if partial {
            crate::store::STALE_TEMPORARY_MS
        } else {
            SECRET_FILE_TTL_MS
        };
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        if modified.is_some_and(|mtime| now - mtime <= keep_for) {
            continue;
        }
        if std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn modified(file: &Path) -> Option<std::time::SystemTime> {
    std::fs::symlink_metadata(file)
        .and_then(|m| m.modified())
        .ok()
}

impl SecretRequests {
    /// The owner-only folder this thread's delivered files go to, created when missing. The host
    /// asks for it before an agent starts, so a sandbox can show exactly this folder.
    pub fn ensure_turn_files_dir(
        &self,
        thread_id: &ThreadId,
    ) -> Result<PathBuf, SecretRequestError> {
        let files = self.turn_files.as_ref().ok_or(Reason::StoreFailed)?;
        files.ensure(thread_id).map_err(|_| {
            tracing::warn!(
                target: "goat2_host_secrets::requests",
                "Could not prepare a thread's secret file folder"
            );
            Reason::StoreFailed.into()
        })
    }

    /// Deletes every file delivered to this thread, for the end of its turn, and returns how many
    /// went. The folder stays: a sandbox may hold a mount on it. A file that cannot be deleted is
    /// left to its timer and the sweep.
    pub fn cleanup_turn_files(&self, thread_id: &ThreadId) -> usize {
        let Some(files) = &self.turn_files else {
            return 0;
        };
        let _guard = self.lock();
        let dir = files.thread_dir(thread_id);
        if [&files.root, &dir]
            .into_iter()
            .any(|f| refuse_link_or_file(f).is_err())
        {
            return 0;
        }
        delivered_files(&dir)
            .into_iter()
            .filter(|entry| std::fs::remove_file(entry.path()).is_ok())
            .count()
    }

    /// Where a delivered file is or will be. `None` when a folder on the way is a link or a file.
    pub(super) fn turn_file(&self, thread_id: &ThreadId, hex: &str) -> Option<PathBuf> {
        let files = self.turn_files.as_ref()?;
        let dir = files.thread_dir(thread_id);
        refuse_link_or_file(&files.root).ok()?;
        refuse_link_or_file(&dir).ok()?;
        Some(dir.join(hex))
    }

    /// Deletes one delivered file, in this layout or the earlier one, with a partial copy. False
    /// when there is none. Call under the lock.
    pub(super) fn discard_file(&self, thread_id: &ThreadId, hex: &str) -> std::io::Result<bool> {
        let Some(files) = &self.turn_files else {
            return Ok(false);
        };
        let dir = files.thread_dir(thread_id);
        for folder in [&files.root, &dir, &files.earlier] {
            refuse_link_or_file(folder)?;
        }
        let mut removed = false;
        for folder in [&dir, &files.earlier] {
            for name in [hex.to_owned(), format!("{hex}{PARTIAL_SUFFIX}")] {
                match std::fs::remove_file(folder.join(name)) {
                    Ok(()) => removed = true,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(removed)
    }

    /// Timers for files an earlier process left, for the rest of their hour.
    pub(super) fn schedule_existing_files(&self) {
        let Some(files) = &self.turn_files else {
            return;
        };
        for folder in files.folders() {
            for entry in delivered_files(&folder) {
                self.schedule_removal(entry.path());
            }
        }
    }

    /// Deletes `file` when its hour ends: the host sweeps only hourly, which alone would allow
    /// almost two. The timer's clock can stop while the computer sleeps, so the file's age by the
    /// wall clock is checked every minute too. A file written again at the same path has its own
    /// timer. Without a runtime (tests, command line) the sweep is the only limit.
    pub(super) fn schedule_removal(&self, file: PathBuf) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let Some(written) = modified(&file) else {
            return;
        };
        let at_start = std::time::Duration::from_millis(SECRET_FILE_TTL_MS.unsigned_abs())
            .saturating_sub(written.elapsed().unwrap_or_default());
        let now = self.now.clone();
        let started = now();
        let left = move || {
            let passed = u64::try_from(now().saturating_sub(started)).unwrap_or_default();
            at_start.saturating_sub(std::time::Duration::from_millis(passed))
        };
        let consume_lock = self.consume_lock.clone();
        runtime.spawn(async move {
            let deadline = tokio::time::Instant::now() + left();
            loop {
                let wait = deadline
                    .saturating_duration_since(tokio::time::Instant::now())
                    .min(left());
                if wait.is_zero() {
                    break;
                }
                tokio::time::sleep(wait.min(FILE_AGE_CHECK)).await;
            }
            let _guard = consume_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if modified(&file) == Some(written) && std::fs::remove_file(&file).is_err() {
                tracing::warn!(
                    target: "goat2_host_secrets::requests",
                    "Could not delete an expired secret file"
                );
            }
        });
    }
}
