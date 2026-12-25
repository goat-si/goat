//! Which idle build output goes now, from numbers alone: past its time, over the size budget, or
//! while the disk is low; oldest first, and never within [MIN_IDLE].

use std::time::Duration;

const HOUR: Duration = Duration::from_secs(60 * 60);
/// Nothing goes sooner, whatever the sizes.
pub const MIN_IDLE: Duration = HOUR.saturating_mul(2);
/// Output of a tool whose running builds cannot be seen never goes sooner.
pub const MIN_IDLE_UNSEEN: Duration = HOUR.saturating_mul(24);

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
    /// The tool's locks tell whether a build runs.
    pub seen: bool,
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

/// The items that go, oldest first, by their place in "items".
pub fn choose(items: &[Item], policy: &Policy) -> Vec<(usize, Why)> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|a, b| items[*b].idle.cmp(&items[*a].idle).then(a.cmp(b)));
    let floor = |item: &Item| if item.seen { MIN_IDLE } else { MIN_IDLE_UNSEEN };
    let is_old = |item: &Item| item.idle >= policy.after.max(floor(item));
    let mut left = items
        .iter()
        .filter(|item| !is_old(item))
        .filter_map(|item| item.bytes)
        .fold(0u64, u64::saturating_add);
    let over = policy.budget.is_some_and(|budget| left > budget);
    let goal = policy.budget.map_or(u64::MAX, |budget| budget / 5 * 4);
    let mut chosen = Vec::new();
    for at in order {
        let item = &items[at];
        if is_old(item) {
            chosen.push((at, Why::Idle));
        } else if item.idle >= floor(item) {
            match item.bytes {
                Some(bytes) if over && left > goal => {
                    left = left.saturating_sub(bytes);
                    chosen.push((at, Why::OverBudget));
                }
                _ if item.disk_low => chosen.push((at, Why::DiskLow)),
                _ => {}
            }
        }
    }
    chosen
}
