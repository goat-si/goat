//! Blocking store work called from async code.
//!
//! The store's writes block: `fsync`, the group `F_FULLFSYNC` and its wait ([crate::syncgroup]),
//! SQLite commits, and the per-thread locks held across them. On a worker thread of a multi-thread
//! Tokio runtime such a wait parks the worker, and every task queued on it stalls until the disk
//! answers (a Nightly host's workers each spent 12-18% of their samples parked in mutex waits).
//! [off_async_workers] first moves the worker's queue to another thread, so the wait parks only the
//! calling task.

use std::sync::{LockResult, Mutex, MutexGuard, TryLockError};
use tokio::runtime::{Handle, RuntimeFlavor};

/// Run blocking `work` without holding a Tokio worker. On a multi-thread runtime it runs under
/// [tokio::task::block_in_place]: on a worker, the worker's core and queued tasks move to another
/// thread first; on the runtime's `block_on` thread, a blocking-pool thread or inside a nested call,
/// it just runs. Elsewhere (no runtime, a current-thread runtime, which has no thread to move to)
/// `work` runs as it is. Unsupported: a `LocalSet` on a multi-thread runtime, and a multi-thread
/// handle entered inside a current-thread executor, where Tokio refuses (panics); GOAT runs no
/// store write in either.
pub fn off_async_workers<R>(work: impl FnOnce() -> R) -> R {
    let multi_thread =
        Handle::try_current().is_ok_and(|h| h.runtime_flavor() == RuntimeFlavor::MultiThread);
    if multi_thread {
        tokio::task::block_in_place(work)
    } else {
        work()
    }
}

/// Lock `mutex`, waiting for it off the async workers: an uncontended lock is taken in place, a
/// contended one (its holder may be in a disk sync) is waited for in [off_async_workers].
pub fn lock_off_async_workers<T>(mutex: &Mutex<T>) -> LockResult<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Ok(guard),
        Err(TryLockError::Poisoned(poisoned)) => Err(poisoned),
        Err(TryLockError::WouldBlock) => off_async_workers(|| mutex.lock()),
    }
}

#[cfg(test)]
mod tests {
    use super::{lock_off_async_workers, off_async_workers};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn runs_inline_outside_a_runtime_and_on_a_current_thread_runtime() {
        assert_eq!(off_async_workers(|| 1), 1);
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert_eq!(rt.block_on(async { off_async_workers(|| 2) }), 2);
        let spawned = rt.block_on(async { tokio::spawn(async { off_async_workers(|| 3) }).await });
        assert_eq!(spawned.unwrap(), 3);
    }

    #[test]
    fn runs_on_every_thread_of_a_multi_thread_runtime_and_nests() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .build()
            .unwrap();
        // The runtime's block_on thread, a worker, a nested call, a blocking-pool thread.
        assert_eq!(rt.block_on(async { off_async_workers(|| 1) }), 1);
        let worker = rt.spawn(async { off_async_workers(|| off_async_workers(|| 2)) });
        assert_eq!(rt.block_on(worker).unwrap(), 2);
        let pool = rt.spawn_blocking(|| off_async_workers(|| 3));
        assert_eq!(rt.block_on(pool).unwrap(), 3);
    }

    /// Two tasks wait for a held lock on a 2-worker runtime; a third task still runs.
    #[test]
    fn a_contended_lock_is_waited_for_off_the_workers() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .build()
            .unwrap();
        let lock = Arc::new(Mutex::new(0));
        let held = lock.lock().unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let waiters: Vec<_> = (0..2)
            .map(|_| {
                let (lock, entered) = (lock.clone(), entered_tx.clone());
                rt.spawn(async move {
                    entered.send(()).unwrap();
                    *lock_off_async_workers(&lock).unwrap() += 1;
                })
            })
            .collect();
        for _ in 0..2 {
            entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        rt.spawn(async move {
            let _ = tx.send(());
        });
        let ran = rx.recv_timeout(Duration::from_secs(5));
        drop(held);
        for waiter in waiters {
            rt.block_on(waiter).unwrap();
        }
        assert!(
            ran.is_ok(),
            "a task could not run while two tasks waited for a lock"
        );
        assert_eq!(*lock_off_async_workers(&lock).unwrap(), 2);
    }
}
