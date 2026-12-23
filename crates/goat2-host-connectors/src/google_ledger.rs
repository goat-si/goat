//! Which threads received data from a Google Workspace connector, and since which line of their log.
//!
//! The MCP gateway writes an entry before it forwards a request, so an entry exists for every
//! response an engine can have seen, whatever name the engine later stores the call under. A
//! disconnect starts a thread's affected range here
//! (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md). Entries hold ids, a line number
//! and a time, never content.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::{ThreadId, google_workspace_connector};
use serde::{Deserialize, Serialize};

const FOLDER: &str = "connector-access";

/// The first request a thread sent to one connector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAccess {
    /// The catalogue id, also when the connector was installed under another name.
    pub connector_id: String,
    pub thread_id: ThreadId,
    /// The last line of the thread's log when the request left. What the connector returned can
    /// only appear after it. None: the log's position was not known.
    pub after_seq: Option<u64>,
    /// For display and for choosing memory entries. Never decides the range: clocks can move back.
    pub at: String,
}

/// Durable, one file per connector and thread, written once.
pub struct GoogleAccessLedger {
    dir: PathBuf,
    entries: Mutex<BTreeMap<(String, String), GoogleAccess>>,
}

impl GoogleAccessLedger {
    /// Open `<data_dir>/connector-access/`. An entry that cannot be read is an error: ignoring it
    /// would leave data out of a disconnect.
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        let dir = data_dir.join(FOLDER);
        fs::create_dir_all(&dir).map_err(|e| format!("connector access folder: {e}"))?;
        let mut entries = BTreeMap::new();
        for file in fs::read_dir(&dir).map_err(|e| format!("connector access folder: {e}"))? {
            let path = file
                .map_err(|e| format!("connector access folder: {e}"))?
                .path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let entry: GoogleAccess = fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|raw| serde_json::from_slice(&raw).map_err(|e| e.to_string()))
                .map_err(|e| format!("connector access entry: {e}"))?;
            entries.insert(key(&entry.connector_id, &entry.thread_id), entry);
        }
        Ok(Self {
            dir,
            entries: Mutex::new(entries),
        })
    }

    /// Record that `thread` is about to send a request to `connector_id`. Only the first one is
    /// written. On an error the request must not be sent. A connector outside Google Workspace is
    /// not recorded.
    pub fn record(
        &self,
        connector_id: &str,
        thread: &ThreadId,
        after_seq: Option<u64>,
        at: &str,
    ) -> Result<(), String> {
        let Some(connector) = google_workspace_connector(connector_id) else {
            return Ok(());
        };
        // Held across the write: a second request waits until the first one's entry is durable.
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let key = key(connector, thread);
        if entries.contains_key(&key) {
            return Ok(());
        }
        let entry = GoogleAccess {
            connector_id: connector.to_owned(),
            thread_id: thread.clone(),
            after_seq,
            at: at.to_owned(),
        };
        self.write(&entry)
            .map_err(|e| format!("connector access entry: {e}"))?;
        entries.insert(key, entry);
        Ok(())
    }

    /// Every thread that sent a request to `connector_id`.
    pub fn threads(&self, connector_id: &str) -> Vec<GoogleAccess> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|entry| entry.connector_id == connector_id)
            .cloned()
            .collect()
    }

    /// Forget a thread's entry once its data is purged.
    pub fn forget(&self, connector_id: &str, thread: &ThreadId) -> Result<(), String> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        match fs::remove_file(self.path(connector_id, thread)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("connector access entry: {e}"));
            }
            _ => {}
        }
        entries.remove(&key(connector_id, thread));
        Ok(())
    }

    /// Thread ids are folder names (letters, digits, `.`, `_`, `-`), so they are safe here too.
    fn path(&self, connector_id: &str, thread: &ThreadId) -> PathBuf {
        self.dir
            .join(format!("{connector_id}--{}.json", thread.as_str()))
    }

    fn write(&self, entry: &GoogleAccess) -> std::io::Result<()> {
        if entry.thread_id.as_str().contains(['/', '\\']) {
            return Err(std::io::Error::other("the thread id is not a file name"));
        }
        let path = self.path(&entry.connector_id, &entry.thread_id);
        let partial = path.with_extension("partial");
        let mut file = File::create(&partial)?;
        file.write_all(&serde_json::to_vec(entry)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&partial, &path)?;
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

fn key(connector_id: &str, thread: &ThreadId) -> (String, String) {
    (connector_id.to_owned(), thread.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: &str) -> ThreadId {
        ThreadId::new(id)
    }

    #[test]
    fn the_first_request_is_kept_across_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = GoogleAccessLedger::open(dir.path()).unwrap();
        ledger
            .record("gmail", &thread("t1"), Some(7), "2026-12-23T10:00:00Z")
            .unwrap();
        ledger
            .record("gmail", &thread("t1"), Some(90), "2026-12-23T11:00:00Z")
            .unwrap();
        ledger
            .record(
                "google-drive",
                &thread("t1"),
                Some(40),
                "2026-12-23T10:30:00Z",
            )
            .unwrap();
        drop(ledger);
        let ledger = GoogleAccessLedger::open(dir.path()).unwrap();
        let gmail = ledger.threads("gmail");
        assert_eq!(gmail.len(), 1);
        assert_eq!(gmail[0].after_seq, Some(7));
        assert_eq!(ledger.threads("google-drive")[0].after_seq, Some(40));

        ledger.forget("gmail", &thread("t1")).unwrap();
        ledger.forget("gmail", &thread("t1")).unwrap();
        drop(ledger);
        let ledger = GoogleAccessLedger::open(dir.path()).unwrap();
        assert!(ledger.threads("gmail").is_empty());
        assert_eq!(ledger.threads("google-drive").len(), 1);
    }

    #[test]
    fn another_connector_is_not_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = GoogleAccessLedger::open(dir.path()).unwrap();
        ledger
            .record("github", &thread("t1"), Some(1), "2026-12-23T10:00:00Z")
            .unwrap();
        assert!(ledger.threads("github").is_empty());
        assert_eq!(fs::read_dir(dir.path().join(FOLDER)).unwrap().count(), 0);
    }

    #[test]
    fn a_failed_write_is_an_error_and_leaves_no_entry() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = GoogleAccessLedger::open(dir.path()).unwrap();
        fs::remove_dir_all(dir.path().join(FOLDER)).unwrap();
        assert!(
            ledger
                .record("gmail", &thread("t1"), Some(1), "2026-12-23T10:00:00Z")
                .is_err()
        );
        assert!(ledger.threads("gmail").is_empty());
    }

    #[test]
    fn an_unreadable_entry_is_reported_and_not_skipped() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(FOLDER)).unwrap();
        fs::write(dir.path().join(FOLDER).join("gmail--t1.json"), b"{").unwrap();
        assert!(GoogleAccessLedger::open(dir.path()).is_err());
    }
}
