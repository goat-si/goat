//! Test probe for the git processes a checkpoint read starts: records each one and can hold it
//! before it starts. Matched by working folder, so parallel tests only see their own.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Semaphore;

static STARTED: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());
static HOLDS: Mutex<Vec<HoldRule>> = Mutex::new(Vec::new());

#[derive(Clone)]
struct HoldRule {
    under: PathBuf,
    words: &'static str,
    waiting: Arc<AtomicUsize>,
    /// One permit lets one call go; closed, every call goes.
    gate: Arc<Semaphore>,
}

/// Git calls held while this lives; dropping it (or [Hold::open]) lets them go.
pub struct Hold {
    waiting: Arc<AtomicUsize>,
    gate: Arc<Semaphore>,
}

impl Hold {
    /// How many git calls reached the hold so far.
    pub fn reached(&self) -> usize {
        self.waiting.load(Ordering::SeqCst)
    }

    /// Lets the call that waits longest go; the hold stays for the others.
    pub fn let_one(&self) {
        self.gate.add_permits(1);
    }

    pub fn open(&self) {
        self.gate.close();
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.open();
    }
}

fn is_under(cwd: &Path, dir: &Path) -> bool {
    cwd.starts_with(dir) || std::fs::canonicalize(dir).is_ok_and(|real| cwd.starts_with(real))
}

/// Holds every git call in `dir` whose arguments, joined by spaces, contain `words`.
pub fn hold(dir: &Path, words: &'static str) -> Hold {
    let gate = Arc::new(Semaphore::new(0));
    let waiting = Arc::<AtomicUsize>::default();
    HOLDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(HoldRule {
            under: dir.to_path_buf(),
            words,
            waiting: waiting.clone(),
            gate: gate.clone(),
        });
    Hold { waiting, gate }
}

/// Called by the runner before it starts git.
pub async fn starting(cwd: &Path, args: &[OsString]) {
    let line = args
        .iter()
        .map(|a| a.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    let hold = {
        let mut holds = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
        holds.retain(|h| !h.gate.is_closed());
        holds
            .iter()
            .find(|h| line.contains(h.words) && is_under(cwd, &h.under))
            .cloned()
    };
    if let Some(hold) = hold {
        hold.waiting.fetch_add(1, Ordering::SeqCst);
        if let Ok(permit) = hold.gate.acquire().await {
            permit.forget();
        }
    }
    STARTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((cwd.to_path_buf(), line));
}

/// The arguments of every git started under `dir` so far.
pub fn started(dir: &Path) -> Vec<String> {
    STARTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(cwd, _)| is_under(cwd, dir))
        .map(|(_, line)| line.clone())
        .collect()
}
