//! Test probe for the git processes the Files reads start: records each one and can hold it before
//! it starts. Matched by working folder, so parallel tests only see their own.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

static STARTED: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());
static HOLDS: Mutex<Vec<(PathBuf, Arc<Gate>)>> = Mutex::new(Vec::new());
static LIFETIMES: Mutex<Vec<(PathBuf, Duration)>> = Mutex::new(Vec::new());

#[derive(Default)]
struct Gate {
    /// How many git calls wait here, and whether they may go.
    state: Mutex<(usize, bool)>,
    changed: Condvar,
}

/// Every git call under a folder waits while this is closed.
pub struct Hold(Arc<Gate>);

impl Hold {
    pub fn new(dir: &Path) -> Self {
        let gate = Arc::<Gate>::default();
        HOLDS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((real(dir), gate.clone()));
        Self(gate)
    }

    pub fn reached(&self) -> usize {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner()).0
    }

    pub fn open(&self) {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner()).1 = true;
        self.0.changed.notify_all();
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.open();
    }
}

fn real(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// Sets how long answers about folders under `dir` are kept, instead of the product's time.
pub fn keep_answers(dir: &Path, lifetime: Duration) {
    let mut lifetimes = LIFETIMES.lock().unwrap_or_else(|e| e.into_inner());
    lifetimes.retain(|(of, _)| of != dir);
    lifetimes.push((dir.to_path_buf(), lifetime));
}

/// What [keep_answers] set for `folder`.
pub fn lifetime(folder: &Path) -> Option<Duration> {
    let lifetimes = LIFETIMES.lock().unwrap_or_else(|e| e.into_inner());
    lifetimes
        .iter()
        .find(|(of, _)| folder.starts_with(of))
        .map(|(_, lifetime)| *lifetime)
}

/// Called by the runner before it starts git.
pub fn starting(command: &Command) {
    let cwd = real(command.get_current_dir().unwrap_or(Path::new("")));
    let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy()).collect();
    let gate = HOLDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(dir, _)| cwd.starts_with(dir))
        .map(|(_, gate)| gate.clone());
    if let Some(gate) = gate {
        let mut state = gate.state.lock().unwrap_or_else(|e| e.into_inner());
        state.0 += 1;
        // Bounded only so a failed test ends.
        let _ = gate
            .changed
            .wait_timeout_while(state, Duration::from_secs(60), |(_, open)| !*open);
    }
    STARTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((cwd.clone(), args.join(" ")));
}

/// The arguments of every git started under `dir` so far.
pub fn started(dir: &Path) -> Vec<String> {
    let dir = real(dir);
    STARTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(cwd, _)| cwd.starts_with(&dir))
        .map(|(_, line)| line.clone())
        .collect()
}
