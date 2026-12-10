//! ETag reuse for GET reads: a bounded cache keyed by credential scope and request.

use std::collections::{HashMap, VecDeque};

#[derive(Clone)]
pub(super) struct CachedRead {
    pub etag: String,
    pub status: u16,
    pub body: Vec<u8>,
}

/// Entries are keyed by (credential scope, request key) so an answer read with one credential is
/// never served to another. Oldest entries leave first once either bound is reached. Each scope has
/// a generation that a mutation bumps: a read that started under an older generation may not
/// publish its answer or be served from the cache. Generations are one integer per credential that
/// ever wrote through this client, plus one for writes sent without a credential.
pub(super) struct ConditionalCache {
    max_entries: usize,
    max_bytes: usize,
    bytes: usize,
    entries: HashMap<(String, String), CachedRead>,
    order: VecDeque<(String, String)>,
    generations: HashMap<String, u64>,
    /// Bumped by a write without a credential scope; part of every scope's generation.
    global: u64,
}

impl ConditionalCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries,
            max_bytes,
            bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
            generations: HashMap::new(),
            global: 0,
        }
    }

    pub fn get(&self, scope: &str, key: &str) -> Option<CachedRead> {
        self.entries
            .get(&(scope.to_owned(), key.to_owned()))
            .cloned()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn generation(&self, scope: &str) -> u64 {
        // Both parts only grow, so any bump changes the sum.
        self.global
            .wrapping_add(self.generations.get(scope).copied().unwrap_or(0))
    }

    /// Drop every entry and fence every read that is still out.
    pub fn invalidate_all(&mut self) {
        self.global = self.global.wrapping_add(1);
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }

    /// Drop every entry of `scope` and fence reads that are still out.
    pub fn invalidate_scope(&mut self, scope: &str) {
        let generation = self.generations.entry(scope.to_owned()).or_insert(0);
        *generation = generation.wrapping_add(1);
        let stale: Vec<_> = self
            .entries
            .keys()
            .filter(|(entry_scope, _)| entry_scope == scope)
            .cloned()
            .collect();
        for key in stale {
            self.remove_key(&key);
        }
    }

    /// Store `read` only if no mutation of `scope` happened since the read started.
    pub fn put_if_current(&mut self, scope: &str, key: &str, generation: u64, read: CachedRead) {
        if self.generation(scope) != generation {
            return;
        }
        let key = (scope.to_owned(), key.to_owned());
        self.remove_key(&key);
        let size = read.body.len() + read.etag.len();
        if self.max_entries == 0 || size > self.max_bytes {
            return;
        }
        while self.entries.len() >= self.max_entries || self.bytes + size > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(old) = self.entries.remove(&oldest) {
                self.bytes -= old.body.len() + old.etag.len();
            }
        }
        self.bytes += size;
        self.order.push_back(key.clone());
        self.entries.insert(key, read);
    }

    pub fn remove(&mut self, scope: &str, key: &str) {
        self.remove_key(&(scope.to_owned(), key.to_owned()));
    }

    fn remove_key(&mut self, key: &(String, String)) {
        if let Some(old) = self.entries.remove(key) {
            self.bytes -= old.body.len() + old.etag.len();
            self.order.retain(|k| k != key);
        }
    }
}
