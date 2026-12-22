//! Detects a desktop window that is fully covered and stopped reacting to input.
//!
//! The system may stop redrawing a window that other windows cover completely, and input sent to
//! it in the background can then be lost without an error. A write counts as frozen only when the
//! window was fully covered and neither its pixels nor its tree changed. Two such writes in a row
//! latch the window for [SILENT_FREEZE_LATCH], during which the engine refuses more input to it.
//! One foreground recovery is allowed until the window is seen changing again.
//!
//! Pixel hashes and tree rows stay in memory. They are never logged or returned.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use goat2_contracts::ThreadId;
use serde_json::Value;

use super::frames::{Rect, bounds_of};
use super::tree_effect::TreeBaseline;

/// How long a frozen window refuses input.
pub const SILENT_FREEZE_LATCH: Duration = Duration::from_secs(15);
/// Unchanged covered writes in a row that latch the window.
const FROZEN_WRITES: u32 = 2;
/// Windows remembered at once; the one that changed longest ago goes first.
const MAX_WINDOWS: usize = 256;

/// One window as one conversation sees it. It survives a rebind, so binding the window again does
/// not lift the latch.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FreezeKey {
    pub thread: ThreadId,
    pub pid: u64,
    pub window_id: u64,
}

struct State {
    frozen_writes: u32,
    latched_until: Option<Instant>,
    recovery_spent: bool,
    tree: Option<TreeBaseline>,
    touched: Instant,
}

/// What the engine does after a frozen write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrozenWrite {
    /// The first one: go on.
    Counted,
    /// The window is latched. Try the one foreground recovery when true.
    Latched { may_recover: bool },
}

#[derive(Default)]
pub struct SilentFreezeTracker {
    windows: HashMap<FreezeKey, State>,
}

impl SilentFreezeTracker {
    fn state(&mut self, key: &FreezeKey, now: Instant) -> &mut State {
        if !self.windows.contains_key(key)
            && self.windows.len() >= MAX_WINDOWS
            && let Some(oldest) = self
                .windows
                .iter()
                .min_by_key(|(_, state)| state.touched)
                .map(|(key, _)| key.clone())
        {
            self.windows.remove(&oldest);
        }
        let state = self.windows.entry(key.clone()).or_insert(State {
            frozen_writes: 0,
            latched_until: None,
            recovery_spent: false,
            tree: None,
            touched: now,
        });
        state.touched = now;
        state
    }

    /// Whether the window refuses input at now.
    pub fn is_latched(&self, key: &FreezeKey, now: Instant) -> bool {
        self.windows
            .get(key)
            .and_then(|state| state.latched_until)
            .is_some_and(|until| now < until)
    }

    /// Records a covered write that changed neither pixels nor tree.
    pub fn frozen_write(&mut self, key: &FreezeKey, now: Instant) -> FrozenWrite {
        let state = self.state(key, now);
        state.frozen_writes = state.frozen_writes.saturating_add(1);
        if state.frozen_writes < FROZEN_WRITES {
            return FrozenWrite::Counted;
        }
        state.latched_until = Some(now + SILENT_FREEZE_LATCH);
        FrozenWrite::Latched {
            may_recover: !state.recovery_spent,
        }
    }

    /// The one recovery was sent; no other until the window changes.
    pub fn recovery_sent(&mut self, key: &FreezeKey, now: Instant) {
        self.state(key, now).recovery_spent = true;
    }

    /// The window reacted: forget everything about it.
    pub fn changed(&mut self, key: &FreezeKey) {
        self.windows.remove(key);
    }

    /// The window is no longer fully covered. A spent recovery stays spent until it changes.
    pub fn uncovered(&mut self, key: &FreezeKey) {
        if let Some(state) = self.windows.get_mut(key) {
            state.frozen_writes = 0;
            state.latched_until = None;
        }
    }

    /// The tree the last covered write left, to compare the next one with.
    pub fn tree(&self, key: &FreezeKey) -> Option<&TreeBaseline> {
        self.windows.get(key)?.tree.as_ref()
    }

    pub fn set_tree(&mut self, key: &FreezeKey, tree: TreeBaseline, now: Instant) {
        self.state(key, now).tree = Some(tree);
    }

    pub fn forget_thread(&mut self, thread: &ThreadId) {
        self.windows.retain(|key, _| &key.thread != thread);
    }

    pub fn forget_all(&mut self) {
        self.windows.clear();
    }
}

/// The target's bounds and the ordinary windows of other processes in front of it, from an
/// unscoped list_windows reply. None when the target or its place in the stack is unknown, which
/// never counts as covered. The list has no transparency, so only layer 0 windows count: system
/// surfaces such as the Dock sit above it and may span the screen.
pub fn windows_in_front(
    listing: Option<&Value>,
    pid: u64,
    window_id: u64,
    overlay_pid: Option<u64>,
) -> Option<(Rect, Vec<Rect>)> {
    let windows = listing?.get("windows")?.as_array()?;
    let number = |window: &Value, field: &str| window.get(field).and_then(Value::as_i64);
    let id = |window: &Value, field: &str| window.get(field).and_then(Value::as_u64);
    let shown = |window: &Value| {
        window.get("is_on_screen") == Some(&Value::Bool(true))
            && window.get("on_current_space") != Some(&Value::Bool(false))
    };
    let target = windows.iter().find(|window| {
        id(window, "window_id") == Some(window_id) && id(window, "pid") == Some(pid)
    })?;
    if !shown(target) {
        return None;
    }
    let depth = number(target, "z_index")?;
    let bounds = target.get("bounds").and_then(bounds_of)?;
    let front = windows
        .iter()
        .filter(|window| {
            shown(window)
                && number(window, "layer") == Some(0)
                && number(window, "z_index").is_some_and(|z| z > depth)
                && id(window, "pid").is_some_and(|p| p != pid && Some(p) != overlay_pid)
        })
        .filter_map(|window| window.get("bounds").and_then(bounds_of))
        .collect();
    Some((bounds, front))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key() -> FreezeKey {
        FreezeKey {
            thread: ThreadId("t".into()),
            pid: 42,
            window_id: 7,
        }
    }

    #[test]
    fn two_frozen_writes_latch_for_fifteen_seconds() {
        let (mut tracker, start) = (SilentFreezeTracker::default(), Instant::now());
        assert_eq!(tracker.frozen_write(&key(), start), FrozenWrite::Counted);
        assert!(!tracker.is_latched(&key(), start));
        assert_eq!(
            tracker.frozen_write(&key(), start),
            FrozenWrite::Latched { may_recover: true }
        );
        assert!(tracker.is_latched(&key(), start + Duration::from_millis(14_999)));
        assert!(!tracker.is_latched(&key(), start + SILENT_FREEZE_LATCH));
    }

    #[test]
    fn recovery_is_spent_until_the_window_changes() {
        let (mut tracker, start) = (SilentFreezeTracker::default(), Instant::now());
        tracker.frozen_write(&key(), start);
        tracker.frozen_write(&key(), start);
        tracker.recovery_sent(&key(), start);
        let later = start + SILENT_FREEZE_LATCH;
        assert_eq!(
            tracker.frozen_write(&key(), later),
            FrozenWrite::Latched { may_recover: false }
        );
        tracker.uncovered(&key());
        assert!(!tracker.is_latched(&key(), later));
        tracker.frozen_write(&key(), later);
        assert_eq!(
            tracker.frozen_write(&key(), later),
            FrozenWrite::Latched { may_recover: false }
        );
        tracker.changed(&key());
        tracker.frozen_write(&key(), later);
        assert_eq!(
            tracker.frozen_write(&key(), later),
            FrozenWrite::Latched { may_recover: true }
        );
    }

    #[test]
    fn only_known_ordinary_windows_of_other_processes_are_in_front() {
        let window = |id: u64, pid: u64, z: Value, layer: i64, on_screen: bool| {
            json!({"window_id": id, "pid": pid, "z_index": z, "layer": layer, "is_on_screen": on_screen,
                "bounds": {"x": 0, "y": 0, "width": 10, "height": 10}})
        };
        let list = json!({"windows": [
            window(7, 42, json!(5), 0, true),
            window(1, 9, json!(6), 0, true),
            window(2, 9, json!(4), 0, true),
            window(3, 9, json!(8), 20, true),
            window(4, 9, json!(8), 0, false),
            window(5, 9, Value::Null, 0, true),
            window(6, 42, json!(9), 0, true),
            window(8, 77, json!(9), 0, true),
        ]});
        let (_, front) = windows_in_front(Some(&list), 42, 7, Some(77)).unwrap();
        assert_eq!(front.len(), 1);
        let unknown = json!({"windows": [window(7, 42, Value::Null, 0, true)]});
        assert!(windows_in_front(Some(&unknown), 42, 7, None).is_none());
        assert!(windows_in_front(Some(&list), 42, 99, None).is_none());
    }
}
