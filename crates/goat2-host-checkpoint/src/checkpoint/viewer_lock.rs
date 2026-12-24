//! How a viewer's read shares a folder with the work that must not wait: a turn's seal and a run
//! start's baseline have one short budget together, and a viewer can wait or ask again.

use tokio::sync::{OwnedMutexGuard, OwnedSemaphorePermit, Semaphore, watch};

use super::lifecycle::lock_in;
use super::*;

/// Held by a viewer's read of a folder; the folder is released before the next viewer's turn.
pub(super) struct ViewerLock {
    _folder: OwnedMutexGuard<()>,
    _turn: OwnedMutexGuard<()>,
}

/// The seal or run start a viewer's read gave way to.
pub(super) struct GaveWay {
    end: watch::Receiver<bool>,
    /// It is the seal of the reader's own thread: the turn it wanted to show has just ended.
    pub(super) own_seal: bool,
}

impl GaveWay {
    pub(super) async fn ended(mut self) {
        // An error means that its owner is gone, so it is over too.
        let _ = self.end.wait_for(|ended| *ended).await;
    }
}

/// A run list's place among the lists that are read at once; a list without a run needs none.
pub(super) struct Place {
    places: Option<Arc<Semaphore>>,
    held: Option<OwnedSemaphorePermit>,
}

impl Place {
    pub(super) fn not_needed() -> Self {
        Self {
            places: None,
            held: None,
        }
    }

    pub(super) fn held(permit: Option<OwnedSemaphorePermit>) -> Self {
        Self {
            places: permit.as_ref().map(|p| Arc::clone(p.semaphore())),
            held: permit,
        }
    }

    pub(super) fn leave(&mut self) {
        self.held = None;
    }

    /// Waits for a place unless it has one.
    pub(super) async fn take(&mut self) {
        if let (None, Some(places)) = (&self.held, &self.places) {
            self.held = Arc::clone(places).acquire_owned().await.ok();
        }
    }
}

impl CheckpointService {
    /// The folder's lock for a read that a viewer asked for, or what the read has to give way to: a
    /// seal or a run start that wants the folder by the time the read has it. The caller then holds
    /// nothing. Viewers queue among themselves first, so at most one of them is ever in the folder's
    /// own queue.
    pub(super) async fn lock_for_viewer(
        &self,
        thread: &ThreadId,
        cwd: &Path,
    ) -> Result<ViewerLock, GaveWay> {
        let key = folder_key(cwd).await.unwrap_or_else(|| cwd.to_path_buf());
        let turn = lock_in(&self.viewer_turns, key.clone()).lock_owned().await;
        let folder = lock_in(&self.locks, key.clone()).lock_owned().await;
        match self.ahead_of_viewers(thread, cwd, &key) {
            Some(ahead) => Err(ahead),
            None => Ok(ViewerLock {
                _folder: folder,
                _turn: turn,
            }),
        }
    }

    fn ahead_of_viewers(&self, thread: &ThreadId, cwd: &Path, key: &Path) -> Option<GaveWay> {
        {
            let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let own = pending.get(thread).map(|seal| (seal, true));
            let others = pending.values().map(|seal| (seal, false));
            let ahead = own.into_iter().chain(others).find(|(seal, own_seal)| {
                !*seal.sealed.borrow() && (*own_seal || seal.folder == key || seal.folder == cwd)
            });
            if let Some((seal, own_seal)) = ahead {
                return Some(GaveWay {
                    end: seal.sealed.subscribe(),
                    own_seal,
                });
            }
        }
        let starting = self.starting.lock().unwrap_or_else(|e| e.into_inner());
        starting
            .iter()
            .find(|(_, folder, _)| folder.as_deref() == Some(key))
            .map(|(_, _, end)| GaveWay {
                end: end.clone(),
                own_seal: false,
            })
    }
}
