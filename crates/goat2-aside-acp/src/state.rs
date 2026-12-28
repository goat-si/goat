//! Per-profile concurrency lock, interprocess-locked session registry, and crash-recovery journal.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::catalog::SessionSelection;

/// Persisted mapping between an ACP session ID and its Aside session state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSessionRecord {
    pub acp_session_id: String,
    pub aside_session_id: Option<String>,
    pub cwd: String,
    #[serde(default)]
    pub working_dirs: Vec<String>,
    pub project_id: Option<String>,
    pub transport: String,
    #[serde(default)]
    pub remote_host_id: Option<String>,
    pub model: String,
    pub effort: String,
    pub speed: String,
    pub mode: String,
    /// The options the Aside session last ran with; they differ from the ones above after a change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_selection: Option<SessionSelection>,
    /// The effort a session in Ultrabrowse goes back to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_before_proactive: Option<String>,
    #[serde(default)]
    pub recent_summary: Vec<String>,
}

impl StoredSessionRecord {
    pub fn selection(&self) -> SessionSelection {
        SessionSelection {
            model: self.model.clone(),
            effort: self.effort.clone(),
            speed: self.speed.clone(),
            mode: self.mode.clone(),
        }
    }
}

/// Active-run entry recorded before a turn runs so orphaned sessions after `SIGKILL` can be stopped.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSessionJournalEntry {
    pub acp_session_id: String,
    pub aside_session_id: String,
    pub transport: String,
    #[serde(default)]
    pub remote_host_id: Option<String>,
    pub pid: u32,
    pub profile_key: String,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct StateStore {
    root: PathBuf,
}

impl StateStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn locks_dir(&self) -> PathBuf {
        self.root.join("locks")
    }

    pub fn sessions_path(&self) -> PathBuf {
        self.root.join("sessions.json")
    }

    pub fn active_journal_path(&self) -> PathBuf {
        self.root.join("active-sessions.json")
    }

    fn meta_lock_path(&self) -> PathBuf {
        self.locks_dir().join("__state_meta.lock")
    }

    fn with_meta_lock<T>(&self, op: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let _lock = ProfileFileLock::acquire(&self.meta_lock_path())?;
        op()
    }

    /// Acquire an exclusive advisory lock for `profile_key` without blocking the Tokio runtime.
    pub async fn lock_profile(&self, profile_key: &str) -> io::Result<ProfileFileLock> {
        let dir = self.locks_dir();
        let file_name = format!("{}.lock", sanitize_key(profile_key));
        let path = dir.join(file_name);
        tokio::task::spawn_blocking(move || ProfileFileLock::acquire(&path))
            .await
            .map_err(io::Error::other)?
    }

    /// Load persisted ACP->Aside session mappings under the metadata lock.
    pub fn load_sessions(&self) -> BTreeMap<String, StoredSessionRecord> {
        self.with_meta_lock(|| Ok(self.load_sessions_unlocked()))
            .unwrap_or_default()
    }

    fn load_sessions_unlocked(&self) -> BTreeMap<String, StoredSessionRecord> {
        let Ok(raw) = std::fs::read_to_string(self.sessions_path()) else {
            return BTreeMap::new();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    /// Save one ACP session record atomically under an interprocess metadata lock.
    pub fn upsert_session(&self, record: &StoredSessionRecord) -> io::Result<()> {
        self.with_meta_lock(|| {
            let mut map = self.load_sessions_unlocked();
            map.insert(record.acp_session_id.clone(), record.clone());
            write_json_atomic_private(&self.sessions_path(), &map)
        })
    }

    /// Remove one ACP session record atomically under an interprocess metadata lock.
    pub fn remove_session(&self, acp_session_id: &str) -> io::Result<Option<StoredSessionRecord>> {
        self.with_meta_lock(|| {
            let mut map = self.load_sessions_unlocked();
            let removed = map.remove(acp_session_id);
            write_json_atomic_private(&self.sessions_path(), &map)?;
            Ok(removed)
        })
    }

    /// Load the active-session crash-recovery journal under the metadata lock.
    pub fn load_active_journal(&self) -> Vec<ActiveSessionJournalEntry> {
        self.with_meta_lock(|| Ok(self.load_active_journal_unlocked()))
            .unwrap_or_default()
    }

    fn load_active_journal_unlocked(&self) -> Vec<ActiveSessionJournalEntry> {
        let Ok(raw) = std::fs::read_to_string(self.active_journal_path()) else {
            return Vec::new();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    /// Record an active Aside session immediately upon turn launch.
    pub fn record_active_session(&self, entry: ActiveSessionJournalEntry) -> io::Result<()> {
        self.with_meta_lock(|| {
            let mut entries = self.load_active_journal_unlocked();
            entries.retain(|e| e.aside_session_id != entry.aside_session_id);
            entries.push(entry);
            write_json_atomic_private(&self.active_journal_path(), &entries)
        })
    }

    /// Remove an active Aside session only after its turn completes or stop is confirmed.
    pub fn clear_active_session(&self, aside_session_id: &str) -> io::Result<()> {
        self.with_meta_lock(|| {
            let mut entries = self.load_active_journal_unlocked();
            let before = entries.len();
            entries.retain(|e| e.aside_session_id != aside_session_id);
            if entries.len() != before {
                write_json_atomic_private(&self.active_journal_path(), &entries)?;
            }
            Ok(())
        })
    }

    /// Inspect journal entries whose owning `aside-acp` PID is no longer alive WITHOUT deleting
    /// them first; callers must clear each entry only after backend stop succeeds.
    pub fn list_orphaned_active_sessions(&self) -> io::Result<Vec<ActiveSessionJournalEntry>> {
        self.with_meta_lock(|| {
            let entries = self.load_active_journal_unlocked();
            Ok(entries
                .into_iter()
                .filter(|entry| !is_pid_alive(entry.pid))
                .collect())
        })
    }

    /// Inspect all unresolved journal entries for `profile_key` (including entries from this PID
    /// whose prior interrupt/stop failed, or from dead PIDs) so new turns fail closed until clear.
    pub fn list_unresolved_for_profile(
        &self,
        profile_key: &str,
    ) -> io::Result<Vec<ActiveSessionJournalEntry>> {
        let my_pid = std::process::id();
        self.with_meta_lock(|| {
            let entries = self.load_active_journal_unlocked();
            Ok(entries
                .into_iter()
                .filter(|e| {
                    e.profile_key == profile_key && (e.pid == my_pid || !is_pid_alive(e.pid))
                })
                .collect())
        })
    }
}

/// Held OS advisory file lock for a single Aside profile; released on drop.
pub struct ProfileFileLock {
    file: File,
}

impl ProfileFileLock {
    fn acquire(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        lock_file_exclusive(&file)?;
        Ok(Self { file })
    }
}

impl Drop for ProfileFileLock {
    fn drop(&mut self) {
        let _ = unlock_file(&self.file);
    }
}

#[cfg(unix)]
fn lock_file_exclusive(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    loop {
        // SAFETY: `file` is a valid open file descriptor owned by this struct.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

#[cfg(unix)]
fn unlock_file(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: `file` is a valid open file descriptor owned by this struct.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn lock_file_exclusive(_file: &File) -> io::Result<()> {
    Ok(())
}

#[cfg(not(unix))]
fn unlock_file(_file: &File) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
pub fn is_pid_alive(pid: u32) -> bool {
    let Ok(raw_pid) = i32::try_from(pid) else {
        return false;
    };
    if raw_pid <= 0 {
        return false;
    }
    // SAFETY: kill(pid, 0) performs only existence/permission probing without delivering a signal.
    let rc = unsafe { libc::kill(raw_pid, 0) };
    if rc == 0 {
        return true;
    }
    matches!(io::Error::last_os_error().raw_os_error(), Some(libc::EPERM))
}

#[cfg(not(unix))]
pub fn is_pid_alive(pid: u32) -> bool {
    pid == std::process::id()
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn sanitize_key(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".to_owned()
    } else {
        cleaned
    }
}

fn write_json_atomic_private<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, bytes)?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_lists_orphans_without_deleting_until_cleared() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = StateStore::new(dir.path().to_path_buf());
        store
            .record_active_session(ActiveSessionJournalEntry {
                acp_session_id: "acp_live".to_owned(),
                aside_session_id: "ses_live".to_owned(),
                transport: "cli_fallback".to_owned(),
                remote_host_id: None,
                pid: std::process::id(),
                profile_key: "u0".to_owned(),
                started_at_ms: 1,
            })
            .expect("record live");
        store
            .record_active_session(ActiveSessionJournalEntry {
                acp_session_id: "acp_dead".to_owned(),
                aside_session_id: "ses_dead".to_owned(),
                transport: "cli_fallback".to_owned(),
                remote_host_id: None,
                pid: 999_999,
                profile_key: "u0".to_owned(),
                started_at_ms: 2,
            })
            .expect("record dead");

        let orphaned = store.list_orphaned_active_sessions().expect("list orphans");
        assert_eq!(orphaned.len(), 1);
        assert_eq!(orphaned[0].aside_session_id, "ses_dead");
        // Still persisted until explicitly cleared after successful stop.
        assert_eq!(store.load_active_journal().len(), 2);

        store
            .clear_active_session("ses_dead")
            .expect("clear after stop");
        let remaining = store.load_active_journal();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].aside_session_id, "ses_live");
    }

    #[tokio::test]
    async fn profile_lock_serializes_concurrent_acquisitions() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = StateStore::new(dir.path().to_path_buf());
        let first = store.lock_profile("u0:prof-1").await.expect("first lock");
        let store_clone = store.clone();
        let (tx, mut rx) = tokio::sync::oneshot::channel::<()>();
        let waiter = tokio::spawn(async move {
            let _second = store_clone.lock_profile("u0:prof-1").await.expect("second");
            let _ = tx.send(());
        });
        tokio::task::yield_now().await;
        assert!(rx.try_recv().is_err());
        drop(first);
        rx.await.expect("second acquired after release");
        waiter.await.expect("join");
    }
}
