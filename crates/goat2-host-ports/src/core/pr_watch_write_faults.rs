//! Test-only write faults: a registered file's next write fails, or waits for the test (a gate), so
//! tests can stop a watch start at each of its writes and order concurrent writers. Moved down from
//! goat2-host-core (`core/pr_watch/write_faults.rs`, re-exported at that path).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

static NEXT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
type Gate = (PathBuf, mpsc::Sender<()>, mpsc::Receiver<bool>);
static GATES: Mutex<Vec<Gate>> = Mutex::new(Vec::new());
type Notifies = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);
type Pause = (&'static str, PathBuf, Notifies);
static PAUSES: Mutex<Vec<Pause>> = Mutex::new(Vec::new());

/// The next time code under `scope` (a host data folder) reaches `point`, it notifies the
/// first value and waits for the second.
pub fn pause_next(point: &'static str, scope: &Path) -> Notifies {
    let pair = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    PAUSES
        .lock()
        .expect("pauses")
        .push((point, scope.to_path_buf(), pair.clone()));
    pair
}

pub async fn reach(point: &str, scope: &Path) {
    let pause = {
        let mut pauses = PAUSES.lock().expect("pauses");
        pauses
            .iter()
            .position(|(p, s, _)| *p == point && s == scope)
            .map(|index| pauses.remove(index))
    };
    if let Some((_, _, (entered, release))) = pause {
        entered.notify_one();
        release.notified().await;
    }
}

/// A gate on one write: `entered` fires when the write reaches it; sending `true` on
/// `release` fails the write, `false` lets it go on.
pub struct WriteGate {
    pub entered: mpsc::Receiver<()>,
    pub release: mpsc::Sender<bool>,
}

/// The next write to `path` waits at a gate.
pub fn gate_next(path: &Path) -> WriteGate {
    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    GATES
        .lock()
        .expect("write gates")
        .push((path.to_path_buf(), entered_tx, release_rx));
    WriteGate { entered, release }
}

/// The next write to `path` fails.
pub fn fail_next(path: &Path) {
    NEXT.lock().expect("write faults").push(path.to_path_buf());
}

pub fn check(path: &Path) -> std::io::Result<()> {
    let gate = {
        let mut gates = GATES.lock().expect("write gates");
        gates
            .iter()
            .position(|(p, _, _)| p == path)
            .map(|index| gates.remove(index))
    };
    if let Some((_, entered, release)) = gate {
        let _ = entered.send(());
        if release.recv().unwrap_or(true) {
            return Err(std::io::Error::other("injected write failure"));
        }
    }
    let mut next = NEXT.lock().expect("write faults");
    match next.iter().position(|p| p == path) {
        Some(index) => {
            next.remove(index);
            Err(std::io::Error::other("injected write failure"))
        }
        None => Ok(()),
    }
}
