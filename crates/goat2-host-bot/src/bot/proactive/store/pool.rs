//! Shared connections of one open store. An idle, armed host keeps one connection and reads its
//! firing cache, so a timer wake opens nothing.

use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::Connection;

/// A read inside another call's transaction may need a second connection; more are never kept.
const MAX_IDLE: usize = 2;
const MAX_CACHED_FIRINGS: usize = 64;

#[derive(Debug, Default)]
pub(super) struct Shared {
    pub(super) path: PathBuf,
    idle: Mutex<Vec<Connection>>,
    opened: AtomicU64,
    /// Newest last. This process is the only writer, so an absent firing stays absent until
    /// [Self::note_firing].
    firings: Mutex<VecDeque<(String, bool)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub(super) fn at(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path,
            ..Default::default()
        })
    }

    pub(super) fn checkout(
        self: &Arc<Self>,
        open: impl FnOnce() -> Result<Connection, String>,
    ) -> Result<Pooled, String> {
        let idle = lock(&self.idle).pop();
        let conn = match idle {
            Some(conn) => conn,
            None => {
                let conn = open()?;
                self.opened.fetch_add(1, Ordering::Relaxed);
                conn
            }
        };
        Ok(Pooled {
            conn: Some(conn),
            shared: Arc::clone(self),
        })
    }

    #[cfg(test)]
    pub(super) fn opened(&self) -> u64 {
        self.opened.load(Ordering::Relaxed)
    }

    pub(super) fn cached_firing(&self, id: &str) -> Option<bool> {
        lock(&self.firings)
            .iter()
            .find(|(known, _)| known == id)
            .map(|(_, fired)| *fired)
    }

    pub(super) fn note_firing(&self, id: &str, fired: bool) {
        let mut firings = lock(&self.firings);
        firings.retain(|(known, _)| known != id);
        if firings.len() >= MAX_CACHED_FIRINGS {
            firings.pop_front();
        }
        firings.push_back((id.to_owned(), fired));
    }
}

/// A connection that goes back to its store when dropped.
pub(super) struct Pooled {
    conn: Option<Connection>,
    shared: Arc<Shared>,
}

// discipline-allow: suppression-reason the connection leaves only in drop, so it is always there
#[allow(clippy::expect_used)]
impl Deref for Pooled {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("held until drop")
    }
}

// discipline-allow: suppression-reason the connection leaves only in drop, so it is always there
#[allow(clippy::expect_used)]
impl DerefMut for Pooled {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("held until drop")
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        // A connection left inside a transaction is closed, never reused.
        if let Some(conn) = self.conn.take().filter(Connection::is_autocommit) {
            let mut idle = lock(&self.shared.idle);
            if idle.len() < MAX_IDLE {
                idle.push(conn);
            }
        }
    }
}
