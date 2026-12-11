//! Mutex access that survives a panicking holder.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Locks `mutex`, taking the guard back when an earlier holder panicked.
///
/// The host-ports state behind these locks (push doorbell queues and counters, Code Mode probe
/// slots, cell recovery maps, the keyed-record SQLite connection) holds no invariant that a
/// panic halfway through an update can break for later callers: the maps and counters are
/// rewritten whole on each update, and a SQLite transaction still open when its holder panics
/// rolls back as the transaction drops. The panic itself is reported where it happened; turning
/// every later call into a second panic would only take the whole service down with it.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
