//! The open append handles of the thread logs, at most a fixed number (the least recently used is
//! closed first), so the store's file descriptors do not grow with the number of threads.
//!
//! Handles are keyed by (slot key, generation). A slot bumps its generation whenever its handle
//! must not be used again; the old entry is never looked up and is closed when it ages out. Each
//! write holds an [Arc] clone of its handle, so closing an entry never waits for (or locks) the
//! thread that uses it.

use std::collections::HashMap;
use std::fs::File;
use std::sync::Arc;

pub struct Writers {
    cap: usize,
    tick: u64,
    open: HashMap<(u64, u64), (Arc<File>, u64)>,
}

impl Writers {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            tick: 0,
            open: HashMap::new(),
        }
    }

    /// The handle for the key, marked as just used.
    pub fn get(&mut self, key: (u64, u64)) -> Option<Arc<File>> {
        self.tick += 1;
        let tick = self.tick;
        self.open.get_mut(&key).map(|(file, used)| {
            *used = tick;
            file.clone()
        })
    }

    /// Keep the handle for the key, closing the least recently used handles over the cap.
    pub fn insert(&mut self, key: (u64, u64), file: Arc<File>) {
        self.tick += 1;
        self.open.insert(key, (file, self.tick));
        while self.open.len() > self.cap {
            let oldest = self
                .open
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| *k)
                .expect("over the cap, so not empty");
            self.open.remove(&oldest);
        }
    }

    /// Close every handle of a slot (any generation).
    pub fn forget(&mut self, slot_key: u64) {
        self.open.retain(|(slot, _), _| *slot != slot_key);
    }

    pub fn len(&self) -> usize {
        self.open.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_least_recently_used_handle_is_closed_over_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let file = || Arc::new(File::create(dir.path().join("f")).unwrap());
        let mut w = Writers::new(2);
        w.insert((1, 0), file());
        w.insert((2, 0), file());
        assert!(w.get((1, 0)).is_some());
        w.insert((3, 0), file());
        assert_eq!(w.len(), 2);
        assert!(w.get((2, 0)).is_none(), "2 was the least recently used");
        assert!(w.get((1, 0)).is_some() && w.get((3, 0)).is_some());
        w.insert((1, 1), file());
        w.forget(1);
        assert_eq!(w.len(), 1);
        assert!(w.get((3, 0)).is_some());
    }
}
