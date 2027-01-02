//! Bounded O(1) LRU cache for immutable/rarely-mutating thread lineage lookups.
//!
//! Caches resolved thread lineage (root thread, parent, fork ancestor chain, side-chat owner,
//! launcher, subagent flag) up to [`LINEAGE_LRU_CAPACITY`] (4,096) entries so routing, rollups,
//! and retention checks avoid repeated ancestry walks across hot thread sets.

use std::collections::HashMap;

use goat2_contracts::{ThreadCard, ThreadId, ThreadKind};

/// Maximum number of resolved thread lineage entries retained in memory.
pub const LINEAGE_LRU_CAPACITY: usize = 4_096;
/// Safety cap on ancestry walk depth against malformed cycles.
const MAX_LINEAGE_DEPTH: usize = 64;

/// Cached thread lineage resolved from indexed cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadLineage {
    pub thread_id: ThreadId,
    pub root_thread_id: ThreadId,
    pub parent_thread_id: Option<ThreadId>,
    pub forked_from_thread_id: Option<ThreadId>,
    pub side_chat_of_thread_id: Option<ThreadId>,
    pub launched_by_thread_id: Option<ThreadId>,
    pub is_subagent: bool,
    /// Ordered from immediate fork parent up to the oldest ancestor.
    pub fork_ancestors: Vec<ThreadId>,
}

struct Node {
    key: ThreadId,
    value: ThreadLineage,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Bounded O(1) LRU cache with no external crate dependencies.
pub struct LineageLruCache {
    capacity: usize,
    map: HashMap<ThreadId, usize>,
    nodes: Vec<Option<Node>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl Default for LineageLruCache {
    fn default() -> Self {
        Self::with_capacity(LINEAGE_LRU_CAPACITY)
    }
}

impl LineageLruCache {
    pub fn with_capacity(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            capacity,
            map: HashMap::with_capacity(capacity.min(1024)),
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// Look up `id` and promote it to most-recently-used.
    pub fn get(&mut self, id: &ThreadId) -> Option<ThreadLineage> {
        let idx = *self.map.get(id)?;
        self.move_to_front(idx);
        self.nodes[idx].as_ref().map(|n| n.value.clone())
    }

    /// Insert or update `lineage`, evicting the least-recently-used entry if at capacity.
    pub fn insert(&mut self, lineage: ThreadLineage) {
        let key = lineage.thread_id.clone();
        if let Some(&idx) = self.map.get(&key) {
            if let Some(node) = self.nodes[idx].as_mut() {
                node.value = lineage;
            }
            self.move_to_front(idx);
            return;
        }
        if self.map.len() >= self.capacity {
            self.evict_tail();
        }
        let idx = if let Some(slot) = self.free.pop() {
            self.nodes[slot] = Some(Node {
                key: key.clone(),
                value: lineage,
                prev: None,
                next: self.head,
            });
            slot
        } else {
            let slot = self.nodes.len();
            self.nodes.push(Some(Node {
                key: key.clone(),
                value: lineage,
                prev: None,
                next: self.head,
            }));
            slot
        };
        if let Some(old_head) = self.head
            && let Some(node) = self.nodes[old_head].as_mut()
        {
            node.prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
        self.map.insert(key, idx);
    }

    /// Invalidate one thread's cached entry.
    pub fn invalidate(&mut self, id: &ThreadId) {
        let Some(idx) = self.map.remove(id) else {
            return;
        };
        self.unlink(idx);
        self.nodes[idx] = None;
        self.free.push(idx);
    }

    /// Clear every entry (used on bulk rebuilds or structural re-parenting).
    pub fn clear(&mut self) {
        self.map.clear();
        self.nodes.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.unlink(idx);
        if let Some(node) = self.nodes[idx].as_mut() {
            node.prev = None;
            node.next = self.head;
        }
        if let Some(old_head) = self.head
            && let Some(node) = self.nodes[old_head].as_mut()
        {
            node.prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
    }

    fn unlink(&mut self, idx: usize) {
        let (prev, next) = match self.nodes[idx].as_ref() {
            Some(node) => (node.prev, node.next),
            None => return,
        };
        match prev {
            Some(p) => {
                if let Some(node) = self.nodes[p].as_mut() {
                    node.next = next;
                }
            }
            None => self.head = next,
        }
        match next {
            Some(n) => {
                if let Some(node) = self.nodes[n].as_mut() {
                    node.prev = prev;
                }
            }
            None => self.tail = prev,
        }
    }

    fn evict_tail(&mut self) {
        let Some(idx) = self.tail else {
            return;
        };
        self.unlink(idx);
        if let Some(node) = self.nodes[idx].take() {
            self.map.remove(&node.key);
        }
        self.free.push(idx);
    }
}

/// Resolve a thread's lineage from a card lookup closure (walking parent / fork / side-chat links
/// with cycle protection).
pub fn resolve_lineage<'a>(
    id: &ThreadId,
    mut card_of: impl FnMut(&ThreadId) -> Option<&'a ThreadCard>,
) -> Option<ThreadLineage> {
    let card = card_of(id)?;
    let parent_thread_id = card.parent.as_ref().map(|p| p.thread_id.clone());
    let forked_from_thread_id = card.forked_from.as_ref().map(|f| f.thread_id.clone());
    let side_chat_of_thread_id = card.side_chat_of.clone();
    let launched_by_thread_id = card
        .launched_by
        .as_ref()
        .map(|l| ThreadId::new(l.thread_id.as_str()));
    let is_subagent = card.kind == ThreadKind::Worker || card.parent.is_some();

    let mut fork_ancestors = Vec::new();
    let mut cur_fork = forked_from_thread_id.clone();
    let mut seen_forks = std::collections::HashSet::new();
    seen_forks.insert(id.clone());
    while let Some(next_id) = cur_fork {
        if fork_ancestors.len() >= MAX_LINEAGE_DEPTH || !seen_forks.insert(next_id.clone()) {
            break;
        }
        fork_ancestors.push(next_id.clone());
        cur_fork = card_of(&next_id)
            .and_then(|c| c.forked_from.as_ref())
            .map(|f| f.thread_id.clone());
    }

    let mut root_thread_id = id.clone();
    let mut seen_roots = std::collections::HashSet::new();
    seen_roots.insert(id.clone());
    for _ in 0..MAX_LINEAGE_DEPTH {
        let next = card_of(&root_thread_id).and_then(|c| {
            c.parent
                .as_ref()
                .map(|p| p.thread_id.clone())
                .or_else(|| c.forked_from.as_ref().map(|f| f.thread_id.clone()))
                .or_else(|| c.side_chat_of.clone())
        });
        match next {
            Some(up) if seen_roots.insert(up.clone()) => root_thread_id = up,
            _ => break,
        }
    }

    Some(ThreadLineage {
        thread_id: id.clone(),
        root_thread_id,
        parent_thread_id,
        forked_from_thread_id,
        side_chat_of_thread_id,
        launched_by_thread_id,
        is_subagent,
        fork_ancestors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_lineage(id: &str) -> ThreadLineage {
        ThreadLineage {
            thread_id: ThreadId::new(id),
            root_thread_id: ThreadId::new(id),
            parent_thread_id: None,
            forked_from_thread_id: None,
            side_chat_of_thread_id: None,
            launched_by_thread_id: None,
            is_subagent: false,
            fork_ancestors: Vec::new(),
        }
    }

    #[test]
    fn lineage_lru_caps_at_4096_and_evicts_least_recently_used() {
        let mut lru = LineageLruCache::with_capacity(LINEAGE_LRU_CAPACITY);
        for i in 0..LINEAGE_LRU_CAPACITY {
            lru.insert(dummy_lineage(&format!("t-{i}")));
        }
        assert_eq!(lru.len(), LINEAGE_LRU_CAPACITY);
        // Touch t-0 so t-1 becomes the least recently used entry.
        assert!(lru.get(&ThreadId::new("t-0")).is_some());
        lru.insert(dummy_lineage("t-overflow"));
        assert_eq!(lru.len(), LINEAGE_LRU_CAPACITY);
        assert!(lru.get(&ThreadId::new("t-0")).is_some());
        assert!(lru.get(&ThreadId::new("t-1")).is_none());
        assert!(lru.get(&ThreadId::new("t-overflow")).is_some());
        lru.invalidate(&ThreadId::new("t-0"));
        assert!(lru.get(&ThreadId::new("t-0")).is_none());
    }
}
