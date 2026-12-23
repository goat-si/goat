//! The sessions this machine started: `<data dir>/cloud/sessions.json`, readable by this user only.
//!
//! A row is written before the provider is called, so a start whose answer was lost is still listed. No row holds a prompt,
//! a credential or a remote's address.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_contracts::{CloudAgentLifecycle, CloudAgentSessionState};
use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_host_kit::durable_fs::write_file_atomic_with_mode;
use serde::{Deserialize, Serialize};

use super::lifecycle::{is_open, settle_run};

/// Rows kept. Rows of sessions that may still cost money come on top.
const MAX_ROWS: usize = 500;

/// One session, and where its driver goes on reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub state: CloudAgentSessionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_position: Option<String>,
}

/// Oldest first.
#[derive(Default, Serialize, Deserialize)]
struct File {
    rows: Vec<SessionRow>,
}

/// The rows of one data folder.
pub struct SessionBook {
    path: PathBuf,
    rows: Mutex<Vec<SessionRow>>,
}

impl SessionBook {
    /// Reads the file. A start that was still waiting for its answer when the host ended has an unknown outcome.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        let path = data_dir.join("cloud").join("sessions.json");
        let mut file = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<File>(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => File::default(),
            Err(error) => return Err(error),
        };
        for row in &mut file.rows {
            if row.state.lifecycle == CloudAgentLifecycle::Submitting {
                row.state.lifecycle = CloudAgentLifecycle::Unconfirmed;
            }
            settle_run(&mut row.state);
        }
        Ok(Self {
            path,
            rows: Mutex::new(file.rows),
        })
    }

    fn rows(&self) -> MutexGuard<'_, Vec<SessionRow>> {
        self.rows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, rows: &[SessionRow]) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            create_private_dir_all(dir)?;
        }
        let bytes = serde_json::to_vec(&File {
            rows: rows.to_vec(),
        })?;
        write_file_atomic_with_mode(&self.path, &bytes, 0o600)
    }

    pub fn get(&self, id: &str) -> Option<SessionRow> {
        self.rows().iter().find(|row| row.state.id == id).cloned()
    }

    /// Newest first, after the row named by cursor. None when that row is gone.
    pub fn page(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Option<(Vec<CloudAgentSessionState>, Option<String>)> {
        let rows = self.rows();
        let end = match cursor {
            None => rows.len(),
            Some(id) => rows.iter().position(|row| row.state.id == id)?,
        };
        let start = end.saturating_sub(limit);
        let page: Vec<_> = (rows[start..end].iter().rev())
            .map(|row| row.state.clone())
            .collect();
        let next = (start > 0).then(|| rows[start].state.id.clone());
        Some((page, next))
    }

    /// Adds a row. Nothing is added when it cannot be saved.
    pub fn add(&self, row: SessionRow) -> io::Result<()> {
        let mut rows = self.rows();
        let mut next = rows.clone();
        while next.len() >= MAX_ROWS {
            let Some(done) = next.iter().position(|row| !is_open(&row.state.lifecycle)) else {
                break;
            };
            next.remove(done);
        }
        next.push(row);
        self.save(&next)?;
        *rows = next;
        Ok(())
    }

    /// Changes a row and returns it. It already happened at the provider, so the change stands when the file cannot be
    /// written.
    pub fn update(&self, id: &str, change: impl FnOnce(&mut SessionRow)) -> Option<SessionRow> {
        let mut rows = self.rows();
        let row = rows.iter_mut().find(|row| row.state.id == id)?;
        change(row);
        settle_run(&mut row.state);
        let row = row.clone();
        if let Err(error) = self.save(&rows) {
            tracing::error!(%error, "the list of cloud sessions could not be saved");
        }
        Some(row)
    }

    /// Drops the row of a start the provider refused.
    pub fn remove(&self, id: &str) {
        let mut rows = self.rows();
        rows.retain(|row| row.state.id != id);
        if let Err(error) = self.save(&rows) {
            tracing::error!(%error, "the list of cloud sessions could not be saved");
        }
    }
}

/// Marks a start as unknown when its request ends without an answer, for example because its caller went away.
pub(super) struct Unanswered {
    book: Arc<SessionBook>,
    id: Option<String>,
}

impl Unanswered {
    pub(super) fn new(book: &Arc<SessionBook>, id: &str) -> Self {
        Self {
            book: Arc::clone(book),
            id: Some(id.to_owned()),
        }
    }

    pub(super) fn answered(mut self) {
        self.id = None;
    }
}

impl Drop for Unanswered {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.book.update(&id, |row| {
                row.state.lifecycle = CloudAgentLifecycle::Unconfirmed;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, lifecycle: CloudAgentLifecycle) -> SessionRow {
        SessionRow {
            state: serde_json::from_value(serde_json::json!({
                "id": id, "providerId": "devinCloud", "providerInstanceId": "devin",
                "lifecycle": lifecycle,
                "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:00:00Z",
            }))
            .unwrap(),
            stream_position: Some(format!("at-{id}")),
        }
    }

    fn ids(page: &[CloudAgentSessionState]) -> Vec<&str> {
        page.iter().map(|state| state.id.as_str()).collect()
    }

    #[test]
    fn a_restart_turns_a_waiting_start_into_unknown_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let book = SessionBook::open(dir.path()).unwrap();
        book.add(row("a", CloudAgentLifecycle::Submitting)).unwrap();
        book.add(row("b", CloudAgentLifecycle::Sleeping)).unwrap();
        drop(book);
        let book = SessionBook::open(dir.path()).unwrap();
        let lost = book.get("a").unwrap();
        assert_eq!(lost.state.lifecycle, CloudAgentLifecycle::Unconfirmed);
        assert_eq!(lost.stream_position.as_deref(), Some("at-a"));
        let kept = book.get("b").unwrap();
        assert_eq!(kept.state.lifecycle, CloudAgentLifecycle::Sleeping);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &str| {
                let meta = std::fs::metadata(dir.path().join(path)).unwrap();
                meta.permissions().mode() & 0o777
            };
            assert_eq!(mode("cloud/sessions.json"), 0o600);
            assert_eq!(mode("cloud"), 0o700);
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error_and_stays() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("cloud")).unwrap();
        let path = dir.path().join("cloud/sessions.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert!(SessionBook::open(dir.path()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[test]
    fn pages_are_newest_first_and_complete() {
        let dir = tempfile::tempdir().unwrap();
        let book = SessionBook::open(dir.path()).unwrap();
        for id in ["a", "b", "c"] {
            book.add(row(id, CloudAgentLifecycle::Sleeping)).unwrap();
        }
        let (first, next) = book.page(None, 2).unwrap();
        assert_eq!(ids(&first), ["c", "b"]);
        let (last, end) = book.page(next.as_deref(), 2).unwrap();
        assert_eq!((ids(&last), end), (vec!["a"], None));
        assert!(book.page(Some("gone"), 2).is_none());
    }

    #[test]
    fn only_finished_sessions_make_room() {
        let dir = tempfile::tempdir().unwrap();
        let book = SessionBook::open(dir.path()).unwrap();
        let mut rows = vec![row("unknown", CloudAgentLifecycle::Unconfirmed)];
        rows.push(row("oldest done", CloudAgentLifecycle::Failed));
        rows.extend((2..MAX_ROWS).map(|n| row(&n.to_string(), CloudAgentLifecycle::Running)));
        *book.rows() = rows;
        book.add(row("new", CloudAgentLifecycle::Submitting))
            .unwrap();
        assert!(book.get("oldest done").is_none());
        assert!(book.get("unknown").is_some());
        // Every session is open now, so the list grows.
        book.add(row("newer", CloudAgentLifecycle::Submitting))
            .unwrap();
        assert_eq!(book.rows().len(), MAX_ROWS + 1);
    }

    #[test]
    fn a_row_that_cannot_be_saved_is_not_added() {
        let dir = tempfile::tempdir().unwrap();
        let book = SessionBook::open(dir.path()).unwrap();
        std::fs::write(dir.path().join("cloud"), "a file in the way").unwrap();
        assert!(book.add(row("a", CloudAgentLifecycle::Submitting)).is_err());
        assert!(book.get("a").is_none());
    }
}
