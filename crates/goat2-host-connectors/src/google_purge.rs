//! The durable record of a confirmed Google Workspace disconnect, and the fence it puts on threads.
//!
//! One file per connector in `<data_dir>/connector-purge/`. It exists from the person's confirmation
//! until everything it covers is gone. While it exists the connector cannot be installed or signed in,
//! so finishing it after a restart can never reach data the person did not confirm
//! (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use goat2_contracts::{
    EngineRef, Epoch, GoogleDataPendingPurge, GoogleDisconnectResult, KeptEngineSession,
    KeptEngineSessionReason, ThreadId, google_workspace_connector,
};
use goat2_engine_api::SessionHistory;
use goat2_thread_store::Asked;
use serde::{Deserialize, Serialize};

const FOLDER: &str = "connector-purge";
const PENDING_FILE: &str = "pending-cleanup.json";
const RESULT_PREFIX: &str = "result-";
const UNPURGED_FILE: &str = "signed-out-with-data.json";

/// How far a confirmed disconnect got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PurgePhase {
    /// The person confirmed. Threads are being stopped, and the set can still grow. Nothing was
    /// rewritten.
    Confirmed,
    /// The threads, their last lines, epochs and files are final. Rewriting may have begun.
    Fenced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeJournal {
    pub connector_id: String,
    /// The names the connector was installed under.
    pub servers: Vec<String>,
    pub confirmed_at: String,
    pub phase: PurgePhase,
    pub threads: BTreeMap<ThreadId, PurgeThread>,
    /// Deleted threads whose recovery copies go.
    #[serde(default)]
    pub deleted: BTreeMap<ThreadId, DeletedThread>,
    /// Threads whose data may stay, whatever this disconnect does.
    #[serde(default)]
    pub uncertain: BTreeSet<ThreadId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedThread {
    pub since: String,
    /// The delete receipts that hold copies.
    pub receipts: Vec<String>,
    /// Engine sessions that held the data. An engine keeps them when GOAT deletes a thread.
    #[serde(default)]
    pub engine_sessions: Vec<EngineSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeThread {
    /// The first affected line. None: a fork of an affected thread that holds none of the data. Only
    /// the epochs it names change.
    pub start_seq: Option<u64>,
    /// Chooses the memory entries that go. Never decides which lines do.
    pub since: String,
    /// The last line the confirmation covers.
    pub cutoff_seq: u64,
    pub old_epoch: Epoch,
    pub new_epoch: Epoch,
    /// The blobs to delete, by name.
    pub files: Vec<String>,
    /// What the rewrite must know of the questions asked, in case it is cut short.
    #[serde(default)]
    pub asked: Asked,
    /// Whether the title repeats the one of the thread this was forked from.
    #[serde(default)]
    pub inherited_title: bool,
    /// Engine sessions that held the data.
    pub engine_sessions: Vec<EngineSession>,
    /// The log, its blobs and its search rows are done.
    pub done: bool,
}

/// One session in an engine's own store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSession {
    pub thread_id: ThreadId,
    pub instance_id: String,
    pub engine_ref: EngineRef,
    /// Which of its turns are GOAT's, read before the log is rewritten or dropped.
    #[serde(default)]
    pub history: SessionHistory,
}

/// Work left after a disconnect finished, because another program was using the file. It does not
/// keep the connector from being signed in again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PendingCleanup {
    /// GOAT's own index files still hold old pages.
    pub store: bool,
    /// Codex databases that still hold the pages of deleted sessions.
    pub databases: Vec<PathBuf>,
    /// Sessions an engine has not deleted yet.
    pub sessions: Vec<EngineSession>,
}

impl PendingCleanup {
    pub fn is_empty(&self) -> bool {
        !self.store && self.databases.is_empty() && self.sessions.is_empty()
    }
}

/// The journals of this data folder. Every read is from memory, every change is durable first.
pub struct PurgeJournals {
    dir: PathBuf,
    held: Mutex<BTreeMap<String, PurgeJournal>>,
    pending: Mutex<PendingCleanup>,
    results: Mutex<BTreeMap<String, GoogleDisconnectResult>>,
    /// Connectors signed out without a disconnect, with the first time.
    unpurged: Mutex<BTreeMap<String, String>>,
    /// Read-held while a thread is forked or restored, which can make a new thread out of old text. A
    /// disconnect takes it for writing after it put up a fence, so what began earlier has finished.
    pub changes: tokio::sync::RwLock<()>,
    /// Read-held from the moment a run asks for the fence until its start is in the log. A disconnect
    /// takes it for writing like `changes`, so its next scan sees every run that got past the fence.
    pub starts: std::sync::RwLock<()>,
    /// How many disconnects of each connector have finished since the host started.
    finished: Mutex<BTreeMap<String, u64>>,
    /// Held by the one disconnect or cleanup that runs.
    pub running: tokio::sync::Mutex<()>,
}

impl PurgeJournals {
    /// A journal that cannot be read is an error: starting without it would lift its fence.
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        let dir = data_dir.join(FOLDER);
        fs::create_dir_all(&dir).map_err(|e| format!("connector purge folder: {e}"))?;
        let mut held = BTreeMap::new();
        let mut results = BTreeMap::new();
        for id in goat2_contracts::GOOGLE_WORKSPACE_CONNECTOR_IDS {
            if let Some(result) = read(&dir.join(format!("{RESULT_PREFIX}{id}.json")))? {
                results.insert(id.to_owned(), result);
            }
            if let Some(journal) = read::<PurgeJournal>(&dir.join(format!("{id}.json")))? {
                held.insert(id.to_owned(), journal);
            }
        }
        let pending = read(&dir.join(PENDING_FILE))?.unwrap_or_default();
        let unpurged = read(&dir.join(UNPURGED_FILE))?.unwrap_or_default();
        Ok(Self {
            dir,
            held: Mutex::new(held),
            pending: Mutex::new(pending),
            results: Mutex::new(results),
            unpurged: Mutex::new(unpurged),
            changes: tokio::sync::RwLock::default(),
            starts: std::sync::RwLock::default(),
            finished: Mutex::default(),
            running: tokio::sync::Mutex::default(),
        })
    }

    pub fn get(&self, connector: &str) -> Option<PurgeJournal> {
        self.held().get(connector).cloned()
    }

    pub fn all(&self) -> Vec<PurgeJournal> {
        self.held().values().cloned().collect()
    }

    /// Wait until every fork, restore and run start that may have missed a fence has ended.
    pub async fn settle(&self) {
        drop(self.changes.write().await);
        drop(self.starts.write().unwrap_or_else(|e| e.into_inner()));
    }

    /// Whether a disconnect holds this thread: it starts no run and takes no message from an agent.
    pub fn fences(&self, thread: &ThreadId) -> bool {
        self.held()
            .values()
            .any(|journal| journal.threads.contains_key(thread))
    }

    /// Whether a disconnect of the connector `server` is installed from has not finished.
    /// `preset` is the catalogue id of a connector installed under another name.
    pub fn blocks_sign_in(&self, server: &str, preset: Option<&str>) -> bool {
        self.held().values().any(|journal| {
            journal.connector_id == server
                || preset == Some(journal.connector_id.as_str())
                || journal.servers.iter().any(|name| name == server)
        })
    }

    /// Write `journal`, replacing the connector's earlier one.
    pub fn put(&self, journal: PurgeJournal) -> Result<(), String> {
        if google_workspace_connector(&journal.connector_id).is_none() {
            return Err("not a Google Workspace connector".to_owned());
        }
        let mut held = self.held();
        self.write(&format!("{}.json", journal.connector_id), &journal)?;
        held.insert(journal.connector_id.clone(), journal);
        Ok(())
    }

    /// Whether a data folder holds an unfinished disconnect. For a host whose connector service did
    /// not open, which then has no journal to ask.
    pub fn left_in(data_dir: &Path) -> bool {
        let Ok(entries) = fs::read_dir(data_dir.join(FOLDER)) else {
            return data_dir.join(FOLDER).exists();
        };
        entries.into_iter().any(|entry| {
            entry.is_ok_and(|entry| {
                entry.file_name().to_str().is_some_and(|name| {
                    name.strip_suffix(".json")
                        .is_some_and(|id| google_workspace_connector(id).is_some())
                })
            })
        })
    }

    /// Connectors that were signed out or removed while their data stayed.
    pub fn unpurged(&self) -> Vec<GoogleDataPendingPurge> {
        self.unpurged
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(connector_id, at)| GoogleDataPendingPurge {
                connector_id: connector_id.clone(),
                signed_out_at: at.clone(),
            })
            .collect()
    }

    /// Record that `connector` is signed out while its data stays. Only a disconnect takes this back.
    pub fn note_unpurged(&self, connector: &str, at: &str) -> Result<(), String> {
        let mut held = self.unpurged.lock().unwrap_or_else(|e| e.into_inner());
        if held.contains_key(connector) {
            return Ok(());
        }
        let mut next = held.clone();
        next.insert(connector.to_owned(), at.to_owned());
        self.write(UNPURGED_FILE, &next)?;
        *held = next;
        Ok(())
    }

    /// The data of `connector` is gone.
    pub fn clear_unpurged(&self, connector: &str) -> Result<(), String> {
        let mut held = self.unpurged.lock().unwrap_or_else(|e| e.into_inner());
        if held.contains_key(connector) {
            let mut next = held.clone();
            next.remove(connector);
            self.write(UNPURGED_FILE, &next)?;
            *held = next;
        }
        Ok(())
    }

    /// What the last finished disconnect of `connector` did.
    pub fn last_result(&self, connector: &str) -> Option<GoogleDisconnectResult> {
        let mut result = self
            .results
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(connector)
            .cloned()?;
        result.pending_cleanup = !self.pending().is_empty();
        Some(result)
    }

    /// Keep the result of a disconnect for whoever asks later.
    pub fn keep_result(&self, result: GoogleDisconnectResult) -> Result<(), String> {
        let mut results = self.results.lock().unwrap_or_else(|e| e.into_inner());
        self.write(
            &format!("{RESULT_PREFIX}{}.json", result.connector_id),
            &result,
        )?;
        results.insert(result.connector_id.clone(), result);
        Ok(())
    }

    /// A later cleanup ended: replace what the kept results say of sessions that were to be tried
    /// again by how it went. `kept` are the sessions that still stay.
    pub fn retried(&self, kept: &[KeptEngineSession]) -> Result<(), String> {
        let results: Vec<_> = self
            .results
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        for mut result in results {
            let before = result.kept_engine_sessions.clone();
            result.kept_engine_sessions.retain_mut(|session| {
                if session.reason != KeptEngineSessionReason::RetryLater {
                    return true;
                }
                let now = kept
                    .iter()
                    .find(|k| k.thread_id == session.thread_id && k.engine == session.engine);
                if let Some(now) = now {
                    session.reason = now.reason.clone();
                }
                now.is_some()
            });
            if result.kept_engine_sessions != before {
                self.keep_result(result)?;
            }
        }
        Ok(())
    }

    /// Everything the journal covers is gone: remove it and lift its fence.
    pub fn finish(&self, connector: &str) -> Result<(), String> {
        let mut held = self.held();
        self.remove(&format!("{connector}.json"))?;
        held.remove(connector);
        Ok(())
    }

    /// Count a disconnect that removed everything.
    pub fn count_finished(&self, connector: &str) {
        let mut finished = self.finished.lock().unwrap_or_else(|e| e.into_inner());
        *finished.entry(connector.to_owned()).or_default() += 1;
    }

    /// How many disconnects of `connector` have finished since the host started.
    pub fn finished(&self, connector: &str) -> u64 {
        let finished = self.finished.lock().unwrap_or_else(|e| e.into_inner());
        finished.get(connector).copied().unwrap_or_default()
    }

    pub fn pending(&self) -> PendingCleanup {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_pending(&self, pending: PendingCleanup) -> Result<(), String> {
        let mut held = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.is_empty() {
            self.remove(PENDING_FILE)?;
        } else {
            self.write(PENDING_FILE, &pending)?;
        }
        *held = pending;
        Ok(())
    }

    fn held(&self) -> MutexGuard<'_, BTreeMap<String, PurgeJournal>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self, name: &str, value: &impl Serialize) -> Result<(), String> {
        let write = || -> std::io::Result<()> {
            let path = self.dir.join(name);
            let partial = path.with_extension("partial");
            let mut file = File::create(&partial)?;
            file.write_all(&serde_json::to_vec(value)?)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&partial, &path)?;
            self.sync_dir()
        };
        write().map_err(|e| format!("connector purge record: {e}"))
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        match fs::remove_file(self.dir.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("connector purge record: {e}"))
            }
            _ => self
                .sync_dir()
                .map_err(|e| format!("connector purge record: {e}")),
        }
    }

    fn sync_dir(&self) -> std::io::Result<()> {
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("connector purge record: {e}")),
    };
    serde_json::from_slice(&raw)
        .map(Some)
        .map_err(|e| format!("connector purge record: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn journal(thread: &str) -> PurgeJournal {
        PurgeJournal {
            connector_id: "gmail".into(),
            servers: vec!["work-mail".into()],
            confirmed_at: "2026-12-23T10:00:00Z".into(),
            phase: PurgePhase::Confirmed,
            threads: BTreeMap::from([(
                ThreadId::new(thread),
                PurgeThread {
                    start_seq: Some(4),
                    since: "2026-12-23T09:00:00Z".into(),
                    cutoff_seq: 9,
                    old_epoch: Epoch::new("old"),
                    new_epoch: Epoch::new("new"),
                    files: vec!["a.json".into()],
                    asked: Asked::default(),
                    inherited_title: false,
                    engine_sessions: Vec::new(),
                    done: false,
                },
            )]),
            deleted: BTreeMap::new(),
            uncertain: BTreeSet::new(),
        }
    }

    #[test]
    fn a_journal_fences_its_threads_and_blocks_sign_in_until_it_is_finished() {
        let dir = tempfile::tempdir().unwrap();
        let (t1, t2) = (ThreadId::new("t1"), ThreadId::new("t2"));
        PurgeJournals::open(dir.path())
            .unwrap()
            .put(journal("t1"))
            .unwrap();
        let journals = PurgeJournals::open(dir.path()).unwrap();
        assert_eq!(journals.get("gmail"), Some(journal("t1")));
        assert!(journals.fences(&t1) && !journals.fences(&t2));
        assert!(journals.blocks_sign_in("gmail", None));
        assert!(journals.blocks_sign_in("work-mail", None));
        assert!(journals.blocks_sign_in("other-name", Some("gmail")));
        assert!(!journals.blocks_sign_in("google-drive", Some("google-drive")));

        journals.finish("gmail").unwrap();
        assert!(!journals.fences(&t1) && !journals.blocks_sign_in("gmail", None));
        let journals = PurgeJournals::open(dir.path()).unwrap();
        assert!(journals.all().is_empty());
    }

    #[test]
    fn pending_cleanup_does_not_block_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let journals = PurgeJournals::open(dir.path()).unwrap();
        let pending = PendingCleanup {
            databases: vec!["/synthetic/thread_history_1.sqlite".into()],
            ..PendingCleanup::default()
        };
        journals.set_pending(pending.clone()).unwrap();
        let journals = PurgeJournals::open(dir.path()).unwrap();
        assert_eq!(journals.pending(), pending);
        assert!(!journals.blocks_sign_in("gmail", None));
        journals.set_pending(PendingCleanup::default()).unwrap();
        assert!(
            PurgeJournals::open(dir.path())
                .unwrap()
                .pending()
                .is_empty()
        );
    }

    #[test]
    fn an_unreadable_journal_stops_the_start_and_a_failed_write_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let journals = PurgeJournals::open(dir.path()).unwrap();
        assert!(!PurgeJournals::left_in(dir.path()));
        fs::write(dir.path().join(FOLDER).join("gmail.json"), b"{").unwrap();
        assert!(PurgeJournals::left_in(dir.path()));
        assert!(PurgeJournals::open(dir.path()).is_err());
        fs::remove_dir_all(dir.path().join(FOLDER)).unwrap();
        assert!(journals.put(journal("t1")).is_err());
        assert!(journals.all().is_empty());
    }
}
