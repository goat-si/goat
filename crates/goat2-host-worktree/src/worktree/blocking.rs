//! Bulk file work of a worktree operation (one step for each file of a checkout) on Tokio's blocking pool.
//!
//! An async worker that clones, checks or deletes thousands of files answers nothing else meanwhile
//! (#7116). [bulk] runs such a step on the blocking pool, a few at a time, so many worktree operations
//! at once cannot fill the pool.

use std::any::Any;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use tokio::sync::Semaphore;

/// How many bulk steps run at once; the others wait without a thread.
static BULK: LazyLock<Arc<Semaphore>> = LazyLock::new(|| {
    let steps = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 8));
    Arc::new(Semaphore::new(steps))
});

/// Set when the caller of a step is gone. Tokio cannot stop a step that runs, so its loop asks before each file.
#[derive(Debug, Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn check(&self) -> io::Result<()> {
        if self.0.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "the worktree operation was cancelled",
            ));
        }
        Ok(())
    }
}

/// A lock or lease that a step takes with it: it is released when the last holder is gone, so a step without a
/// caller still keeps others out of the folder it writes.
pub type Hold = Arc<dyn Any + Send + Sync>;

struct StopOnDrop(Stop);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.0.store(true, Ordering::Release);
    }
}

/// Runs step on the blocking pool. A panic of the step goes on in the caller; an error means that the runtime
/// is shutting down. The step keeps its place among the bulk steps until it returns, also without a caller.
///
/// Never wait for another bulk step inside a step, and never call this with a lock held that other commands need:
/// it can wait for the steps before it.
pub async fn bulk<T: Send + 'static>(
    step: impl FnOnce(&Stop) -> T + Send + 'static,
) -> io::Result<T> {
    bulk_in(&BULK, step).await
}

async fn bulk_in<T: Send + 'static>(
    places: &Arc<Semaphore>,
    step: impl FnOnce(&Stop) -> T + Send + 'static,
) -> io::Result<T> {
    let place = Arc::clone(places)
        .acquire_owned()
        .await
        .map_err(io::Error::other)?;
    let caller = StopOnDrop(Stop::default());
    let stop = caller.0.clone();
    let task = tokio::task::spawn_blocking(move || {
        let _place = place;
        step(&stop)
    });
    joined(task).await
}

/// Runs a short read, hash or delete on the blocking pool at once, without a place among the bulk steps: for callers that
/// hold a lock other commands need, or that must answer another machine in time.
pub async fn off_worker<T: Send + 'static>(
    step: impl FnOnce() -> T + Send + 'static,
) -> io::Result<T> {
    joined(tokio::task::spawn_blocking(step)).await
}

async fn joined<T>(task: tokio::task::JoinHandle<T>) -> io::Result<T> {
    match task.await {
        Ok(value) => Ok(value),
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => Err(io::Error::other(e)),
    }
}

/// The threads bulk steps ran on, by folder, so tests can tell them from the runtime's thread.
#[cfg(test)]
pub mod step_probe {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::thread::ThreadId;

    static HITS: Mutex<Vec<(&'static str, PathBuf, ThreadId)>> = Mutex::new(Vec::new());

    pub fn hit(step: &'static str, folder: &Path) {
        HITS.lock()
            .unwrap()
            .push((step, folder.to_path_buf(), std::thread::current().id()));
    }

    /// Fails unless step ran for folder or one inside it, each time off the calling thread.
    #[track_caller]
    pub fn assert_off_this_thread(step: &str, folder: &Path) {
        let threads: Vec<_> = HITS
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, f, _)| *s == step && f.starts_with(folder))
            .map(|(_, _, thread)| *thread)
            .collect();
        assert!(!threads.is_empty(), "{step} did not run for {folder:?}");
        assert!(
            !threads.contains(&std::thread::current().id()),
            "{step} ran on the async worker"
        );
    }
}

#[cfg(test)]
mod tests;
