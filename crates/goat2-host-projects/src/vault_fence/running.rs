//! What runs behind the fence now: the sessions of agents, and starts outside a session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use goat2_engine_api::vault_fence::{FenceFailure, FenceStartError, StartWatch};
use tokio::sync::watch;

use super::background::{Background, Nowhere, OnThisMachine};
use super::reach::Fixed;

/// Between two looks at starts outside a session. Nobody says when such a program has ended.
const PAUSE: Duration = Duration::from_millis(100);

/// Pauses after which somebody who waits asks again. A program that no entry stands for ends without a word.
const PAUSES: u32 = 10;

/// The list of everything that runs behind the fence. It belongs to the process, so a fence that is made when the setting
/// goes on again knows what the one before it started. Tests give each of their hosts a list of its own.
pub struct Running {
    entries: Mutex<Entries>,
    /// What runs without an entry.
    background: Box<dyn Background>,
    /// Moves whenever something leaves.
    left: watch::Sender<u64>,
    /// What a test does between the policy of the next entry and the entry itself.
    #[cfg(all(test, unix))]
    pub(super) before_next: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

#[derive(Default)]
struct Entries {
    next: u64,
    all: BTreeMap<u64, Entry>,
    /// How many installs by GOAT hold everything else back ([Running::hold_for_install]).
    installs: usize,
}

struct Entry {
    /// What it cannot change.
    fixed: Arc<Fixed>,
    kind: Kind,
}

enum Kind {
    Session {
        thread: String,
        /// The folder for its MCP servers.
        cache: PathBuf,
    },
    /// It leaves when somebody looks after its program has ended.
    Start(StartWatch),
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Running").finish_non_exhaustive()
    }
}

impl Running {
    /// A list that knows only what is entered in it.
    pub fn new() -> Arc<Self> {
        Self::with(Box::new(Nowhere))
    }

    pub(super) fn with(background: Box<dyn Background>) -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::default(),
            background,
            left: watch::Sender::new(0),
            #[cfg(all(test, unix))]
            before_next: Mutex::default(),
        })
    }

    pub(super) fn of_this_process() -> Arc<Self> {
        static LIST: LazyLock<Arc<Running>> =
            LazyLock::new(|| Running::with(Box::new(OnThisMachine)));
        LIST.clone()
    }

    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Refused while GOAT installs something. That is asked under the same lock as in [Self::hold_for_install], so either
    /// the install sees this entry or this sees the install.
    fn enter(&self, fixed: Fixed, kind: Kind) -> Result<(u64, Arc<Fixed>), FenceStartError> {
        #[cfg(all(test, unix))]
        {
            let run = self.before_next.lock().unwrap().take();
            run.into_iter().for_each(|run| run());
        }
        let fixed = Arc::new(fixed);
        let mut entries = self.entries();
        if entries.installs > 0 {
            return Err(FenceFailure::InstallRuns.into());
        }
        let id = entries.next;
        entries.next += 1;
        let entry = Entry {
            fixed: fixed.clone(),
            kind,
        };
        entries.all.insert(id, entry);
        Ok((id, fixed))
    }

    /// Whether something may start now, before anything is made for it. [Self::enter] has the last word.
    pub(super) fn check_no_install(&self) -> Result<(), FenceStartError> {
        if self.entries().installs > 0 {
            return Err(FenceFailure::InstallRuns.into());
        }
        Ok(())
    }

    /// Keep everything out until the result is dropped. None when something runs. It belongs to the process like the list, so
    /// it also holds back a fence that is made meanwhile.
    pub(super) fn hold_for_install(self: &Arc<Self>) -> Option<RunningInstall> {
        self.let_go_of_ended();
        let mut entries = self.entries();
        if !entries.all.is_empty() {
            return None;
        }
        entries.installs += 1;
        drop(entries);
        let hold = RunningInstall(self.clone());
        (!self.background.is_running()).then_some(hold)
    }

    /// A session of `thread`, for as long as the result is held.
    pub(super) fn enter_session(
        self: &Arc<Self>,
        thread: &str,
        fixed: Fixed,
        cache: PathBuf,
    ) -> Result<SessionEntry, FenceStartError> {
        let kind = Kind::Session {
            thread: thread.to_owned(),
            cache: cache.clone(),
        };
        let (id, fixed) = self.enter(fixed, kind)?;
        Ok(SessionEntry {
            running: self.clone(),
            id,
            fixed,
            cache,
        })
    }

    /// A start outside a session, until `watch` is over.
    pub(super) fn enter_start(
        &self,
        fixed: Fixed,
        watch: StartWatch,
    ) -> Result<(), FenceStartError> {
        // So that the list does not grow while nobody asks.
        self.let_go_of_ended();
        self.enter(fixed, Kind::Start(watch)).map(drop)
    }

    /// Take the starts from the list whose program has ended.
    fn let_go_of_ended(&self) {
        let mut entries = self.entries();
        let before = entries.all.len();
        (entries.all).retain(|_, entry| match &entry.kind {
            Kind::Start(watch) => !watch.is_over(),
            Kind::Session { .. } => true,
        });
        let is_changed = entries.all.len() != before;
        drop(entries);
        if is_changed {
            self.left.send_modify(|count| *count += 1);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.let_go_of_ended();
        let is_empty = self.entries().all.is_empty();
        is_empty && !self.background.is_running()
    }

    /// Whether something that runs could change one of `paths`.
    pub(super) fn let_change(&self, paths: &[PathBuf]) -> bool {
        self.let_go_of_ended();
        let all: Vec<Arc<Fixed>> = (self.entries().all.values())
            .map(|entry| entry.fixed.clone())
            .collect();
        (all.iter()).any(|fixed| paths.iter().any(|path| fixed.lets_change(path)))
            || self.background.lets_change(paths)
    }

    /// The same for paths that something new was put at while it ran. On Linux the kernel takes the cover away with the
    /// name it lies on, so there every one could.
    pub(super) fn could_change_new(&self, paths: &[PathBuf]) -> bool {
        let loses_covers = cfg!(target_os = "linux") && !paths.is_empty();
        (loses_covers && !self.is_empty()) || self.let_change(paths)
    }

    /// Whether a session of `thread` runs.
    pub(super) fn has_session(&self, thread: &str) -> bool {
        (self.entries().all.values()).any(
            |entry| matches!(&entry.kind, Kind::Session { thread: other, .. } if other == thread),
        )
    }

    pub(super) fn watch(&self) -> watch::Receiver<u64> {
        self.left.subscribe()
    }

    /// Wait until something left since `seen` was last read, or for a moment.
    pub(super) async fn something_left(&self, seen: &mut watch::Receiver<u64>) {
        // This list holds the sender, so the channel stays open.
        for _ in 0..PAUSES {
            if tokio::time::timeout(PAUSE, seen.changed()).await.is_ok() {
                return;
            }
            self.let_go_of_ended();
        }
    }
}

/// An install by GOAT. Dropping it lets agents start again, whatever became of the install.
#[derive(Debug)]
pub(super) struct RunningInstall(Arc<Running>);

impl Drop for RunningInstall {
    fn drop(&mut self) {
        self.0.entries().installs -= 1;
    }
}

/// A session on the list. It leaves when this is dropped.
#[derive(Debug)]
pub(super) struct SessionEntry {
    running: Arc<Running>,
    id: u64,
    pub(super) fixed: Arc<Fixed>,
    cache: PathBuf,
}

impl Drop for SessionEntry {
    /// The last session of a thread takes the folder for its MCP servers with it. It is moved away while no other session
    /// can enter, and emptied on a thread of its own, because an agent decides how much is in it.
    fn drop(&mut self) {
        let mut entries = self.running.entries();
        entries.all.remove(&self.id);
        let is_shared = (entries.all.values()).any(
            |entry| matches!(&entry.kind, Kind::Session { cache, .. } if *cache == self.cache),
        );
        let removed = if is_shared {
            None
        } else {
            move_away(&self.cache)
        };
        drop(entries);
        self.running.left.send_modify(|count| *count += 1);
        if let Some(removed) = removed {
            let remove = move || {
                if let Err(error) = std::fs::remove_dir_all(&removed) {
                    tracing::warn!(%error, "a finished session's folder for MCP servers was not removed");
                }
            };
            if let Err(error) = std::thread::Builder::new().spawn(remove) {
                tracing::warn!(%error, "a finished session's folder for MCP servers was not removed");
            }
        }
    }
}

/// Give a folder a name that nothing looks for. None when it is not there.
fn move_away(folder: &Path) -> Option<PathBuf> {
    let name = format!(".removed-{}", uuid::Uuid::new_v4().simple());
    let removed = folder.with_file_name(name);
    std::fs::rename(folder, &removed).ok().map(|()| removed)
}
