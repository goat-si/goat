//! Pure deterministic Priority Inbox & Activity state machine.
//!
//! Mirrors GOAT 2's inbox bucketing, snooze/unsnooze reverse-state preservation, early hand-raise
//! rules (`packages/client-runtime/src/state/threadSettled.ts`), per-tab badge counters,
//! `OwnedAgentsOnly` filtering, and deterministic read-state mutations.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};

use crate::activity::rules::{
    StoredActivityItem, add_bucket_to_badge, can_snooze_input, concrete_tab_index,
    estimate_change_bytes, matches_filter, project_bucket_stored, project_bucket_without_snooze,
    project_item_without_snooze, project_stored, sub_bucket_from_badge, validate_item_input,
};
use crate::activity::types::{
    ActivityBucket, ActivityChange, ActivityChangeBatch, ActivityFilter, ActivityItem,
    ActivityItemInput, ActivityItemKey, ActivitySummary, ActivityTab, ActivityTabBadges,
    SnoozeRecord,
};
use crate::activity::{ActivityError, MAX_ACTIVITY_ITEMS};
use crate::contracts::{CoreContractError, DEFAULT_DRAIN_BATCH_BYTES};

#[derive(Debug, Clone, Copy)]
struct UnsnoozedSummaryCache {
    all_total: ActivityTabBadges,
    all_by_tab: [ActivityTabBadges; 3],
    owned_total: ActivityTabBadges,
    owned_by_tab: [ActivityTabBadges; 3],
}

impl Default for UnsnoozedSummaryCache {
    fn default() -> Self {
        let tabs = [
            ActivityTabBadges::empty(ActivityTab::Threads),
            ActivityTabBadges::empty(ActivityTab::Bots),
            ActivityTabBadges::empty(ActivityTab::Approvals),
        ];
        Self {
            all_total: ActivityTabBadges::empty(ActivityTab::All),
            all_by_tab: tabs,
            owned_total: ActivityTabBadges::empty(ActivityTab::All),
            owned_by_tab: tabs,
        }
    }
}

impl UnsnoozedSummaryCache {
    fn add(&mut self, stored: &StoredActivityItem) {
        if stored.input.is_archived {
            return;
        }
        let bucket = project_bucket_without_snooze(&stored.input);
        add_bucket_to_badge(&mut self.all_total, bucket);
        if let Some(idx) = concrete_tab_index(stored.input.tab) {
            add_bucket_to_badge(&mut self.all_by_tab[idx], bucket);
        }
        if stored.input.owned_by_current_user {
            add_bucket_to_badge(&mut self.owned_total, bucket);
            if let Some(idx) = concrete_tab_index(stored.input.tab) {
                add_bucket_to_badge(&mut self.owned_by_tab[idx], bucket);
            }
        }
    }

    fn remove(&mut self, stored: &StoredActivityItem) {
        if stored.input.is_archived {
            return;
        }
        let bucket = project_bucket_without_snooze(&stored.input);
        sub_bucket_from_badge(&mut self.all_total, bucket);
        if let Some(idx) = concrete_tab_index(stored.input.tab) {
            sub_bucket_from_badge(&mut self.all_by_tab[idx], bucket);
        }
        if stored.input.owned_by_current_user {
            sub_bucket_from_badge(&mut self.owned_total, bucket);
            if let Some(idx) = concrete_tab_index(stored.input.tab) {
                sub_bucket_from_badge(&mut self.owned_by_tab[idx], bucket);
            }
        }
    }
}

fn untrack_stored(
    unsnoozed_summary: &mut UnsnoozedSummaryCache,
    snoozed_keys: &mut BTreeSet<ActivityItemKey>,
    stored: &StoredActivityItem,
) {
    if stored.input.snoozed_until_ms.is_some() {
        snoozed_keys.remove(&stored.input.key);
    } else {
        unsnoozed_summary.remove(stored);
    }
}

/// Pure deterministic Priority Inbox store with byte-budgeted pull-drain change queue.
#[derive(Debug, Default)]
pub struct ActivityInboxStore {
    items: BTreeMap<ActivityItemKey, StoredActivityItem>,
    /// Incremental O(1) badge counts for all items with `snoozed_until_ms.is_none()`.
    unsnoozed_summary: UnsnoozedSummaryCache,
    /// Keys of items carrying `snoozed_until_ms.is_some()` whose bucket depends on `now_ms`.
    snoozed_keys: BTreeSet<ActivityItemKey>,
    revision: u64,
    changes: VecDeque<ActivityChange>,
    #[cfg(test)]
    list_items_calls: AtomicU64,
    #[cfg(test)]
    summary_items_scanned: AtomicU64,
}

impl ActivityInboxStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.changes.len() as u64
    }

    #[cfg(test)]
    pub fn list_items_calls(&self) -> u64 {
        self.list_items_calls.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub fn summary_items_scanned(&self) -> u64 {
        self.summary_items_scanned.load(Ordering::Relaxed)
    }

    /// Insert or update an activity item from host projection data.
    ///
    /// Preserves local reverse-snooze state while the item remains snoozed on the same deadline,
    /// and preserves monotonically newer local read timestamps (`last_read_at_ms`).
    pub fn upsert_item(
        &mut self,
        mut input: ActivityItemInput,
        now_ms: u64,
    ) -> Result<ActivityItem, ActivityError> {
        validate_item_input(&input)?;
        if !self.items.contains_key(&input.key) && self.items.len() >= MAX_ACTIVITY_ITEMS {
            return Err(ActivityError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "activity_items".into(),
                    limit: MAX_ACTIVITY_ITEMS as u64,
                },
            ));
        }

        let existing = self.items.get(&input.key).cloned();
        if let Some(prev) = &existing
            && let Some(prev_read) = prev.input.last_read_at_ms
        {
            input.last_read_at_ms = Some(
                input
                    .last_read_at_ms
                    .map_or(prev_read, |incoming| incoming.max(prev_read)),
            );
        }

        let snooze = match (
            input.snoozed_until_ms,
            existing.as_ref().and_then(|e| e.snooze.clone()),
        ) {
            (Some(until_ms), Some(mut prev_snooze)) if prev_snooze.snoozed_until_ms == until_ms => {
                if input.snoozed_at_ms.is_some() {
                    prev_snooze.snoozed_at_ms = input.snoozed_at_ms;
                }
                if let Some(incoming_read) = input.last_read_at_ms {
                    prev_snooze.previous_last_read_at_ms = Some(
                        prev_snooze
                            .previous_last_read_at_ms
                            .map_or(incoming_read, |prev| prev.max(incoming_read)),
                    );
                }
                Some(prev_snooze)
            }
            (Some(until_ms), _) => {
                let prev_bucket = existing
                    .as_ref()
                    .map(|prev| project_item_without_snooze(&prev.input).0)
                    .unwrap_or_else(|| project_item_without_snooze(&input).0);
                Some(SnoozeRecord {
                    snoozed_at_ms: input.snoozed_at_ms,
                    snoozed_until_ms: until_ms,
                    previous_bucket: prev_bucket,
                    previous_last_read_at_ms: input.last_read_at_ms,
                    previous_is_settled: existing
                        .as_ref()
                        .map_or(input.is_settled, |e| e.input.is_settled),
                })
            }
            (None, _) => None,
        };

        let stored = StoredActivityItem { input, snooze };
        let projected = project_stored(&stored, now_ms);
        if let Some(prev) = &existing {
            self.untrack_item(prev);
        }
        self.track_item(&stored);
        self.items.insert(stored.input.key.clone(), stored);
        self.push_item_upserted(projected.clone(), now_ms);
        Ok(projected)
    }

    /// Remove an activity item by key. Returns `true` if the item existed.
    pub fn remove_item(&mut self, key: &ActivityItemKey, now_ms: u64) -> bool {
        let Some(removed) = self.items.remove(key) else {
            return false;
        };
        self.untrack_item(&removed);
        let rev = self.next_rev();
        self.changes.push_back(ActivityChange::ItemRemoved {
            key: key.clone(),
            rev,
        });
        self.push_summary_updated(now_ms);
        true
    }

    /// Look up and project a single activity item directly by key in O(log N) without scanning or
    /// sorting the full inbox.
    pub fn get_item(&self, key: &ActivityItemKey, now_ms: u64) -> Option<ActivityItem> {
        self.items
            .get(key)
            .map(|stored| project_stored(stored, now_ms))
    }

    /// Return whether an item is currently eligible for snoozing (mirrors `canSnooze` in TS).
    pub fn can_snooze(&self, key: &ActivityItemKey) -> Result<bool, ActivityError> {
        let stored = self.get_stored(key)?;
        Ok(can_snooze_input(&stored.input))
    }

    /// Snooze an item until `until_ms`, recording its exact pre-snooze reverse state.
    pub fn snooze_item(
        &mut self,
        key: &ActivityItemKey,
        now_ms: u64,
        until_ms: u64,
    ) -> Result<ActivityItem, ActivityError> {
        if until_ms <= now_ms {
            return Err(ActivityError::Contract(CoreContractError::InvalidInput {
                field: "until_ms".into(),
                reason: "snooze deadline must be strictly after now_ms".into(),
            }));
        }
        let (projected, updated_stored) = {
            let stored = self.get_stored(key)?;
            if !can_snooze_input(&stored.input) {
                return Err(ActivityError::Contract(CoreContractError::Conflict {
                    reason:
                        "cannot snooze item with active approvals, subagent requests, or guest messages"
                            .into(),
                }));
            }
            let mut next = stored.clone();
            let (previous_bucket, _) = project_item_without_snooze(&next.input);
            let record = SnoozeRecord {
                snoozed_at_ms: Some(now_ms),
                snoozed_until_ms: until_ms,
                previous_bucket,
                previous_last_read_at_ms: next.input.last_read_at_ms,
                previous_is_settled: next.input.is_settled,
            };
            next.input.snoozed_at_ms = Some(now_ms);
            next.input.snoozed_until_ms = Some(until_ms);
            next.snooze = Some(record);
            let projected = project_stored(&next, now_ms);
            (projected, next)
        };
        if let Some(prev) = self.items.get(key) {
            untrack_stored(&mut self.unsnoozed_summary, &mut self.snoozed_keys, prev);
        }
        self.track_item(&updated_stored);
        self.items.insert(key.clone(), updated_stored);
        self.push_item_upserted(projected.clone(), now_ms);
        Ok(projected)
    }

    /// Manually unsnooze an item, restoring its exact pre-snooze reverse state.
    pub fn unsnooze_item(
        &mut self,
        key: &ActivityItemKey,
        now_ms: u64,
    ) -> Result<ActivityItem, ActivityError> {
        let (projected, updated_stored) = {
            let stored = self.get_stored(key)?;
            let Some(prev_snooze) = stored.snooze.clone() else {
                return Err(ActivityError::Contract(CoreContractError::Conflict {
                    reason: format!("activity item `{}` is not snoozed", key.item_id),
                }));
            };
            let mut next = stored.clone();
            next.snooze = None;
            next.input.snoozed_at_ms = None;
            next.input.snoozed_until_ms = None;
            next.input.is_settled = prev_snooze.previous_is_settled;
            next.input.last_read_at_ms = prev_snooze.previous_last_read_at_ms;
            let projected = project_stored(&next, now_ms);
            (projected, next)
        };
        if let Some(prev) = self.items.get(key) {
            untrack_stored(&mut self.unsnoozed_summary, &mut self.snoozed_keys, prev);
        }
        self.track_item(&updated_stored);
        self.items.insert(key.clone(), updated_stored);
        self.push_item_upserted(projected.clone(), now_ms);
        Ok(projected)
    }

    /// Wake any items whose snooze deadline has elapsed (`snoozed_until_ms <= now_ms`).
    pub fn process_expired_snoozes(&mut self, now_ms: u64) -> Vec<ActivityItemKey> {
        let expired: Vec<ActivityItemKey> = self
            .snoozed_keys
            .iter()
            .filter_map(|key| {
                let stored = self.items.get(key)?;
                let until = stored.input.snoozed_until_ms?;
                (until <= now_ms).then(|| key.clone())
            })
            .collect();

        if expired.is_empty() {
            return expired;
        }

        for key in &expired {
            if let Some(mut next) = self.items.get(key).cloned() {
                self.untrack_item(&next);
                next.input.snoozed_at_ms = None;
                next.input.snoozed_until_ms = None;
                if let Some(prev) = next.snooze.take() {
                    next.input.is_settled = prev.previous_is_settled;
                    next.input.last_read_at_ms = prev.previous_last_read_at_ms;
                }
                let projected = project_stored(&next, now_ms);
                self.track_item(&next);
                self.items.insert(key.clone(), next);
                let rev = self.next_rev();
                self.changes.push_back(ActivityChange::ItemUpserted {
                    item: projected,
                    rev,
                });
            }
        }
        self.push_summary_updated(now_ms);
        expired
    }

    /// Mark an item read at `read_at_ms`. Moves `UnreadDone` items to `Settled` without
    /// clearing active `NeedsYou` or `Running` status.
    pub fn mark_read(
        &mut self,
        key: &ActivityItemKey,
        read_at_ms: u64,
        now_ms: u64,
    ) -> Result<ActivityItem, ActivityError> {
        let mut next = self.get_stored(key)?.clone();
        self.untrack_item(&next);
        let effective_read = next
            .input
            .last_read_at_ms
            .map_or(read_at_ms, |prev| prev.max(read_at_ms))
            .max(next.input.last_activity_at_ms);
        next.input.last_read_at_ms = Some(effective_read);
        if let Some(snooze) = &mut next.snooze {
            snooze.previous_last_read_at_ms = Some(effective_read);
        }
        let projected = project_stored(&next, now_ms);
        self.track_item(&next);
        self.items.insert(key.clone(), next);
        self.push_item_upserted(projected.clone(), now_ms);
        Ok(projected)
    }

    /// Mark an item unread by clearing its read watermark and settled override.
    pub fn mark_unread(
        &mut self,
        key: &ActivityItemKey,
        now_ms: u64,
    ) -> Result<ActivityItem, ActivityError> {
        let mut next = self.get_stored(key)?.clone();
        self.untrack_item(&next);
        next.input.last_read_at_ms = None;
        next.input.is_settled = false;
        if let Some(snooze) = &mut next.snooze {
            snooze.previous_last_read_at_ms = None;
            snooze.previous_is_settled = false;
        }
        let projected = project_stored(&next, now_ms);
        self.track_item(&next);
        self.items.insert(key.clone(), next);
        self.push_item_upserted(projected.clone(), now_ms);
        Ok(projected)
    }

    /// Mark all matching `UnreadDone` items read in one deterministic sweep.
    pub fn mark_all_read(&mut self, filter: &ActivityFilter, read_at_ms: u64, now_ms: u64) -> u32 {
        let keys: Vec<ActivityItemKey> = self
            .items
            .iter()
            .filter_map(|(key, stored)| {
                let item = project_stored(stored, now_ms);
                if matches_filter(&item, filter) && item.bucket == ActivityBucket::UnreadDone {
                    Some(key.clone())
                } else {
                    None
                }
            })
            .collect();

        let mut updated = 0u32;
        for key in keys {
            if let Some(mut next) = self.items.get(&key).cloned() {
                self.untrack_item(&next);
                let effective_read = next
                    .input
                    .last_read_at_ms
                    .map_or(read_at_ms, |prev| prev.max(read_at_ms))
                    .max(next.input.last_activity_at_ms);
                next.input.last_read_at_ms = Some(effective_read);
                let projected = project_stored(&next, now_ms);
                self.track_item(&next);
                self.items.insert(key, next);
                let rev = self.next_rev();
                self.changes.push_back(ActivityChange::ItemUpserted {
                    item: projected,
                    rev,
                });
                updated = updated.saturating_add(1);
            }
        }
        if updated > 0 {
            self.push_summary_updated(now_ms);
        }
        updated
    }

    /// Explicitly settle or unsettle an item (settling clears any active snooze).
    pub fn set_settled(
        &mut self,
        key: &ActivityItemKey,
        settled: bool,
        now_ms: u64,
    ) -> Result<ActivityItem, ActivityError> {
        let mut next = self.get_stored(key)?.clone();
        self.untrack_item(&next);
        next.input.is_settled = settled;
        if settled {
            next.input.snoozed_at_ms = None;
            next.input.snoozed_until_ms = None;
            next.snooze = None;
        }
        let projected = project_stored(&next, now_ms);
        self.track_item(&next);
        self.items.insert(key.clone(), next);
        self.push_item_upserted(projected.clone(), now_ms);
        Ok(projected)
    }

    /// Query projected items matching `filter` in deterministic priority order.
    pub fn list_items(&self, filter: &ActivityFilter, now_ms: u64) -> Vec<ActivityItem> {
        #[cfg(test)]
        self.list_items_calls.fetch_add(1, Ordering::Relaxed);
        let mut items: Vec<ActivityItem> = self
            .items
            .values()
            .map(|stored| project_stored(stored, now_ms))
            .filter(|item| matches_filter(item, filter))
            .collect();
        items.sort_by(|left, right| {
            left.bucket
                .cmp(&right.bucket)
                .then_with(|| right.is_pinned.cmp(&left.is_pinned))
                .then_with(|| right.last_activity_at_ms.cmp(&left.last_activity_at_ms))
                .then_with(|| left.key.item_id.cmp(&right.key.item_id))
                .then_with(|| left.key.environment_id.cmp(&right.key.environment_id))
        });
        items
    }

    /// Compute aggregate & per-tab attention/unread badge counts in O(1 + K) where K is the
    /// number of snoozed items, respecting `owned_agents_only`.
    pub fn summary(&self, owned_agents_only: bool, now_ms: u64) -> ActivitySummary {
        let (mut total, mut by_tab) = if owned_agents_only {
            (
                self.unsnoozed_summary.owned_total,
                self.unsnoozed_summary.owned_by_tab,
            )
        } else {
            (
                self.unsnoozed_summary.all_total,
                self.unsnoozed_summary.all_by_tab,
            )
        };

        for key in &self.snoozed_keys {
            let Some(stored) = self.items.get(key) else {
                continue;
            };
            #[cfg(test)]
            self.summary_items_scanned.fetch_add(1, Ordering::Relaxed);
            if stored.input.is_archived {
                continue;
            }
            if owned_agents_only && !stored.input.owned_by_current_user {
                continue;
            }
            let bucket = project_bucket_stored(stored, now_ms);
            add_bucket_to_badge(&mut total, bucket);
            if let Some(idx) = concrete_tab_index(stored.input.tab) {
                add_bucket_to_badge(&mut by_tab[idx], bucket);
            }
        }

        ActivitySummary {
            needs_you_count: total.needs_you_count,
            running_count: total.running_count,
            unread_done_count: total.unread_done_count,
            snoozed_count: total.snoozed_count,
            total_unread_count: total.total_unread_count,
            by_tab: by_tab.to_vec(),
        }
    }

    /// Drain queued changes within `byte_budget` (`0` uses [`DEFAULT_DRAIN_BATCH_BYTES`]).
    pub fn drain_changes(&mut self, byte_budget: u64) -> ActivityChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget
        };
        let mut out = Vec::new();
        let mut used: u64 = 0;

        while let Some(front) = self.changes.front() {
            let cost = estimate_change_bytes(front);
            if !out.is_empty() && used.saturating_add(cost) > budget {
                break;
            }
            if let Some(change) = self.changes.pop_front() {
                used = used.saturating_add(cost);
                out.push(change);
            }
        }

        ActivityChangeBatch {
            revision: self.revision,
            changes: out,
            has_more: !self.changes.is_empty(),
            approx_bytes: used,
        }
    }

    fn track_item(&mut self, stored: &StoredActivityItem) {
        if stored.input.snoozed_until_ms.is_some() {
            self.snoozed_keys.insert(stored.input.key.clone());
        } else {
            self.unsnoozed_summary.add(stored);
        }
    }

    fn untrack_item(&mut self, stored: &StoredActivityItem) {
        untrack_stored(&mut self.unsnoozed_summary, &mut self.snoozed_keys, stored);
    }

    fn get_stored(&self, key: &ActivityItemKey) -> Result<&StoredActivityItem, ActivityError> {
        self.items.get(key).ok_or_else(|| {
            ActivityError::Contract(CoreContractError::NotFound {
                entity: "activity_item".into(),
                id: format!("{}:{}", key.environment_id, key.item_id),
            })
        })
    }

    fn next_rev(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    fn push_item_upserted(&mut self, item: ActivityItem, now_ms: u64) {
        let rev = self.next_rev();
        self.changes
            .push_back(ActivityChange::ItemUpserted { item, rev });
        self.push_summary_updated(now_ms);
    }

    fn push_summary_updated(&mut self, now_ms: u64) {
        let summary = self.summary(false, now_ms);
        let rev = self.next_rev();
        self.changes
            .push_back(ActivityChange::SummaryUpdated { summary, rev });
    }
}
