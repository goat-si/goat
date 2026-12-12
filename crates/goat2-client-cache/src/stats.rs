use std::collections::VecDeque;

const WINDOW: usize = 4096;

/// Writer transaction durations (BEGIN IMMEDIATE returned .. COMMIT returned) over the last 4096 commits.
#[derive(Default)]
pub(crate) struct TxTimes {
    recent: VecDeque<u64>,
    committed: u64,
    max_micros: u64,
}

impl TxTimes {
    pub(crate) fn record(&mut self, micros: u64) {
        if self.recent.len() == WINDOW {
            self.recent.pop_front();
        }
        self.recent.push_back(micros);
        self.committed += 1;
        self.max_micros = self.max_micros.max(micros);
    }

    pub(crate) fn committed(&self) -> u64 {
        self.committed
    }

    pub(crate) fn max_micros(&self) -> u64 {
        self.max_micros
    }

    /// Nearest-rank p99 of the window; 0 before the first commit.
    pub(crate) fn p99_micros(&self) -> u64 {
        if self.recent.is_empty() {
            return 0;
        }
        let mut sorted: Vec<u64> = self.recent.iter().copied().collect();
        sorted.sort_unstable();
        let rank = (sorted.len() * 99).div_ceil(100).max(1);
        sorted[rank - 1]
    }
}

#[cfg(test)]
mod tests {
    use super::TxTimes;

    #[test]
    fn p99_is_nearest_rank() {
        let mut t = TxTimes::default();
        assert_eq!(t.p99_micros(), 0);
        for v in 1..=100 {
            t.record(v);
        }
        assert_eq!(t.p99_micros(), 99);
        assert_eq!(t.max_micros(), 100);
        assert_eq!(t.committed(), 100);
    }
}
