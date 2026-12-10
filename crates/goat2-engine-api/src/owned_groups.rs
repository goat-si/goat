//! Process groups of host children that are not engine sessions and must not outlive the host
//! (A9 zero-orphan quit). A child that leads its own process group (`process_group(0)`) is out of
//! reach of the signal the desktop app sends to the host's group when a quit runs past its grace. If
//! the child also has no way to notice the host is gone (stdin is null, or it waits for queued work
//! before it reads EOF), it outlives the host. Registering its group here puts it in `host.json`
//! `engineGroups` beside the engine sessions (goat2-host `server.rs`), so the app ends it right
//! after the host (apps/desktop/src/hostEngineGroups.ts) and the next host start kills it if it is
//! still there (`kill_leftovers`, identity checked). Process-wide: one host per process.
//!
//! Each group carries the identity of its leader (start time + executable, read through the reader
//! the host installs with [set_identity_reader]) as read at registration, while the leader is still
//! the caller's unreaped child. It is never read again, so a pid the kernel reuses after the leader
//! is reaped is never recorded under a stranger's identity (the killers compare it first).
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

type Listener = Arc<dyn Fn() + Send + Sync>;
type IdentityReader = fn(i32) -> Option<String>;

#[derive(Default)]
struct Registry {
    next: u64,
    groups: BTreeMap<u64, (i32, Option<String>)>,
    listeners: BTreeMap<u64, Listener>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(Mutex::default)
}

fn identity_reader() -> &'static OnceLock<IdentityReader> {
    static READER: OnceLock<IdentityReader> = OnceLock::new();
    &READER
}

/// Installs the kernel identity reader (the host's `process_identity`); the first one wins.
pub fn set_identity_reader(reader: IdentityReader) {
    let _ = identity_reader().set(reader);
}

fn notify() {
    // Listeners run outside the lock: they read snapshot() again. They run before register()
    // returns, so a listener that writes the record makes it durable before the caller goes on.
    let listeners: Vec<Listener> = registry()
        .lock()
        .expect("owned groups")
        .listeners
        .values()
        .cloned()
        .collect();
    for listener in listeners {
        listener();
    }
}

/// A registered process group; dropping it removes the group from the record.
#[derive(Debug)]
#[must_use = "the group stays recorded only while this guard lives"]
pub struct OwnedGroup {
    id: u64,
    pgid: i32,
}

impl OwnedGroup {
    pub fn pgid(&self) -> i32 {
        self.pgid
    }
}

impl Drop for OwnedGroup {
    fn drop(&mut self) {
        registry()
            .lock()
            .expect("owned groups")
            .groups
            .remove(&self.id);
        notify();
    }
}

/// Records the process group `pgid` (the pid of a child started with `process_group(0)`) for as
/// long as the returned guard lives. `None` for a pgid that names no real group (0, 1, negative).
pub fn register(pgid: i32) -> Option<OwnedGroup> {
    if pgid <= 1 {
        return None;
    }
    let identity = identity_reader().get().and_then(|read| read(pgid));
    let id = {
        let mut reg = registry().lock().expect("owned groups");
        reg.next += 1;
        let id = reg.next;
        reg.groups.insert(id, (pgid, identity));
        id
    };
    notify();
    Some(OwnedGroup { id, pgid })
}

/// Records the group a just-spawned `child` leads (Unix; elsewhere there are no groups to record).
pub fn register_child(child: &tokio::process::Child) -> Option<OwnedGroup> {
    if cfg!(unix) {
        child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(register)
    } else {
        None
    }
}

/// The groups recorded now with the identity read at registration (`None`: no reader installed,
/// or the leader was already gone), in registration order, one entry per group.
pub fn snapshot() -> Vec<(i32, Option<String>)> {
    let reg = registry().lock().expect("owned groups");
    let mut out: Vec<(i32, Option<String>)> = Vec::with_capacity(reg.groups.len());
    for (pgid, identity) in reg.groups.values() {
        if !out.iter().any(|(seen, _)| seen == pgid) {
            out.push((*pgid, identity.clone()));
        }
    }
    out
}

/// The process groups recorded now, without identities.
pub fn pgids() -> Vec<i32> {
    snapshot().into_iter().map(|(pgid, _)| pgid).collect()
}

/// Calls `listener` after every change; dropping the subscription stops it.
#[must_use = "the listener is removed when this subscription is dropped"]
pub struct Subscription(u64);

impl Drop for Subscription {
    fn drop(&mut self) {
        registry()
            .lock()
            .expect("owned groups")
            .listeners
            .remove(&self.0);
    }
}

pub fn subscribe(listener: impl Fn() + Send + Sync + 'static) -> Subscription {
    let mut reg = registry().lock().expect("owned groups");
    reg.next += 1;
    let id = reg.next;
    reg.listeners.insert(id, Arc::new(listener));
    Subscription(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Other tests in this binary may hold groups too: assertions look at this test's own pgids.
    #[test]
    fn a_group_is_recorded_while_its_guard_lives_and_listeners_hear_each_change() {
        let heard = Arc::new(AtomicUsize::new(0));
        let sub = subscribe({
            let heard = heard.clone();
            move || {
                heard.fetch_add(1, Ordering::SeqCst);
            }
        });
        assert!(register(0).is_none() && register(1).is_none() && register(-5).is_none());
        let a = register(910_001).expect("group a");
        let b = register(910_002).expect("group b");
        let again = register(910_001).expect("same group twice");
        let now = pgids();
        assert_eq!(
            now.iter().filter(|g| **g == 910_001).count(),
            1,
            "listed once"
        );
        assert!(now.contains(&910_002));
        drop(a);
        assert!(pgids().contains(&910_001), "still held by the second guard");
        drop(again);
        assert!(!pgids().contains(&910_001));
        drop(b);
        assert!(!pgids().contains(&910_002));
        assert!(
            heard.load(Ordering::SeqCst) >= 6,
            "every register and drop notified"
        );
        drop(sub);
        let before = heard.load(Ordering::SeqCst);
        let c = register(910_003).expect("group c");
        drop(c);
        assert_eq!(
            heard.load(Ordering::SeqCst),
            before,
            "no calls after unsubscribing"
        );
    }
}
