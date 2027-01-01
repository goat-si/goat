//! Per-session turn lock, interprocess-locked session registry, and crash-recovery journal.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, TryLockError};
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
    /// The folders the Aside session was told about. Records written before the field existed have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_dirs: Option<Vec<String>>,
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
    /// The last update of them was not confirmed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub options_unconfirmed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told_goat_tools: bool,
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

    fn expired_sign_ins_path(&self) -> PathBuf {
        self.root.join("expired-sign-ins.json")
    }

    /// When a turn found the sign-in of a connected provider expired, in epoch milliseconds by
    /// `<account>/<provider>`.
    pub(crate) fn expired_sign_ins(&self) -> BTreeMap<String, u64> {
        let raw = std::fs::read(self.expired_sign_ins_path()).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_default()
    }

    /// Keeps or removes one of them.
    pub(crate) fn set_sign_in_expired(
        &self,
        key: &str,
        since: Option<SystemTime>,
    ) -> io::Result<()> {
        if since.is_none() && !self.expired_sign_ins().contains_key(key) {
            return Ok(());
        }
        self.with_meta_lock(|| {
            let mut all = self.expired_sign_ins();
            match since.and_then(|at| at.duration_since(UNIX_EPOCH).ok()) {
                Some(at) => all.insert(key.to_owned(), at.as_millis() as u64),
                None => all.remove(key),
            };
            write_json_atomic_private(&self.expired_sign_ins_path(), &all)
        })
    }

    fn meta_lock_path(&self) -> PathBuf {
        self.locks_dir().join("__state_meta.lock")
    }

    fn with_meta_lock<T>(&self, op: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let _lock = StateFileLock::acquire(&self.meta_lock_path())?;
        op()
    }

    fn session_lock_path(&self, acp_session_id: &str) -> PathBuf {
        let file_name = format!("session-{}.lock", sanitize_key(acp_session_id));
        self.locks_dir().join(file_name)
    }

    /// Waits for the lock that the turn of a session holds, in any process. Turns of different sessions
    /// run beside each other: one may wait for another it started.
    pub async fn lock_session(&self, acp_session_id: &str) -> io::Result<StateFileLock> {
        let path = self.session_lock_path(acp_session_id);
        tokio::task::spawn_blocking(move || StateFileLock::acquire(&path))
            .await
            .map_err(io::Error::other)?
    }

    /// The same lock, or None while a turn of the session holds it.
    pub fn try_lock_session(&self, acp_session_id: &str) -> io::Result<Option<StateFileLock>> {
        StateFileLock::try_acquire(&self.session_lock_path(acp_session_id))
    }

    /// Removes the lock file of a deleted session.
    pub fn remove_session_lock(&self, acp_session_id: &str) {
        let _ = std::fs::remove_file(self.session_lock_path(acp_session_id));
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

    /// The runs a session left behind (a stop that failed, or a process that died). Only for the holder of
    /// the session's lock: without it, one of them may be the live turn. Runs of other sessions are
    /// theirs and are never in here.
    pub fn list_unresolved_for_session(
        &self,
        acp_session_id: &str,
    ) -> io::Result<Vec<ActiveSessionJournalEntry>> {
        self.with_meta_lock(|| {
            let mut entries = self.load_active_journal_unlocked();
            entries.retain(|entry| entry.acp_session_id == acp_session_id);
            Ok(entries)
        })
    }
}

/// An exclusive advisory file lock, released on drop.
pub struct StateFileLock {
    _file: File,
}

impl StateFileLock {
    fn open(path: &Path) -> io::Result<File> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)
    }

    fn acquire(path: &Path) -> io::Result<Self> {
        let file = Self::open(path)?;
        loop {
            match file.lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
    }

    fn try_acquire(path: &Path) -> io::Result<Option<Self>> {
        let file = Self::open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(err)) => Err(err),
        }
    }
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
    async fn turns_of_one_session_take_turns_and_other_sessions_do_not_wait() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = StateStore::new(dir.path().to_path_buf());
        let first = store.lock_session("acp_a").await.expect("first lock");
        assert!(store.try_lock_session("acp_a").expect("try").is_none());
        assert!(store.try_lock_session("acp_b").expect("try").is_some());
        let store_clone = store.clone();
        let (tx, mut rx) = tokio::sync::oneshot::channel::<()>();
        let waiter = tokio::spawn(async move {
            let _second = store_clone.lock_session("acp_a").await.expect("second");
            let _ = tx.send(());
        });
        tokio::task::yield_now().await;
        assert!(rx.try_recv().is_err());
        drop(first);
        rx.await.expect("second acquired after release");
        waiter.await.expect("join");
    }
}
