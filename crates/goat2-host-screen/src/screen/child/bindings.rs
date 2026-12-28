//! The per-cell call budget and the target-ref bindings (apps, phones, tabs) minted during a turn.

use super::*;

/// Maximum screen calls admitted per screen cell while keeping atomic batch caps (16) and cell
/// wall-clock deadlines intact so multi-step browser E2E flows complete in one cell.
pub(super) const SCREEN_CALLS_PER_CELL_MAX: u32 = 64;

pub(super) struct CallBudget {
    pub(super) used: u32,
    pub(super) max: u32,
}

impl Default for CallBudget {
    fn default() -> Self {
        Self::new(SCREEN_CALLS_PER_CELL_MAX)
    }
}

impl CallBudget {
    pub(super) fn new(max: u32) -> Self {
        Self { used: 0, max }
    }

    pub(super) fn admit(&mut self) -> bool {
        if self.used >= self.max {
            return false;
        }
        self.used += 1;
        true
    }

    /// Charges `n` additional call slots atomically (e.g. extra steps in a `phone_batch`),
    /// returning `false` without mutating `used` if the cell's call budget would be exceeded.
    pub(super) fn admit_n(&mut self, n: u32) -> bool {
        if self.used.saturating_add(n) > self.max {
            return false;
        }
        self.used += n;
        true
    }
}

#[derive(Default)]
pub(in crate::screen) struct Bindings {
    pub(in crate::screen) turn: String,
    pub(super) refs: std::collections::HashMap<String, StoredRef>,
    /// Phone targetRefs minted this turn ([crate::screen::phone_port]).
    pub(super) phones: std::collections::HashMap<String, StoredPhoneRef>,
    /// Tab targetRefs minted this turn ([crate::screen::tabs]).
    pub(in crate::screen) tabs: std::collections::HashMap<String, crate::screen::tabs::StoredTab>,
    /// Real tabs with an unanswered mutation. Rebinding the same tab cannot authorize a retry.
    pub(in crate::screen) unverified_actions: std::collections::HashSet<String>,
    /// Scale of the newest capture of each real tab, shared by every binding of it.
    pub(in crate::screen) tab_scales:
        std::collections::HashMap<String, crate::screen::tabs::TabScale>,
    /// Hash of each capture of the current cell, by imageRef, and of every picture the agent got.
    pub(super) shot_hashes: std::collections::HashMap<String, String>,
    pub(super) shown_shots: std::collections::HashSet<String>,
    /// The newest picture each window or phone gave a cell this turn, by [super::shot_dedupe] source,
    /// and the pictures finished cells attached. Together they say what skipUnchanged may refer to.
    pub(super) last_shots: std::collections::HashMap<String, String>,
    pub(super) attached_shots: std::collections::HashSet<String>,
    /// Whole text of the current cell's page reads that did not fit, by observation id.
    pub(in crate::screen) long_reads: Vec<(String, String)>,
    /// Maps minted tab targetRef id -> desktop tabId for `ScreenTargetLabel.tab_id` attribution.
    pub(super) tab_ids: std::collections::HashMap<String, String>,
    /// Cursor targets touched in the active turn for cell settlement and run cancellation cleanup.
    pub(in crate::screen) cursor_targets: Vec<crate::cursor::ScreenTargetRef>,
    /// Per-turn non-secure phone element geometry and viewport cache for live phone cursor mirroring.
    pub(in crate::screen) phone_cursor_cache: crate::screen::phone_cursor::PhoneCursorCache,
    /// Tabs the current cell emulated (latest ref per tab), and whether that can change how the
    /// page is laid out; reset when the cell ends.
    pub(in crate::screen) emulated_tabs: Vec<(goat2_contracts::screen_relay::ScreenTabRef, bool)>,
    /// Failed script resets must be retried before the next cell can use the tab.
    pub(in crate::screen) script_overrides: std::collections::HashSet<String>,
    /// Tabs the current cell routed (latest ref per tab); every route is cleared when the cell ends.
    pub(in crate::screen) routed_tabs: Vec<goat2_contracts::screen_relay::ScreenTabRef>,
}

/// A host-minted phone targetRef. Kept separate from app and tab bindings so all three surfaces
/// coexist cleanly inside one cell without target-id collisions.
pub(super) struct StoredPhoneRef {
    pub(super) minted: Value,
    pub(super) binding: crate::screen::phone_port::PhoneBinding,
    pub(super) highest_generation: u64,
    pub(super) display_label: Option<String>,
}

/// A host-minted app targetRef. The host is the only validator: a cell ref is accepted when
/// every field except generation equals the minted ref and its generation lies between the
/// minted one and the highest generation an engine reply carried for this id (owner ruling;
/// whether an older generation is still valid is the engine's call).
pub(super) struct StoredRef {
    pub(super) minted: Value,
    pub(super) binding: crate::screen::app_port::AppBinding,
    pub(super) min_generation: u64,
    pub(super) highest_generation: u64,
}

pub(super) fn generation(reference: &Value) -> Option<u64> {
    reference.get("generation")?.as_u64()
}

pub(super) fn without_generation(reference: &Value) -> Option<serde_json::Map<String, Value>> {
    let mut object = reference.as_object()?.clone();
    object.remove("generation");
    Some(object)
}

impl Bindings {
    pub(in crate::screen) fn record_cursor_target(
        &mut self,
        target: crate::cursor::ScreenTargetRef,
    ) {
        if let Some(existing) = self.cursor_targets.iter_mut().find(|entry| {
            entry.thread_id == target.thread_id
                && entry.environment_id == target.environment_id
                && entry.run_id == target.run_id
                && entry.turn_id == target.turn_id
                && entry.id == target.id
                && entry.kind == target.kind
        }) {
            if target.generation > existing.generation {
                existing.generation = target.generation;
            }
            return;
        }
        self.cursor_targets.push(target);
    }

    pub(super) fn mint(
        &mut self,
        id: String,
        minted: Value,
        binding: crate::screen::app_port::AppBinding,
    ) {
        let min_generation = generation(&minted).unwrap_or(1);
        let highest_generation = min_generation;
        self.refs.insert(
            id,
            StoredRef {
                minted,
                binding,
                min_generation,
                highest_generation,
            },
        );
    }

    pub(super) fn resolve(
        &self,
        turn: &str,
        target: Option<&Value>,
        argument: Option<&Value>,
    ) -> Option<crate::screen::app_port::AppBinding> {
        let reference = target?;
        if self.turn != turn || argument != Some(reference) {
            return None;
        }
        let id = reference.get("id")?.as_str()?;
        let stored = self.refs.get(id)?;
        let wanted = generation(reference)?;
        (without_generation(reference)? == without_generation(&stored.minted)?
            && (stored.min_generation..=stored.highest_generation).contains(&wanted))
        .then_some(stored.binding)
    }

    /// Record a higher generation an engine reply carried for the ref the host accepted for
    /// that same call (v1 bumps it when observe follows a sheet). Only that ref can be raised:
    /// a reply to a call on target A never raises target B, and a targetless call raises
    /// nothing. Looks at a targetRef at the top level of the reply value and under
    /// value.observation.
    pub(super) fn learn(&mut self, accepted: Option<&Value>, value: &Value) {
        let Some(accepted_id) = accepted
            .and_then(|reference| reference.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        for reference in [
            value.get("targetRef"),
            value.get("observation").and_then(|o| o.get("targetRef")),
        ]
        .into_iter()
        .flatten()
        {
            let (Some(id), Some(seen), Some(shape)) = (
                reference.get("id").and_then(Value::as_str),
                generation(reference),
                without_generation(reference),
            ) else {
                continue;
            };
            if id != accepted_id {
                continue;
            }
            if let Some(stored) = self.refs.get_mut(id)
                && without_generation(&stored.minted).as_ref() == Some(&shape)
                && seen > stored.highest_generation
            {
                stored.highest_generation = seen;
                if let Some(to_window_id) = value
                    .get("windowReplaced")
                    .and_then(|r| r.get("toWindowId"))
                    .and_then(Value::as_u64)
                    .filter(|w| *w > 0)
                    && stored.binding.window_id != to_window_id
                {
                    stored.binding.window_id = to_window_id;
                    stored.min_generation = seen;
                }
            }
        }
    }

    pub(super) fn mint_phone(
        &mut self,
        id: String,
        minted: Value,
        binding: crate::screen::phone_port::PhoneBinding,
        display_label: Option<String>,
    ) {
        let highest_generation = generation(&minted).unwrap_or(1);
        self.phones.insert(
            id,
            StoredPhoneRef {
                minted,
                binding,
                highest_generation,
                display_label,
            },
        );
    }

    pub(super) fn phone_display_label(&self, accepted: Option<&Value>) -> Option<String> {
        let accepted_id = accepted
            .and_then(|reference| reference.get("id"))
            .and_then(Value::as_str)?;
        self.phones.get(accepted_id)?.display_label.clone()
    }

    pub(super) fn resolve_phone(
        &self,
        turn: &str,
        target: Option<&Value>,
        argument: Option<&Value>,
    ) -> Option<crate::screen::phone_port::PhoneBinding> {
        let reference = target?;
        if self.turn != turn || argument != Some(reference) {
            return None;
        }
        let id = reference.get("id")?.as_str()?;
        let stored = self.phones.get(id)?;
        let wanted = generation(reference)?;
        let minted = generation(&stored.minted)?;
        (without_generation(reference)? == without_generation(&stored.minted)?
            && (minted..=stored.highest_generation).contains(&wanted))
        .then(|| stored.binding.clone())
    }

    pub(super) fn update_phone_epoch(
        &mut self,
        accepted: Option<&Value>,
        control_epoch: Option<u64>,
    ) {
        let Some(accepted_id) = accepted
            .and_then(|reference| reference.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        if let Some(stored) = self.phones.get_mut(accepted_id) {
            stored.binding.control_epoch = control_epoch;
        }
    }

    pub(super) fn clear_phone_epochs_for_device(&mut self, device_id: &str) {
        for stored in self.phones.values_mut() {
            if stored.binding.device_id == device_id {
                stored.binding.control_epoch = None;
            }
        }
    }

    pub(super) fn clear_all_phone_epochs(&mut self) {
        for stored in self.phones.values_mut() {
            stored.binding.control_epoch = None;
        }
    }

    pub(super) fn learn_phone(&mut self, accepted: Option<&Value>, value: &Value) {
        let Some(accepted_id) = accepted
            .and_then(|reference| reference.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        let Some(reference) = value.get("targetRef") else {
            return;
        };
        let (Some(id), Some(seen), Some(shape)) = (
            reference.get("id").and_then(Value::as_str),
            generation(reference),
            without_generation(reference),
        ) else {
            return;
        };
        if id != accepted_id {
            return;
        }
        if let Some(stored) = self.phones.get_mut(id)
            && without_generation(&stored.minted).as_ref() == Some(&shape)
            && seen > stored.highest_generation
        {
            stored.highest_generation = seen;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::app_port::AppBinding;

    #[test]
    fn cua_n1_window_replaced_advances_min_generation_and_rejects_stale_refs() {
        let minted = json!({
            "kind": "app",
            "environmentId": "t",
            "runId": "r",
            "turnId": "one",
            "id": "win-rep",
            "generation": 1
        });
        let at = |g: u64| {
            let mut r = minted.clone();
            r["generation"] = json!(g);
            r
        };
        let mut table = Bindings {
            turn: "one".into(),
            ..Bindings::default()
        };
        table.mint(
            "win-rep".into(),
            minted.clone(),
            AppBinding {
                pid: 42,
                window_id: 7,
            },
        );
        assert_eq!(
            table.resolve("one", Some(&at(1)), Some(&at(1))),
            Some(AppBinding {
                pid: 42,
                window_id: 7,
            })
        );
        // Window replacement raises generation to 2 and rebinds window_id 7 -> 99.
        table.learn(
            Some(&at(1)),
            &json!({
                "targetRef": at(2),
                "windowReplaced": {"fromWindowId": 7, "toWindowId": 99, "title": "Untitled"}
            }),
        );
        // Stale generation 1 MUST be rejected so a concurrent/queued mutation never targets window 99.
        assert_eq!(
            table.resolve("one", Some(&at(1)), Some(&at(1))),
            None,
            "stale generation before windowReplaced must be rejected"
        );
        assert_eq!(
            table.resolve("one", Some(&at(2)), Some(&at(2))),
            Some(AppBinding {
                pid: 42,
                window_id: 99,
            })
        );
    }
}
