//! The commit pairs a file list answered with, and the paths it listed. `vcs_patch` serves only these.

use std::collections::{HashMap, HashSet, VecDeque};

use goat2_contracts::ThreadId;

/// Ranges remembered per thread.
const RANGES_PER_THREAD: usize = 32;
/// Paths remembered over all threads (about 100 bytes each). Past it the range unused for longest goes; its
/// patch then asks for the list again, as after a host restart.
const PATHS_KEPT: usize = 200_000;
/// What a range costs besides its paths, in paths.
const RANGE_COST: usize = 4;

pub(super) struct IssuedRange {
    pub(super) from: String,
    pub(super) to: String,
    pub(super) paths: HashSet<String>,
    pub(super) commit_range: bool,
    pub(super) root: bool,
}

impl IssuedRange {
    fn cost(&self) -> usize {
        self.paths.len() + RANGE_COST
    }
}

struct Kept {
    range: IssuedRange,
    last_use: u64,
}

#[derive(Default)]
pub(super) struct IssuedRanges {
    /// Newest last.
    threads: HashMap<ThreadId, VecDeque<Kept>>,
    /// The cost of every range kept.
    cost: usize,
    uses: u64,
}

impl IssuedRanges {
    pub(super) fn add(&mut self, thread: &ThreadId, range: IssuedRange) {
        self.uses += 1;
        self.cost += range.cost();
        let ranges = self.threads.entry(thread.clone()).or_default();
        if let Some(at) = ranges
            .iter()
            .position(|k| k.range.from == range.from && k.range.to == range.to)
        {
            self.cost -= ranges.remove(at).map_or(0, |k| k.range.cost());
        }
        ranges.push_back(Kept {
            range,
            last_use: self.uses,
        });
        if ranges.len() > RANGES_PER_THREAD {
            self.cost -= ranges.pop_front().map_or(0, |k| k.range.cost());
        }
        while self.cost > PATHS_KEPT && self.drop_least_recent() {}
    }

    /// Whether the range is a commit range and a root diff, when the thread was given it with every path.
    pub(super) fn mode(
        &mut self,
        thread: &ThreadId,
        from: &str,
        to: &str,
        paths: &[String],
    ) -> Option<(bool, bool)> {
        let kept = self.threads.get_mut(thread)?.iter_mut().find(|k| {
            k.range.from == from
                && k.range.to == to
                && paths.iter().all(|p| k.range.paths.contains(p))
        })?;
        self.uses += 1;
        kept.last_use = self.uses;
        Some((kept.range.commit_range, kept.range.root))
    }

    pub(super) fn forget(&mut self, thread: &ThreadId) {
        for kept in self.threads.remove(thread).into_iter().flatten() {
            self.cost -= kept.range.cost();
        }
    }

    /// Never the range just added: the answer that names it is on its way.
    fn drop_least_recent(&mut self) -> bool {
        let oldest = self
            .threads
            .iter()
            .flat_map(|(thread, ranges)| {
                ranges
                    .iter()
                    .enumerate()
                    .map(move |(at, k)| (k.last_use, thread, at))
            })
            .filter(|(last_use, _, _)| *last_use != self.uses)
            .min_by_key(|(last_use, _, _)| *last_use)
            .map(|(_, thread, at)| (thread.clone(), at));
        let Some((thread, at)) = oldest else {
            return false;
        };
        if let Some(ranges) = self.threads.get_mut(&thread) {
            self.cost -= ranges.remove(at).map_or(0, |k| k.range.cost());
            if ranges.is_empty() {
                self.threads.remove(&thread);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(name: &str, paths: usize) -> IssuedRange {
        IssuedRange {
            from: format!("{name}-from"),
            to: format!("{name}-to"),
            paths: (0..paths).map(|i| format!("src/{name}/{i}.rs")).collect(),
            commit_range: true,
            root: false,
        }
    }

    fn served(ranges: &mut IssuedRanges, thread: &str, name: &str) -> bool {
        let asked = [format!("src/{name}/0.rs")];
        ranges
            .mode(
                &ThreadId::new(thread),
                &format!("{name}-from"),
                &format!("{name}-to"),
                &asked,
            )
            .is_some()
    }

    fn cost(ranges: &IssuedRanges) -> usize {
        ranges
            .threads
            .values()
            .flatten()
            .map(|k| k.range.cost())
            .sum()
    }

    #[test]
    fn a_thousand_threads_stay_within_the_bound_and_a_used_range_stays() {
        let mut ranges = IssuedRanges::default();
        ranges.add(&ThreadId::new("open"), range("open", 1_000));
        for i in 0..1_000 {
            ranges.add(&ThreadId::new(format!("t{i}")), range("x", 1_000));
            assert!(
                served(&mut ranges, "open", "open"),
                "the range in use at {i}"
            );
            assert!(
                served(&mut ranges, &format!("t{i}"), "x"),
                "the newest at {i}"
            );
        }
        assert!(ranges.cost <= PATHS_KEPT);
        assert_eq!(ranges.cost, cost(&ranges));
        assert!(!served(&mut ranges, "t0", "x"));
        assert!(ranges.threads.len() < 200);
    }

    #[test]
    fn one_list_past_the_bound_is_still_served_to_its_thread_only() {
        let mut ranges = IssuedRanges::default();
        ranges.add(&ThreadId::new("small"), range("small", 1));
        ranges.add(&ThreadId::new("big"), range("big", PATHS_KEPT + 1));
        assert!(served(&mut ranges, "big", "big"));
        assert!(!served(&mut ranges, "small", "small"));
        assert!(!served(&mut ranges, "small", "big"));
    }

    #[test]
    fn a_thread_keeps_its_newest_ranges_and_forgets_all_at_once() {
        let mut ranges = IssuedRanges::default();
        let thread = ThreadId::new("t");
        for i in 0..=RANGES_PER_THREAD {
            ranges.add(&thread, range(&format!("r{i}"), 2));
        }
        ranges.add(&thread, range("r5", 3));
        assert!(!served(&mut ranges, "t", "r0"));
        assert!(served(&mut ranges, "t", "r1"));
        assert_eq!(ranges.threads[&thread].len(), RANGES_PER_THREAD);
        assert_eq!(ranges.cost, cost(&ranges));
        ranges.forget(&thread);
        assert_eq!((ranges.cost, ranges.threads.len()), (0, 0));
    }
}
