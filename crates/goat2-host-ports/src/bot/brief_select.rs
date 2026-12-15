//! Bounded selection of recent children while retaining all open work.
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

pub struct BriefChildren<T> {
    pub recent: Vec<T>,
    pub open: Vec<T>,
}

struct Entry<K, T> {
    key: K,
    index: usize,
    item: T,
}
impl<K: Ord, T> PartialEq for Entry<K, T> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl<K: Ord, T> Eq for Entry<K, T> {}
impl<K: Ord, T> PartialOrd for Entry<K, T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<K: Ord, T> Ord for Entry<K, T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key
            .cmp(&other.key)
            .then_with(|| other.index.cmp(&self.index))
    }
}

/// Select newest `k` and all open items. Equal keys retain input order.
/// Sorting open work costs O(M log M) for M open items; the recent heap costs O(N log k).
pub fn select<T: Clone, K: Ord + Clone>(
    items: impl IntoIterator<Item = T>,
    mut key: impl FnMut(&T) -> K,
    mut is_open: impl FnMut(&T) -> bool,
    k: usize,
) -> BriefChildren<T> {
    let mut heap: BinaryHeap<Reverse<Entry<K, T>>> = BinaryHeap::new();
    let mut open = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let key = key(&item);
        if is_open(&item) {
            open.push(Entry {
                key: key.clone(),
                index,
                item: item.clone(),
            });
        }
        if k == 0 {
            continue;
        }
        let entry = Entry { key, index, item };
        if heap.len() < k {
            heap.push(Reverse(entry));
        } else if heap.peek().is_some_and(|oldest| entry > oldest.0) {
            heap.pop();
            heap.push(Reverse(entry));
        }
    }
    let recent = heap
        .into_sorted_vec()
        .into_iter()
        .map(|entry| entry.0.item)
        .collect();
    open.sort_by(|a, b| b.cmp(a));
    BriefChildren {
        recent,
        open: open.into_iter().map(|entry| entry.item).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_stable_sort() {
        for n in [0, 1, 15, 16, 1134] {
            let input: Vec<_> = (0..n).map(|i| (i, (i * 97) % 43, i % 11 == 0)).collect();
            let got = select(input.clone(), |x| x.1, |x| x.2, 15);
            let mut expected = input;
            expected.sort_by_key(|item| Reverse(item.1));
            assert_eq!(
                got.recent,
                expected.iter().take(15).copied().collect::<Vec<_>>()
            );
            assert_eq!(
                got.open,
                expected.into_iter().filter(|x| x.2).collect::<Vec<_>>()
            );
        }
    }
    #[test]
    fn scale_and_comparisons() {
        use std::{cell::Cell, rc::Rc};
        #[derive(Clone, Eq)]
        struct Key(usize, Rc<Cell<usize>>);
        impl PartialEq for Key {
            fn eq(&self, other: &Self) -> bool {
                self.cmp(other) == Ordering::Equal
            }
        }
        impl PartialOrd for Key {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for Key {
            fn cmp(&self, other: &Self) -> Ordering {
                self.1.set(self.1.get() + 1);
                self.0.cmp(&other.0)
            }
        }
        let count = Rc::new(Cell::new(0));
        let got = select(0..1140, |i| Key(*i, count.clone()), |i| *i < 6, 15);
        assert_eq!(got.recent, (1125..1140).rev().collect::<Vec<_>>());
        assert_eq!(got.open, (0..6).rev().collect::<Vec<_>>());
        assert!(count.get() <= 1140 * 6 + 100, "{}", count.get());
    }
}
