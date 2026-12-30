//! The facts of the running turn that the fold itself does not keep, read from cards, log lines and
//! live frames as they arrive.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use super::compaction::{CompactionPhase, CompactionState, compaction_state, is_compact_command};
use super::provider_wait::ProviderWaitSignal;
use super::resend_fold_types::{ProjectedQueuedInput, json_str_trimmed, json_u64};
use super::turn_state::{
    FollowUpModeInput, LocalTurnInput, RunStopInput, RunStopSignal, SteerInput, TurnControlState,
    provider_starting_label, resolve_follow_up_mode, resolve_run_stop, steer_block_reason,
};

/// Item ids kept per turn. Past it the oldest facts are dropped with the whole set.
const MAX_TRACKED_ITEMS: usize = 4_096;

#[derive(Debug, Clone)]
struct RunningItem {
    run_id: Option<String>,
    kind: String,
}

/// The fold's state that the turn controls need.
pub(crate) struct FoldFacts<'a> {
    pub(crate) active_run_id: Option<&'a str>,
    pub(crate) reached_engine: bool,
    pub(crate) fenced: bool,
    pub(crate) visible_queued_inputs: &'a [ProjectedQueuedInput],
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TurnSignals {
    run_stop: Option<RunStopSignal>,
    provider_wait: Option<ProviderWaitSignal>,
    host_can_promote: Option<bool>,
    follow_up_mode: Option<String>,
    driver: Option<String>,
    running_items: HashMap<String, RunningItem>,
    finished_items: HashSet<String>,
    /// Compaction item of the newest run, with that run's id.
    compaction: Option<(Option<String>, CompactionState)>,
    /// The run that a /compact command started.
    compact_run_id: Option<String>,
    /// The run whose start was read from the log. A card alone does not say how far its run is.
    started_run_id: Option<String>,
    /// The turn of started_run_id showed something, so its provider is up.
    turn_seen: bool,
}

fn is_plain_compact(text: &str, extras: usize, driver: Option<&str>) -> bool {
    extras == 0 && is_compact_command(text, driver)
}

impl TurnSignals {
    /// Reads a card. The store strips the live fields from a persisted card, so there only a
    /// present field counts. On a full served card an absent field means none.
    pub(crate) fn apply_card(&mut self, card: &Map<String, Value>, persisted: bool, full: bool) {
        let present = |key: &str| card.get(key).is_some_and(|value| !value.is_null());
        let applies = |key: &str| present(key) || (!persisted && (full || card.contains_key(key)));
        let object = |key: &str| card.get(key).and_then(Value::as_object);
        if applies("runStop") {
            self.run_stop = object("runStop").and_then(RunStopSignal::parse);
        }
        if applies("providerWait") {
            self.provider_wait = object("providerWait").and_then(ProviderWaitSignal::parse);
        }
        if applies("canPromoteToSteer") {
            self.host_can_promote = card.get("canPromoteToSteer").and_then(Value::as_bool);
        }
        self.read_follow_up_mode(card);
        // A full card always names the engine session, or null when the thread has none.
        if card.contains_key("engineRef") {
            self.driver = object("engineRef").and_then(|engine| json_str_trimmed(engine, "driver"));
        }
    }

    fn read_follow_up_mode(&mut self, source: &Map<String, Value>) {
        if let Some(mode) = json_str_trimmed(source, "followUpMode") {
            self.follow_up_mode = Some(mode);
        }
    }

    /// Reads a fold that replaced the projector's state.
    pub(crate) fn apply_fold(
        &mut self,
        active_run_id: Option<&str>,
        reached_engine: bool,
        active_input_ids: &[String],
        queued_inputs: &[ProjectedQueuedInput],
    ) {
        let Some(run_id) = active_run_id else {
            self.end_run();
            return;
        };
        if self.started_run_id.as_deref() != Some(run_id) {
            self.begin_run(run_id, active_input_ids, queued_inputs);
        }
        // The fold does not list what the turn showed. An engine that took the run may have shown
        // something already, and a missing label is better than a wrong one.
        self.turn_seen |= reached_engine;
    }

    /// Reads one log line or live frame. The fold applies the same event afterwards, so
    /// active_run_id and queued_inputs are the state before it.
    pub(crate) fn observe(
        &mut self,
        tag: &str,
        event: &Map<String, Value>,
        active_run_id: Option<&str>,
        queued_inputs: &[ProjectedQueuedInput],
    ) {
        match tag {
            "thread.created" | "thread_created" | "thread.changed" | "thread_changed" => {
                self.read_follow_up_mode(event);
            }
            "run.started" | "run_started" => {
                if let Some(run_id) = json_str_trimmed(event, "runId") {
                    let inputs = super::resend_fold_types::parse_string_list(event.get("inputIds"));
                    self.begin_run(&run_id, &inputs, queued_inputs);
                }
            }
            "run.finished" | "run_finished" => {
                let run_id = json_str_trimmed(event, "runId");
                if let Some(run_id) = run_id.as_deref()
                    && self
                        .provider_wait
                        .as_ref()
                        .is_some_and(|wait| wait.run_id == run_id && !wait.outlives_its_run())
                {
                    self.provider_wait = None;
                }
                if run_id.is_some() && run_id.as_deref() == active_run_id {
                    self.end_run();
                }
            }
            "text_append" | "text.append" => self.turn_seen |= self.started_run_id.is_some(),
            "item.started" | "item_started" => self.item(event, false),
            "item.completed" | "item_completed" => self.item(event, true),
            "provider.switched" | "provider_switched" => self.driver = None,
            // The host replays the thread and then sends every running item again.
            "thread_reset" => {
                // The replayed checkpoint may no longer hold the text of a /compact it delivered.
                let compact_run_id = self.compact_run_id.take();
                self.end_run();
                self.compact_run_id = compact_run_id;
            }
            "session.cleared" | "session_cleared" => {
                self.end_run();
                self.compaction = None;
                self.provider_wait = None;
            }
            _ => {}
        }
    }

    fn begin_run(
        &mut self,
        run_id: &str,
        input_ids: &[String],
        queued_inputs: &[ProjectedQueuedInput],
    ) {
        let belongs = |owner: &Option<String>| owner.as_deref() == Some(run_id);
        // Live frames can arrive before the line that starts their run.
        self.running_items.retain(|_, item| belongs(&item.run_id));
        self.finished_items.clear();
        self.compaction = self.compaction.take().filter(|(owner, _)| belongs(owner));
        self.provider_wait = self
            .provider_wait
            .take()
            .filter(|wait| wait.run_id == run_id);
        self.turn_seen = !self.running_items.is_empty();
        self.started_run_id = Some(run_id.to_owned());
        let compacts = queued_inputs.iter().any(|input| {
            let extras = input
                .attachments_count
                .saturating_add(input.context_records_count);
            input_ids.contains(&input.input_id)
                && is_plain_compact(
                    &input.text,
                    usize::try_from(extras).unwrap_or(usize::MAX),
                    self.driver.as_deref(),
                )
        });
        if compacts {
            self.compact_run_id = Some(run_id.to_owned());
        } else if self.compact_run_id.as_deref() != Some(run_id) {
            self.compact_run_id = None;
        }
    }

    fn end_run(&mut self) {
        self.running_items.clear();
        self.finished_items.clear();
        self.compact_run_id = None;
        self.started_run_id = None;
        self.turn_seen = false;
        self.compaction = self
            .compaction
            .take()
            .filter(|(_, state)| state.phase != CompactionPhase::Compacting);
    }

    fn item(&mut self, event: &Map<String, Value>, completed: bool) {
        let Some(item) = event.get("item").and_then(Value::as_object) else {
            return;
        };
        let Some(id) = json_str_trimmed(item, "id") else {
            return;
        };
        let kind = json_str_trimmed(item, "type").unwrap_or_default();
        let run_id = json_str_trimmed(event, "runId").or_else(|| json_str_trimmed(item, "runId"));
        let of_started_run = run_id.is_none() || run_id == self.started_run_id;
        if completed {
            self.running_items.remove(&id);
            if self.finished_items.len() >= MAX_TRACKED_ITEMS {
                self.finished_items.clear();
            }
            self.finished_items.insert(id);
        } else if self.finished_items.contains(&id) {
            return;
        } else if self.running_items.len() < MAX_TRACKED_ITEMS
            || self.running_items.contains_key(&id)
        {
            self.running_items.insert(
                id,
                RunningItem {
                    run_id: run_id.clone(),
                    kind: kind.clone(),
                },
            );
        }
        if kind == "user_message" {
            let extras = item
                .get("attachments")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let text = item.get("text").and_then(Value::as_str).unwrap_or_default();
            let steered = json_str_trimmed(item, "inputIntent").is_some_and(|intent| {
                matches!(intent.as_str(), "steer" | "promoted_queued_to_steer")
            });
            if of_started_run && !steered && is_plain_compact(text, extras, self.driver.as_deref())
            {
                self.compact_run_id.clone_from(&self.started_run_id);
            }
            return;
        }
        self.turn_seen |= of_started_run && self.started_run_id.is_some();
        // A late line of an older run does not replace the newest run's compaction.
        let ended = self.compaction.as_ref().is_some_and(|(owner, state)| {
            *owner == run_id && state.phase != CompactionPhase::Compacting
        });
        let late = !completed && ended && self.started_run_id.is_none();
        if kind == "compaction" && !late && (of_started_run || self.started_run_id.is_none()) {
            let status = json_str_trimmed(item, "status");
            let fallback = if completed { "completed" } else { "running" };
            let state = compaction_state(
                status.as_deref().unwrap_or(fallback),
                json_u64(item.get("beforeTokenCount")),
                json_u64(item.get("afterTokenCount")),
            );
            self.compaction = Some((run_id, state));
        }
    }

    /// A tool or other item of the run is running. Provider retry rows do not count.
    fn item_running(&self, active_run_id: Option<&str>) -> bool {
        self.running_items.values().any(|item| {
            (item.run_id.is_none() || item.run_id.as_deref() == active_run_id)
                && !matches!(item.kind.as_str(), "error" | "user_message")
        })
    }

    pub(crate) fn state(&self, fold: &FoldFacts<'_>, local: &LocalTurnInput) -> TurnControlState {
        let active = fold.active_run_id;
        let driver = self.driver.clone().or_else(|| local.driver.clone());
        let run_stop = resolve_run_stop(&RunStopInput {
            host_stop: self.run_stop.clone(),
            local_stop: local.local_stop.clone(),
            active_run_id: active.map(str::to_owned),
            thread_busy: local.thread_busy,
            fenced: fold.fenced,
            has_pending_background_work: local.has_pending_background_work,
            can_force_stop: local.can_force_stop,
            driver: driver.clone(),
            is_cloud_task: local.is_cloud_task,
            session_owns_process: local.session_owns_process,
            now_ms: local.now_ms,
        });

        let live = !fold.fenced && active.is_some();
        // A running compaction counts only inside the active run.
        let compaction = self
            .compaction
            .as_ref()
            .filter(|(owner, state)| {
                state.phase != CompactionPhase::Compacting
                    || (live && (owner.is_none() || owner.as_deref() == active))
            })
            .map(|(_, state)| state);
        let compaction_running =
            compaction.is_some_and(|state| state.phase == CompactionPhase::Compacting);
        let command_waits_for_its_item =
            live && self.compact_run_id.as_deref() == active && compaction.is_none();
        let command_compacts = live
            && self.compact_run_id.as_deref() == active
            && (compaction.is_none() || compaction_running);

        let starting = live
            && self.started_run_id.as_deref() == active
            && !fold.reached_engine
            && !self.turn_seen;
        let block = steer_block_reason(&SteerInput {
            run_active: active.is_some(),
            fenced: fold.fenced,
            run_starting: starting && self.host_can_promote != Some(true),
            stop_requested: run_stop.is_some(),
            compact_command_active: command_compacts || local.local_compact_pending,
            compaction_running,
            steers_during_compaction: local.steers_during_compaction,
            host_can_promote: self.host_can_promote,
            supports_steering: local.supports_steering,
        });
        let promotable_input_ids = fold
            .visible_queued_inputs
            .iter()
            .filter(|input| block.is_none() && !input.has_model_override)
            .map(|input| input.input_id.clone())
            .collect();
        let follow_up = resolve_follow_up_mode(&FollowUpModeInput {
            card_follow_up_mode: self.follow_up_mode.clone(),
            follow_up_behavior: local.follow_up_behavior,
            running: active.is_some() && !fold.fenced,
            alternate_modifier: local.alternate_modifier,
            steer_blocked: block.is_some(),
            redirects_approval: local.redirects_approval,
        });

        let shows_starting = live && self.started_run_id.as_deref() == active && !self.turn_seen;
        TurnControlState {
            run_stop,
            can_promote_to_steer: block.is_none(),
            steer_block_reason: block,
            promotable_input_ids,
            follow_up,
            provider_wait: self
                .provider_wait
                .as_ref()
                .filter(|_| !fold.fenced)
                .and_then(|wait| {
                    wait.present(self.item_running(active), local.last_activity_at_ms)
                }),
            compaction: if command_waits_for_its_item {
                Some(compaction_state("running", None, None))
            } else {
                compaction.cloned()
            },
            provider_starting_label: shows_starting.then(|| {
                provider_starting_label(driver.as_deref(), local.provider_display_name.as_deref())
            }),
        }
    }
}
