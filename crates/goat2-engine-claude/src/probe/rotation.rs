//! A probe may redeem a single-use refresh token before it saves its replacement.
//! Serialize probes sharing a Claude home, including post-login verification. A
//! caller can stop waiting, but only the worker that reaps the child releases the lock.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use tokio::time::{Instant, timeout_at};

use super::{LaunchOptions, select};

type Gates = BTreeMap<PathBuf, Weak<AsyncMutex<()>>>;

/// Sign-out must wait for any detached refresh before changing even the
/// managed environment. Otherwise a late save can undo a successful logout.
pub(crate) async fn before_logout(options: &LaunchOptions) -> Option<OwnedMutexGuard<()>> {
    acquire(options, Instant::now() + super::PROBE_TIMEOUT).await
}

pub(super) async fn acquire(
    options: &LaunchOptions,
    deadline: Instant,
) -> Option<OwnedMutexGuard<()>> {
    static GATES: Mutex<Gates> = Mutex::new(BTreeMap::new());
    let dir = select::lookup_env(options, "CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            select::lookup_env(options, key).map(|home| PathBuf::from(home).join(".claude"))
        })
        .unwrap_or_default();
    let key = timeout_at(deadline, tokio::fs::canonicalize(&dir))
        .await
        .ok()?
        .unwrap_or(dir);
    let gate = {
        let mut gates = GATES.lock().unwrap_or_else(|err| err.into_inner());
        gates.retain(|_, gate| gate.strong_count() != 0);
        if let Some(gate) = gates.get(&key).and_then(Weak::upgrade) {
            gate
        } else {
            let gate = Arc::new(AsyncMutex::new(()));
            gates.insert(key, Arc::downgrade(&gate));
            gate
        }
    };
    let permit = timeout_at(deadline, gate.lock_owned()).await.ok()?;
    (Instant::now() < deadline).then_some(permit)
}
