//! The sessions this machine started: `<data dir>/cloud/sessions.json`, readable by this user only.
//!
//! A row is written before the provider is called, so a start whose answer was lost is still listed. No row holds a prompt,
//! a credential or a remote's address. What was said in a session is in a file of its own ([super::timeline]).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::Utc;
use goat2_contracts::{CloudAgentLifecycle, CloudAgentSessionState, CloudAgentTimelineEntry};
use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_host_kit::durable_fs::write_file_atomic_with_mode;
use serde::{Deserialize, Serialize};

use super::lifecycle::{is_open, settle_run};
use super::record::time;
use super::timeline::{Note, Timelines};

/// Rows kept. Rows of sessions that may still cost money come on top.
const MAX_ROWS: usize = 500;

/// One session, and where its driver goes on reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub state: CloudAgentSessionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_position: Option<String>,
    /// The latest step a person sent whose answer is in this row ([SessionBook::next_step]).
    #[serde(skip)]
    pub(super) answered_step: u64,
}

/// Oldest first.
#[derive(Default, Serialize, Deserialize)]
struct File {
    rows: Vec<SessionRow>,
}

/// The rows of one data folder. Reading never waits for the disk, and the file is written on a blocking thread.
pub struct SessionBook {
    path: PathBuf,
    rows: Mutex<Vec<SessionRow>>,
    /// Held while the file is written. Taken before rows.
    file: Mutex<()>,
    steps: AtomicU64,
    timelines: Timelines,
}

impl SessionBook {
    /// Reads the file. A start that was still waiting for its answer when the host ended has an unknown outcome.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        let cloud = data_dir.join("cloud");
        let path = cloud.join("sessions.json");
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
            file: Mutex::default(),
            steps: AtomicU64::new(1),
            timelines: Timelines::new(&cloud),
        })
    }

    /// Numbers a step before it is sent, so a slow answer does not undo what a later one brought.
    pub(super) fn next_step(&self) -> u64 {
        self.steps.fetch_add(1, Ordering::Relaxed)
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

    fn write_lock(&self) -> MutexGuard<'_, ()> {
        self.file.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add_now(&self, row: SessionRow) -> io::Result<()> {
        let _file = self.write_lock();
        let mut next = self.rows().clone();
        push(&mut next, row.clone());
        self.save(&next)?;
        // The rows are free again before the disk is touched.
        let gone = push(&mut self.rows(), row);
        for gone in gone {
            self.timelines.remove(&gone);
        }
        Ok(())
    }

    /// Adds the row of a start before its provider is called. Nothing is added when it cannot be saved. The start counts as
    /// unknown until [Unanswered::answered], also when the caller goes away while the row is written.
    pub(super) async fn add(self: &Arc<Self>, row: SessionRow) -> io::Result<Unanswered> {
        let book = Arc::clone(self);
        let added = tokio::task::spawn_blocking(move || {
            let id = row.state.id.clone();
            book.add_now(row)?;
            Ok(Unanswered { book, id: Some(id) })
        });
        added.await.map_err(io::Error::other)?
    }

    fn change(&self, id: &str, change: impl FnOnce(&mut SessionRow)) -> Option<SessionRow> {
        let mut rows = self.rows();
        let row = rows.iter_mut().find(|row| row.state.id == id)?;
        change(row);
        settle_run(&mut row.state);
        Some(row.clone())
    }

    /// Writes the rows as they are now. They already happened at the provider, so they stand when the file cannot be
    /// written.
    fn write(&self) {
        let _file = self.write_lock();
        let rows = self.rows().clone();
        if let Err(error) = self.save(&rows) {
            tracing::error!(%error, "the list of cloud sessions could not be saved");
        }
    }

    async fn written(self: &Arc<Self>) {
        let book = Arc::clone(self);
        // Runs to its end when the caller goes away.
        let _ = tokio::task::spawn_blocking(move || book.write()).await;
    }

    /// Changes a row and returns it.
    pub(super) async fn update(
        self: &Arc<Self>,
        id: &str,
        change: impl FnOnce(&mut SessionRow),
    ) -> Option<SessionRow> {
        let row = self.change(id, change)?;
        self.written().await;
        Some(row)
    }

    /// Drops the row of a start the provider refused.
    pub(super) async fn remove(self: &Arc<Self>, id: &str) {
        self.rows().retain(|row| row.state.id != id);
        self.written().await;
        let (book, id) = (Arc::clone(self), id.to_owned());
        let _ = tokio::task::spawn_blocking(move || book.timelines.remove(&id)).await;
    }

    /// Adds to a session's conversation. What the provider did stands when that cannot be saved.
    pub(super) async fn tell(self: &Arc<Self>, id: &str, notes: Vec<Note>) {
        if notes.is_empty() {
            return;
        }
        let Some(works) = (self.get(id)).map(|row| row.state.lifecycle.is_active()) else {
            return;
        };
        let (book, id, at) = (Arc::clone(self), id.to_owned(), time(Utc::now()));
        let added = move || book.timelines.append(&id, notes, &at, works);
        let added = tokio::task::spawn_blocking(added).await;
        if let Err(error) = added.map_err(io::Error::other).and_then(|added| added) {
            tracing::error!(%error, "the conversation of a cloud session could not be saved");
        }
    }

    /// A session's conversation, oldest first. None when it cannot be read.
    pub(super) async fn conversation(
        self: &Arc<Self>,
        id: &str,
    ) -> Option<Vec<CloudAgentTimelineEntry>> {
        let (book, id) = (Arc::clone(self), id.to_owned());
        let read = tokio::task::spawn_blocking(move || book.timelines.read(&id)).await;
        read.map_err(io::Error::other)
            .and_then(|read| read)
            .inspect_err(|error| {
                tracing::error!(%error, "the conversation of a cloud session could not be read");
            })
            .ok()
    }
}

/// Adds a row and makes room for it among the sessions that are over. Answers the ids of those that went.
fn push(rows: &mut Vec<SessionRow>, row: SessionRow) -> Vec<String> {
    let mut gone = Vec::new();
    while rows.len() >= MAX_ROWS {
        let Some(done) = rows.iter().position(|row| !is_open(&row.state.lifecycle)) else {
            break;
        };
        gone.push(rows.remove(done).state.id);
    }
    rows.push(row);
    gone
}

/// Marks a start as unknown when its request ends without an answer, for example because its caller went away.
pub(super) struct Unanswered {
    book: Arc<SessionBook>,
    id: Option<String>,
}

impl Unanswered {
    pub(super) fn answered(mut self) {
        self.id = None;
    }
}

impl Drop for Unanswered {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else { return };
        self.book.change(&id, |row| {
            // A driver's task that outlives the request may have settled the row already.
            if row.state.lifecycle == CloudAgentLifecycle::Submitting {
                row.state.lifecycle = CloudAgentLifecycle::Unconfirmed;
            }
        });
        let book = Arc::clone(&self.book);
        // A host that ends before this is written reads the row as unknown when it starts again.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(move || book.write())),
            Err(_) => book.write(),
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
            answered_step: 0,
        }
    }

    fn ids(page: &[CloudAgentSessionState]) -> Vec<&str> {
        page.iter().map(|state| state.id.as_str()).collect()
    }

    #[test]
    fn a_restart_turns_a_waiting_start_into_unknown_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let book = SessionBook::open(dir.path()).unwrap();
        book.add_now(row("a", CloudAgentLifecycle::Submitting))
            .unwrap();
        book.add_now(row("b", CloudAgentLifecycle::Sleeping))
            .unwrap();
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

    /// A driver's task that outlives its request may write the outcome before the request ends without an answer.
    #[tokio::test]
    async fn an_outcome_that_is_written_already_is_not_marked_as_unknown() {
        use CloudAgentLifecycle as L;
        let dir = tempfile::tempdir().unwrap();
        let book = Arc::new(SessionBook::open(dir.path()).unwrap());
        for (written, kept) in [
            (L::Submitting, L::Unconfirmed),
            (L::Booting, L::Booting),
            (L::Failed, L::Failed),
        ] {
            let id = written.as_str().to_owned();
            let unanswered = book.add(row(&id, L::Submitting)).await.unwrap();
            let write = |row: &mut SessionRow| row.state.lifecycle = written.clone();
            book.update(&id, write).await;
            drop(unanswered);
            assert_eq!(book.get(&id).unwrap().state.lifecycle, kept, "{id}");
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
            book.add_now(row(id, CloudAgentLifecycle::Sleeping))
                .unwrap();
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
        book.add_now(row("new", CloudAgentLifecycle::Submitting))
            .unwrap();
        assert!(book.get("oldest done").is_none());
        assert!(book.get("unknown").is_some());
        // Every session is open now, so the list grows.
        book.add_now(row("newer", CloudAgentLifecycle::Submitting))
            .unwrap();
        assert_eq!(book.rows().len(), MAX_ROWS + 1);
    }

    #[test]
    fn a_row_that_cannot_be_saved_is_not_added() {
        let dir = tempfile::tempdir().unwrap();
        let book = SessionBook::open(dir.path()).unwrap();
        std::fs::write(dir.path().join("cloud"), "a file in the way").unwrap();
        assert!(
            book.add_now(row("a", CloudAgentLifecycle::Submitting))
                .is_err()
        );
        assert!(book.get("a").is_none());
    }
}
