//! Which idle build output goes now, from numbers alone: past its time, over the size budget, or
//! while the disk is low; oldest first, and never within its floor ([MIN_IDLE] or longer).

use std::time::Duration;

const HOUR: Duration = Duration::from_secs(60 * 60);
/// Nothing goes sooner, whatever the sizes.
pub const MIN_IDLE: Duration = HOUR.saturating_mul(2);
/// Output of a tool whose running builds cannot be seen never goes sooner.
pub const MIN_IDLE_UNSEEN: Duration = HOUR.saturating_mul(24);
/// Nor output of a release build, which takes long to make again.
pub const MIN_IDLE_RELEASE: Duration = HOUR.saturating_mul(72);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub after: Duration,
    /// Bytes idle output may hold; None: no limit.
    pub budget: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub idle: Duration,
    /// None: not measured. It counts nothing towards the budget.
    pub bytes: Option<u64>,
    /// It never goes sooner than this, whatever the sizes.
    pub floor: Duration,
    /// The volume it is on is low.
    pub disk_low: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Idle,
    OverBudget,
    /// Goes only while the disk is still low when its turn comes.
    DiskLow,
}

impl Why {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Idle => "not used for the set time",
            Self::OverBudget => "idle build output is over its size limit",
            Self::DiskLow => "the disk is low",
        }
    }
}

/// Hands out the items that go, oldest first, one at a time: what a removal really did changes
/// what the size limit still asks for.
pub struct Planner {
    policy: Policy,
    left: Vec<Option<Item>>,
    /// Over the limit, and not yet down to four fifths of it.
    trimming: bool,
}

impl Planner {
    pub fn new(items: Vec<Option<Item>>, policy: Policy) -> Self {
        Self {
            policy,
            left: items,
            trimming: false,
        }
    }

    /// The item handed out last stayed: from here on only what is over the whole limit goes, not
    /// what is over four fifths of it.
    pub fn refused(&mut self) {
        self.trimming = false;
    }

    /// The place of the next item and why it goes. Whether it went or stayed, it is not offered
    /// again and no longer counts: what cannot go must not push others out.
    pub fn next(&mut self) -> Option<(usize, Why)> {
        let mut waiting: Vec<(usize, Item)> = self
            .left
            .iter()
            .enumerate()
            .filter_map(|(at, item)| item.map(|item| (at, item)))
            // Output that may not go yet counts nothing towards the limit either.
            .filter(|(_, item)| item.idle >= item.floor)
            .collect();
        waiting.sort_by(|(a, x), (b, y)| y.idle.cmp(&x.idle).then(a.cmp(b)));
        let after = self.policy.after;
        let is_old = |item: &Item| item.idle >= after.max(item.floor);
        if let Some(budget) = self.policy.budget {
            let held = waiting
                .iter()
                .filter(|(_, item)| !is_old(item))
                .filter_map(|(_, item)| item.bytes)
                .fold(0u64, u64::saturating_add);
            self.trimming = held > budget || (self.trimming && held > budget / 5 * 4);
        }
        let next = waiting.iter().find_map(|(at, item)| {
            if is_old(item) {
                Some((*at, Why::Idle))
            } else if self.trimming && item.bytes.is_some() {
                Some((*at, Why::OverBudget))
            } else {
                item.disk_low.then_some((*at, Why::DiskLow))
            }
        })?;
        self.left[next.0] = None;
        Some(next)
    }
}
