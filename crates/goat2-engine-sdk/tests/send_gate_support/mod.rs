//! P0-01.8: a [SendGate] for the send-gate tests of the helper and Pi drivers, and the
//! recording of what the child process really received.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use goat2_engine_api::{SendGate, SendPermit, SendRefused};
use tokio::sync::{RwLock, Semaphore};

/// Hands out permits that hold a read guard of its fence (the host's memory send fence), so a
/// pause ([TestGate::pause]) waits for every permit to go. Refuses while `refuse` is set; while
/// held, each acquire waits for [TestGate::release].
pub struct TestGate {
    refuse: AtomicBool,
    held: AtomicBool,
    allow: Semaphore,
    fence: Arc<RwLock<()>>,
    waiting: Arc<AtomicUsize>,
    acquired: AtomicUsize,
    live: Arc<AtomicUsize>,
}

struct Waiting(Arc<AtomicUsize>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Live {
    live: Arc<AtomicUsize>,
    _fence: tokio::sync::OwnedRwLockReadGuard<()>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl TestGate {
    fn new(refuse: bool, held: bool) -> Arc<Self> {
        Arc::new(Self {
            refuse: AtomicBool::new(refuse),
            held: AtomicBool::new(held),
            allow: Semaphore::new(0),
            fence: Arc::new(RwLock::new(())),
            waiting: Arc::new(AtomicUsize::new(0)),
            acquired: AtomicUsize::new(0),
            live: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// Permits at once.
    pub fn open() -> Arc<Self> {
        Self::new(false, false)
    }

    pub fn refusing() -> Arc<Self> {
        Self::new(true, false)
    }

    /// Each acquire waits for a [Self::release].
    pub fn held() -> Arc<Self> {
        Self::new(false, true)
    }

    pub fn release(&self, permits: usize) {
        self.allow.add_permits(permits);
    }

    pub fn set_refuse(&self, refuse: bool) {
        self.refuse.store(refuse, Ordering::SeqCst);
    }

    pub fn as_gate(self: &Arc<Self>) -> Arc<dyn SendGate> {
        Arc::clone(self) as Arc<dyn SendGate>
    }

    /// Acquires waiting for their permit now.
    pub fn waiting(&self) -> usize {
        self.waiting.load(Ordering::SeqCst)
    }

    /// Permits handed out so far.
    pub fn acquired(&self) -> usize {
        self.acquired.load(Ordering::SeqCst)
    }

    /// Permits not dropped yet.
    pub fn live(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }

    /// Waits (bounded) until `n` acquires wait for their permit.
    pub async fn until_waiting(&self, n: usize) {
        until(|| self.waiting() == n, "acquires waiting for their permit").await;
    }

    /// Turns memory off: waits for every permit handed out to go, like the host's pause.
    pub async fn pause(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        Arc::clone(&self.fence).write_owned().await
    }
}

#[async_trait::async_trait]
impl SendGate for TestGate {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(SendRefused);
        }
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let waiting = Waiting(Arc::clone(&self.waiting));
        if self.held.load(Ordering::SeqCst) {
            self.allow.acquire().await.expect("open").forget();
        }
        let fence = Arc::clone(&self.fence).read_owned().await;
        drop(waiting);
        if self.refuse.load(Ordering::SeqCst) {
            return Err(SendRefused);
        }
        self.acquired.fetch_add(1, Ordering::SeqCst);
        self.live.fetch_add(1, Ordering::SeqCst);
        Ok(SendPermit::new(Live {
            live: Arc::clone(&self.live),
            _fence: fence,
        }))
    }
}

/// Polls `done` every 10 ms for up to 10 s.
pub async fn until(mut done: impl FnMut() -> bool, what: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// A record file in a fresh folder of its own (removed with the returned guard).
pub fn record_file(name: &str) -> (tempfile_dir::Dir, PathBuf) {
    let dir = tempfile_dir::Dir::new(name);
    let path = dir.path().join("received.jsonl");
    (dir, path)
}

/// The JSON lines in a record file, or None when the child never created it (never started).
pub fn received(path: &Path) -> Option<Vec<serde_json::Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("a JSON line"))
            .collect(),
    )
}

pub mod tempfile_dir {
    use std::path::{Path, PathBuf};

    /// A folder under the system temp dir, removed on drop.
    pub struct Dir(PathBuf);

    impl Dir {
        pub fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "goat2-send-gate-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default()
            ));
            std::fs::create_dir_all(&path).expect("create the record folder");
            Self(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
