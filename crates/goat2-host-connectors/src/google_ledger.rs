//! Which threads received data from a Google Workspace connector, and since which line of their log.
//!
//! The MCP gateway writes an entry before it forwards a request, so an entry exists for every
//! response an engine can have seen, whatever name the engine later stores the call under. A
//! disconnect starts a thread's affected range here
//! (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md). Entries hold ids, a line number
//! and a time, never content.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::{
    GOOGLE_WORKSPACE_CONNECTOR_IDS, RunId, ThreadId, google_workspace_connector,
};
use serde::{Deserialize, Serialize};

const FOLDER: &str = "connector-access";
/// Holds the time this record began. Calls before it left no entry.
const BEGAN_FILE: &str = "began";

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
    /// The engine session (process generation) that sent the request. None: not known.
    #[serde(default)]
    pub session_generation: Option<u64>,
    /// For display and for choosing memory entries. Never decides the range: clocks can move back.
    pub at: String,
}

/// Where a thread stands when it sends a request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccessPoint {
    pub last_seq: Option<u64>,
    pub session_generation: Option<u64>,
    /// None between runs, when a background subagent calls.
    pub run_id: Option<RunId>,
}

/// Durable, one file per connector and thread, written once. Also knows, until the host stops, which
/// runs called which connector.
pub struct GoogleAccessLedger {
    dir: PathBuf,
    began: String,
    entries: Mutex<BTreeMap<(String, String), GoogleAccess>>,
    calls: Mutex<HashMap<ThreadId, Vec<Call>>>,
}

#[derive(PartialEq, Eq)]
struct Call {
    connector: &'static str,
    run_id: Option<RunId>,
    session_generation: Option<u64>,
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
        let began_path = dir.join(BEGAN_FILE);
        let began = match fs::read_to_string(&began_path) {
            Ok(began) => began,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let now = goat2_host_kit::util::now_rfc3339();
                fs::write(&began_path, &now).map_err(|e| format!("connector access: {e}"))?;
                now
            }
            Err(e) => return Err(format!("connector access: {e}")),
        };
        Ok(Self {
            dir,
            began,
            entries: Mutex::new(entries),
            calls: Mutex::default(),
        })
    }

    /// When this record began.
    pub fn began(&self) -> &str {
        &self.began
    }

    /// The connectors `thread` ever called and that were not disconnected since.
    pub fn called_by(&self, thread: &ThreadId) -> Vec<&'static str> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        GOOGLE_WORKSPACE_CONNECTOR_IDS
            .into_iter()
            .filter(|id| entries.contains_key(&key(id, thread)))
            .collect()
    }

    /// [Self::called_by], each with the last line of the thread's log at its first call.
    pub fn calls_of(&self, thread: &ThreadId) -> Vec<(&'static str, Option<u64>)> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        GOOGLE_WORKSPACE_CONNECTOR_IDS
            .into_iter()
            .filter_map(|id| Some((id, entries.get(&key(id, thread))?.after_seq)))
            .collect()
    }

    /// Record that `thread` is about to send a request to `connector_id`. Only the first one is
    /// written to disk. On an error the request must not be sent. A connector outside Google Workspace is
    /// not recorded.
    pub fn record(
        &self,
        connector_id: &str,
        thread: &ThreadId,
        point: AccessPoint,
        at: &str,
    ) -> Result<(), String> {
        let Some(connector) = google_workspace_connector(connector_id) else {
            return Ok(());
        };
        // Held across the write: a second request waits until the first one's entry is durable.
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let key = key(connector, thread);
        if entries.contains_key(&key) {
            self.note_call(connector, thread, point);
            return Ok(());
        }
        let entry = GoogleAccess {
            connector_id: connector.to_owned(),
            thread_id: thread.clone(),
            after_seq: point.last_seq,
            session_generation: point.session_generation,
            at: at.to_owned(),
        };
        self.write(&entry)
            .map_err(|e| format!("connector access entry: {e}"))?;
        entries.insert(key, entry);
        self.note_call(connector, thread, point);
        Ok(())
    }

    /// The connectors that `run_id` of this session called. A call made between runs counts for
    /// every run of its session.
    pub fn called_in(
        &self,
        thread: &ThreadId,
        run_id: &RunId,
        session_generation: Option<u64>,
    ) -> Vec<&'static str> {
        let calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        let mut called: Vec<_> = calls
            .get(thread)
            .into_iter()
            .flatten()
            .filter(|call| match &call.run_id {
                Some(run) => run == run_id,
                None => {
                    call.session_generation.is_none()
                        || call.session_generation == session_generation
                }
            })
            .map(|call| call.connector)
            .collect();
        called.sort_unstable();
        called.dedup();
        called
    }

    fn note_call(&self, connector: &'static str, thread: &ThreadId, point: AccessPoint) {
        let call = Call {
            connector,
            run_id: point.run_id,
            session_generation: point.session_generation,
        };
        let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        let calls = calls.entry(thread.clone()).or_default();
        if !calls.contains(&call) {
            calls.push(call);
        }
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

    fn at(seq: u64) -> AccessPoint {
        AccessPoint {
            last_seq: Some(seq),
            session_generation: Some(3),
            run_id: Some(RunId::new("r1")),
        }
    }

    #[test]
    fn a_run_knows_its_own_calls_and_those_made_between_runs() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = GoogleAccessLedger::open(dir.path()).unwrap();
        let (t1, r1, r2) = (thread("t1"), RunId::new("r1"), RunId::new("r2"));
        ledger
            .record("gmail", &t1, at(7), "2026-12-23T10:00:00Z")
            .unwrap();
        assert_eq!(ledger.called_in(&t1, &r1, Some(3)), ["gmail"]);
        assert!(ledger.called_in(&t1, &r2, Some(3)).is_empty());
        assert!(ledger.called_in(&thread("t2"), &r1, Some(3)).is_empty());

        let between = AccessPoint {
            run_id: None,
            ..at(9)
        };
        ledger
            .record("google-drive", &t1, between, "2026-12-23T10:01:00Z")
            .unwrap();
        assert_eq!(ledger.called_in(&t1, &r2, Some(3)), ["google-drive"]);
        assert!(ledger.called_in(&t1, &r2, Some(4)).is_empty());
        // A later run that uses the same connector again is known too, though nothing is written.
        ledger
            .record(
                "gmail",
                &t1,
                AccessPoint {
                    run_id: Some(r2.clone()),
                    ..at(20)
                },
                "2026-12-23T10:02:00Z",
            )
            .unwrap();
        assert_eq!(ledger.called_in(&t1, &r2, Some(4)), ["gmail"]);
        assert_eq!(ledger.threads("gmail")[0].after_seq, Some(7));
    }

    #[test]
    fn the_first_request_is_kept_across_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = GoogleAccessLedger::open(dir.path()).unwrap();
        ledger
            .record("gmail", &thread("t1"), at(7), "2026-12-23T10:00:00Z")
            .unwrap();
        ledger
            .record("gmail", &thread("t1"), at(90), "2026-12-23T11:00:00Z")
            .unwrap();
        ledger
            .record(
                "google-drive",
                &thread("t1"),
                at(40),
                "2026-12-23T10:30:00Z",
            )
            .unwrap();
        drop(ledger);
        let ledger = GoogleAccessLedger::open(dir.path()).unwrap();
        let gmail = ledger.threads("gmail");
        assert_eq!(gmail.len(), 1);
        assert_eq!(gmail[0].after_seq, Some(7));
        assert_eq!(gmail[0].session_generation, Some(3));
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
            .record("github", &thread("t1"), at(1), "2026-12-23T10:00:00Z")
            .unwrap();
        assert!(ledger.threads("github").is_empty());
        let left: Vec<_> = fs::read_dir(dir.path().join(FOLDER))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, [BEGAN_FILE]);
    }

    #[test]
    fn a_failed_write_is_an_error_and_leaves_no_entry() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = GoogleAccessLedger::open(dir.path()).unwrap();
        fs::remove_dir_all(dir.path().join(FOLDER)).unwrap();
        assert!(
            ledger
                .record("gmail", &thread("t1"), at(1), "2026-12-23T10:00:00Z")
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
