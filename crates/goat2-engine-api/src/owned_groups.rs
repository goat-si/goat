//! Process groups of host children that are not engine sessions and must not outlive the host
//! (A9 zero-orphan quit). A child that leads its own process group (`process_group(0)`) is out of
//! reach of the signal the desktop app sends to the host's group when a quit runs past its grace. If
//! the child also has no way to notice the host is gone (stdin is null, or it waits for queued work
//! before it reads EOF), it outlives the host. Registering its group here puts it in `host.json`
//! `engineGroups` beside the engine sessions (goat2-host `server.rs`), so the app ends it right
//! after the host (apps/desktop/src/hostEngineGroups.ts) and the next host start kills it if it is
//! still there (`kill_leftovers`, identity checked). Process-wide: one host per process.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

type Listener = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Registry {
    next: u64,
    groups: BTreeMap<u64, i32>,
    listeners: BTreeMap<u64, Listener>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(Mutex::default)
}

fn notify() {
    // Listeners run outside the lock: they read snapshot() again.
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
    let id = {
        let mut reg = registry().lock().expect("owned groups");
        reg.next += 1;
        let id = reg.next;
        reg.groups.insert(id, pgid);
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

/// The groups recorded now, in registration order, without duplicates.
pub fn snapshot() -> Vec<i32> {
    let reg = registry().lock().expect("owned groups");
    let mut out: Vec<i32> = Vec::with_capacity(reg.groups.len());
    for pgid in reg.groups.values() {
        if !out.contains(pgid) {
            out.push(*pgid);
        }
    }
    out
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
        let now = snapshot();
        assert_eq!(
            now.iter().filter(|g| **g == 910_001).count(),
            1,
            "listed once"
        );
        assert!(now.contains(&910_002));
        drop(a);
        assert!(
            snapshot().contains(&910_001),
            "still held by the second guard"
        );
        drop(again);
        assert!(!snapshot().contains(&910_001));
        drop(b);
        assert!(!snapshot().contains(&910_002));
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
