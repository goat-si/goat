//! One computation at a time per key, shared by the callers that asked before it began.
//!
//! Several viewers often ask the host the same question at the same moment (a file list, a git
//! status). Per key at most one computation runs, and callers that arrive meanwhile share the one
//! that follows it. A caller never gets an answer whose reading began before it asked, so a change
//! made before the request is always in the answer.
//!
//! Nothing is cached: an answer lives only while a caller that may still use it is waiting, and a
//! key is forgotten when its last caller is done.

use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// For async callers: the work runs on its own task, so a caller that leaves stops nothing.
pub type Coalescer<K, T> = Shared<K, T, tokio::sync::Mutex<()>>;

/// For callers on blocking threads: the work runs on the thread of the caller that starts it.
pub type BlockingCoalescer<K, T> = Shared<K, T, Mutex<()>>;

/// See the module text; use it as [Coalescer] or [BlockingCoalescer].
pub struct Shared<K: Eq + Hash, T, G>(Arc<Inner<K, T, G>>);

struct Inner<K, T, G> {
    keys: Mutex<HashMap<K, Held<T, G>>>,
    /// Orders the arrival of callers and the beginning of computations.
    clock: AtomicU64,
}

struct Held<T, G> {
    callers: usize,
    slot: Arc<Slot<T, G>>,
}

struct Slot<T, G> {
    /// Held while a computation for the key runs.
    turn: Arc<G>,
    /// The latest answer, and when its computation began.
    answer: Mutex<Option<(u64, T)>>,
}

/// One caller of a key, or the task that works for it.
struct Caller<K: Eq + Hash, T, G> {
    inner: Arc<Inner<K, T, G>>,
    key: K,
    slot: Arc<Slot<T, G>>,
    arrived: u64,
}

fn lock<V>(mutex: &Mutex<V>) -> MutexGuard<'_, V> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl<K: Eq + Hash, T, G> Default for Shared<K, T, G> {
    fn default() -> Self {
        Self(Arc::new(Inner {
            keys: Mutex::new(HashMap::new()),
            clock: AtomicU64::new(0),
        }))
    }
}

impl<K: Eq + Hash + Clone, T: Clone, G: Default> Shared<K, T, G> {
    /// How many callers wait for or compute the answer for `key` now.
    pub fn callers(&self, key: &K) -> usize {
        lock(&self.0.keys).get(key).map_or(0, |held| held.callers)
    }

    fn enter(&self, key: K) -> Caller<K, T, G> {
        let mut keys = lock(&self.0.keys);
        let held = keys.entry(key.clone()).or_insert_with(|| Held {
            callers: 0,
            slot: Arc::new(Slot {
                turn: Arc::default(),
                answer: Mutex::new(None),
            }),
        });
        held.callers += 1;
        Caller {
            inner: Arc::clone(&self.0),
            key,
            slot: Arc::clone(&held.slot),
            arrived: self.0.clock.fetch_add(1, Ordering::SeqCst),
        }
    }
}

impl<K: Eq + Hash, T: Clone, G> Caller<K, T, G> {
    /// The latest answer, when its computation began after this caller arrived.
    fn ready_answer(&self) -> Option<T> {
        lock(&self.slot.answer)
            .as_ref()
            .filter(|(began, _)| *began > self.arrived)
            .map(|(_, answer)| answer.clone())
    }

    /// Marks the beginning of a computation; later callers do not get its answer.
    fn begin(&self) -> u64 {
        self.inner.clock.fetch_add(1, Ordering::SeqCst)
    }

    fn publish(&self, began: u64, answer: &T) {
        *lock(&self.slot.answer) = Some((began, answer.clone()));
    }
}

impl<K: Eq + Hash, T, G> Drop for Caller<K, T, G> {
    fn drop(&mut self) {
        let mut keys = lock(&self.inner.keys);
        if let Some(held) = keys.get_mut(&self.key) {
            held.callers -= 1;
            if held.callers == 0 {
                keys.remove(&self.key);
            }
        }
    }
}

impl<K, T> Coalescer<K, T>
where
    K: Eq + Hash + Clone + Send + 'static,
    T: Clone + Send + 'static,
{
    /// The answer for `key`: a shared one that began after this call, else the one `work` makes.
    /// `work` runs on its own task and always runs to its end. A panic in it reaches only the
    /// caller whose work it was; the next caller computes for itself.
    pub async fn run<F, Fut>(&self, key: K, work: F) -> T
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
    {
        self.run_admitted(key, std::future::ready(()), work).await
    }

    /// As [Self::run], once `admission` answers (a permit of a limit over all keys). The caller waits
    /// for it, so one that leaves before then starts nothing; the work holds the answer to its end,
    /// so one that leaves later frees no place. Callers join until the work begins.
    pub async fn run_admitted<A, F, Fut>(
        &self,
        key: K,
        admission: impl Future<Output = A>,
        work: F,
    ) -> T
    where
        A: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
    {
        let caller = self.enter(key);
        let turn = Arc::clone(&caller.slot.turn).lock_owned().await;
        if let Some(answer) = caller.ready_answer() {
            return answer;
        }
        let admitted = admission.await;
        let task = tokio::spawn(async move {
            let _turn = turn;
            let _admitted = admitted;
            let began = caller.begin();
            let answer = work().await;
            caller.publish(began, &answer);
            answer
        });
        match task.await {
            Ok(answer) => answer,
            Err(stopped) => match stopped.try_into_panic() {
                Ok(panic) => std::panic::resume_unwind(panic),
                // Nothing cancels the task but the end of its runtime, which ends this caller too.
                Err(_) => std::future::pending().await,
            },
        }
    }
}

impl<K: Eq + Hash + Clone, T: Clone> BlockingCoalescer<K, T> {
    /// As [Coalescer::run], on a thread that may block. `work` must not ask for the same key.
    pub fn run_blocking(&self, key: K, work: impl FnOnce() -> T) -> T {
        let caller = self.enter(key);
        let _turn = lock(&caller.slot.turn);
        if let Some(answer) = caller.ready_answer() {
            return answer;
        }
        let began = caller.begin();
        let answer = work();
        caller.publish(began, &answer);
        answer
    }
}

#[cfg(test)]
#[path = "coalesce_tests.rs"]
mod tests;
