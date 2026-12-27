//! Turn settlement, steer reports, detached children and wake offers (the synchronous helpers of
//! `apps/engine-helper/src/engines/opencode2/session.ts`). Every function here runs inside one
//! locked section, as the TS ran them between `await`s.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::TurnItemStatus;
use goat2_engine_api::{SteerStatus, TurnOutcome};
use serde_json::{Map, Value, json};

use super::Inner;
use super::state::{
    ChildStatus, Detached, NoticeSearch, State, SteerOutcome, Turn, WaitingReport, event_session,
    field, kind, shell_notice,
};
use crate::common::items::{ItemBase, item};
use crate::v2::events::FinishOutcome;
use crate::v2::timing::{Signal, bounded};

/// The most child reports that may wait at once (`session.ts:447`).
const MAX_WAITING_REPORTS: usize = 128;
/// Messages per page of a search for a lost shell notice.
const NOTICE_PAGE: u32 = 100;

impl ChildStatus {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }
    pub(super) fn item_status(self) -> TurnItemStatus {
        match self {
            Self::Idle => TurnItemStatus::Idle,
            Self::Completed => TurnItemStatus::Completed,
            Self::Failed => TurnItemStatus::Failed,
            Self::Interrupted => TurnItemStatus::Interrupted,
        }
    }
}

/// An item base for the session's own items.
pub(super) fn base<'a>(
    id: &'a str,
    native_id: &'a str,
    turn_id: &'a str,
    now: &'a str,
) -> ItemBase<'a> {
    ItemBase {
        id,
        turn_id,
        driver: "opencode",
        native_id: Some(native_id),
        strength: None,
        parent_item_id: None,
        status: None,
        title: None,
        started_at: None,
        completed_at: None,
        now,
    }
}

fn is_failed(outcome: &TurnOutcome) -> bool {
    matches!(outcome, TurnOutcome::Failed { .. })
}

/// `turn.held` takes `outcome` unless it already holds a failure and `outcome` is none.
fn hold(turn: &mut Turn, outcome: TurnOutcome) {
    if !turn.held.as_ref().is_some_and(is_failed) || is_failed(&outcome) {
        turn.held = Some(outcome);
    }
}

impl Inner {
    /// `session.ts:378-383` `emitSteer`.
    pub(super) fn emit_steer(&self, turn: &mut Turn, id: &str) {
        let ready = turn
            .steer(id)
            .is_some_and(|steer| steer.accepted && steer.ready && steer.outcome.is_some());
        if !ready {
            return;
        }
        let Some(steer) = turn.remove_steer(id) else {
            return;
        };
        turn.settled.insert(id.to_owned());
        if !steer.reported {
            let status = match steer.outcome {
                Some(SteerOutcome::Completed) => SteerStatus::Completed,
                _ => SteerStatus::Cancelled {
                    reason: "OpenCode turn ended before steering was read".into(),
                },
            };
            self.sink.steer_updated(&turn.id, steer.input_ids, status);
        }
    }

    /// `session.ts:392-398` `reportDelivery`: a delivered steer is in OpenCode's history, so it is
    /// reported read the moment the stream shows it, before the event waits behind recovery,
    /// admission draining or earlier routing.
    pub(super) fn report_delivery(&self, event: &Value) {
        if kind(event) != "session.inbox.delivered"
            || event_session(event).as_deref() != Some(&self.engine_ref)
        {
            return;
        }
        let mut st = self.st();
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        let turn_id = turn.id.clone();
        let Some(steer) = field(event, "inboxID").and_then(|inbox| turn.steer_mut(inbox)) else {
            return;
        };
        if !steer.accepted || !steer.ready || steer.outcome.is_some() || steer.reported {
            return;
        }
        steer.reported = true;
        self.sink
            .steer_updated(&turn_id, steer.input_ids.clone(), SteerStatus::Completed);
    }

    /// `session.ts:399-421` `finish`.
    pub(super) fn finish(self: &Arc<Self>, st: &mut State, turn_id: &str, outcome: TurnOutcome) {
        if !st.is_active(turn_id) {
            return;
        }
        let Some(mut turn) = st.active.take() else {
            return;
        };
        if !turn.admitted || (st.recovering && !st.closed) || turn.stopping {
            if turn.admitted {
                hold(&mut turn, outcome);
            } else {
                turn.held = Some(outcome);
            }
            st.active = Some(turn);
            return;
        }
        let background: HashSet<&str> = turn
            .tools
            .iter()
            .filter(|(_, tool)| tool.background)
            .filter_map(|(_, tool)| tool.child_id.as_deref())
            .collect();
        let strays = !st.closed
            && st.running_children.iter().any(|id| {
                !st.detached
                    .iter()
                    .any(|(_, child)| child.child_id == *id && child.turn_id != turn.id)
                    && (outcome != TurnOutcome::Done || !background.contains(id.as_str()))
            });
        if strays {
            st.active = Some(turn);
            self.broken(
                st,
                "OpenCode 2 background subagent work cannot continue outside a GOAT turn",
            );
            return;
        }
        if outcome != TurnOutcome::Done {
            let unaccepted: Vec<String> = turn
                .steers
                .iter()
                .filter(|(_, s)| !s.accepted)
                .map(|(id, _)| id.clone())
                .collect();
            for id in unaccepted {
                if let Some(steer) = turn.remove_steer(&id) {
                    if steer.sent && steer.outcome.is_none() {
                        st.add_stranded(&id);
                    }
                    steer.invalidated.abort();
                }
            }
        }
        if turn.steers.iter().any(|(_, steer)| !steer.ready) {
            turn.held = Some(outcome);
            st.active = Some(turn);
            return;
        }
        // An accepted steer still unread sits in OpenCode's inbox; it is reported cancelled (the
        // host requeues it), so it is taken back before the next prompt (v1 v2/adapter.ts:1201,3679-3680).
        let ids: Vec<String> = turn.steers.iter().map(|(id, _)| id.clone()).collect();
        for id in ids {
            if let Some(steer) = turn.steer_mut(&id)
                && steer.outcome.is_none()
            {
                steer.outcome = Some(SteerOutcome::Cancelled);
                st.add_stranded(&id);
            }
            self.emit_steer(&mut turn, &id);
        }
        if is_failed(&outcome) {
            let mine: Vec<String> = st
                .detached
                .iter()
                .filter(|(_, c)| c.turn_id == turn.id)
                .map(|(id, _)| id.clone())
                .collect();
            for id in mine {
                self.finish_detached(st, &id, ChildStatus::Failed, None);
            }
        }
        let open: Vec<String> = st
            .requests
            .iter()
            .filter(|r| !st.session_requests.contains(&r.key))
            .map(|r| r.key.clone())
            .collect();
        for key in open {
            st.remove_request(&key);
            self.sink.request_closed(&key);
        }
        let model = st.model(&st.settings.model_selection.model);
        let limit = model
            .and_then(|m| m.get("limit"))
            .and_then(|limit| {
                limit
                    .get("input")
                    .filter(|v| !v.is_null())
                    .or_else(|| limit.get("context"))
            })
            .and_then(Value::as_f64);
        if outcome == TurnOutcome::Done {
            let tools: Vec<(String, super::state::Tool)> = turn
                .tools
                .iter()
                .filter(|(_, t)| t.background && t.child_id.is_some())
                .cloned()
                .collect();
            for (id, tool) in tools {
                let child = Detached {
                    child_id: tool.child_id.clone().unwrap_or_default(),
                    turn_id: turn.id.clone(),
                    id: id.clone(),
                    texts: tool.texts.clone().unwrap_or_default(),
                    tool,
                    ambiguous: false,
                };
                set_detached(st, id, child);
            }
        }
        let (outcome, failed_step) = turn
            .projection
            .settle_step_end(outcome, !turn.completed_tools.is_empty());
        let finish_outcome = match &outcome {
            TurnOutcome::Done => FinishOutcome::Done,
            TurnOutcome::Failed { .. } => FinishOutcome::Failed,
            TurnOutcome::Interrupted => FinishOutcome::Interrupted,
        };
        if turn.projection.finish(limit, finish_outcome).is_err() {
            self.sink.log(
                crate::seam::LogLevel::Warn,
                "OpenCode 2 turn output could not be completed",
            );
        }
        if let Some(failure) = failed_step
            && let TurnOutcome::Failed { reason } = &outcome
        {
            let id = format!("{}:failure:step", turn.id);
            let item = failure.item(&base(&id, &id, &turn.id, &self.now()), reason);
            self.sink
                .item_completed(&turn.id, item, Some((turn.id.clone(), id.clone())));
        }
        self.sink.turn_finished(&turn.id, outcome);
        turn.finished.abort();
        if let Some(settlement) = turn.settlement.take() {
            settlement.abort();
        }
        if let Some(reason) = st.fatal_reason.take() {
            self.sink.exited(&reason);
        }
    }

    /// `session.ts:422-425` `settleIfReady`.
    pub(super) fn settle_if_ready(self: &Arc<Self>, st: &mut State, turn_id: &str) {
        if !st.is_active(turn_id) || st.recovering {
            return;
        }
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        if turn.held.is_none() || turn.awaiting_start || !turn.steers.is_empty() {
            return;
        }
        let Some(outcome) = turn.held.take() else {
            return;
        };
        if let Some(settlement) = turn.settlement.take() {
            settlement.abort();
        }
        self.finish(st, turn_id, outcome);
    }

    /// `settleIfReady` from a later task (the TS `setImmediate(() => this.settleIfReady(turn))`).
    pub(super) fn settle_later(self: &Arc<Self>, turn_id: String) {
        let inner = self.clone();
        tokio::spawn(async move {
            let mut st = inner.st();
            inner.settle_if_ready(&mut st, &turn_id);
        });
    }

    /// `session.ts:426-435` `scheduleSettlement`: give queued steering 5 s, then reconcile once
    /// and fail visibly when the turn still cannot settle.
    pub(super) fn schedule_settlement(self: &Arc<Self>, st: &mut State, turn_id: &str) {
        if st.closed || st.recovering {
            return;
        }
        let Some(turn) = st.active.as_mut().filter(|turn| turn.id == turn_id) else {
            return;
        };
        if turn.settlement.is_some() {
            return;
        }
        let controller = Signal::new();
        turn.settlement = Some(controller.clone());
        let inner = self.clone();
        let turn_id = turn_id.to_owned();
        tokio::spawn(async move {
            let waited = tokio::select! {
                waited = (inner.timer)(Duration::from_secs(5), controller.clone()) => waited,
                _ = inner.shutdown.cancelled() => {
                    controller.abort();
                    Err(crate::v2::timing::Cancelled)
                }
            };
            match waited {
                Ok(()) => {
                    let pending = {
                        let st = inner.st();
                        st.is_active(&turn_id)
                            && st.active.as_ref().is_some_and(|t| t.held.is_some())
                            && !controller.aborted()
                    };
                    if pending {
                        let reconcile = inner.clone();
                        // The visible failure below preserves unresolved inputs.
                        let _ = bounded(
                            Duration::from_secs(15),
                            Some(&inner.shutdown),
                            |signal| async move { reconcile.reconcile(signal, false).await },
                        )
                        .await;
                        let mut st = inner.st();
                        let held = st.is_active(&turn_id)
                            && st.active.as_ref().is_some_and(|t| t.held.is_some());
                        if held && !controller.aborted() {
                            inner.broken(&mut st, "OpenCode 2 could not settle queued steering");
                        }
                    }
                }
                Err(_) => {
                    let mut st = inner.st();
                    if !controller.aborted() && !st.closed {
                        inner.broken(&mut st, "OpenCode 2 steering recovery timer failed");
                    }
                }
            }
            let mut st = inner.st();
            if let Some(turn) = st.active.as_mut()
                && turn
                    .settlement
                    .as_ref()
                    .is_some_and(|current| current.same(&controller))
            {
                turn.settlement = None;
            }
        });
    }

    /// `session.ts:436-442` `finishDetached`. `result`: `None` = the child's own text.
    pub(super) fn finish_detached(
        &self,
        st: &mut State,
        id: &str,
        status: ChildStatus,
        result: Option<Option<String>>,
    ) {
        let Some(index) = st.detached.iter().position(|(key, _)| key == id) else {
            return;
        };
        let (_, child) = st.detached.remove(index);
        st.waiting_reports.retain(|(key, _)| key != id);
        let title = child.tool.description();
        self.sink.subagent_update(
            Some(&child.turn_id),
            &child.id,
            status.item_status(),
            title.as_deref(),
            None,
        );
        let now = self.now();
        let mut item_base = base(&child.id, &child.id, &child.turn_id, &now);
        item_base.status = Some(status.name());
        let result = match result {
            None => child.texts.joined(),
            Some(result) => result,
        };
        let prompt = child
            .tool
            .input
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let body = Map::from_iter([
            ("subagentId".to_owned(), json!(child.id)),
            ("origin".to_owned(), json!("provider_native")),
            ("driver".to_owned(), json!("opencode")),
            (
                "providerInstanceId".to_owned(),
                json!(self.cfg.instance_id.as_str()),
            ),
            ("childThreadId".to_owned(), Value::Null),
            ("prompt".to_owned(), json!(prompt)),
            ("result".to_owned(), json!(result)),
        ]);
        let completed = item(&item_base, "subagent", body);
        self.sink.item_completed(
            &child.turn_id,
            completed,
            Some((child.turn_id.clone(), child.id.clone())),
        );
    }

    /// `session.ts:443-451` `waitForReport`: hold a finished child until OpenCode's report names it.
    pub(super) fn wait_for_report(&self, st: &mut State, id: &str, status: ChildStatus) {
        let Some(child) = st.detached(id) else {
            return;
        };
        let result = child.texts.joined();
        if !child.ambiguous
            && let Some(early) = child.tool.early_report.clone()
        {
            self.finish_detached(st, id, status, Some(Some(result.unwrap_or(early))));
            return;
        }
        let report = WaitingReport { status, result };
        match st.waiting_reports.iter_mut().find(|(key, _)| key == id) {
            Some(entry) => entry.1 = report,
            None => st.waiting_reports.push((id.to_owned(), report)),
        }
        if st.waiting_reports.len() > MAX_WAITING_REPORTS
            && let Some((oldest, waiting)) = st.waiting_reports.first().cloned()
        {
            let ambiguous = st.detached(&oldest).is_some_and(|child| child.ambiguous);
            if ambiguous {
                self.finish_detached(
                    st,
                    &oldest,
                    ChildStatus::Idle,
                    Some(Some("Tracking lost. Outcome unknown.".into())),
                );
            } else {
                self.finish_detached(st, &oldest, waiting.status, Some(waiting.result));
            }
        }
    }

    /// `session.ts:452-468` `onSubagentReport`: OpenCode's synthetic report of a child's result.
    pub(super) fn on_subagent_report(&self, st: &mut State, event: &Value) {
        let item = &super::state::data(event)["item"];
        if item.get("type").and_then(Value::as_str) != Some("synthetic") {
            return;
        }
        let payload = &item["payload"];
        let text = payload
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let metadata = &payload["metadata"];
        let Some(child_id) = metadata.get("childID").and_then(Value::as_str) else {
            return;
        };
        if metadata.get("source").and_then(Value::as_str) != Some("subagent") {
            return;
        }
        let candidates: Vec<String> = st
            .detached
            .iter()
            .filter(|(id, child)| child.child_id == child_id && st.waiting(id).is_some())
            .map(|(id, _)| id.clone())
            .collect();
        let message = metadata.get("assistantMessageID").and_then(Value::as_str);
        let matched: Vec<String> = candidates
            .iter()
            .filter(|id| {
                st.detached(id).is_some_and(|child| {
                    !child.ambiguous
                        && match message {
                            Some(message) => {
                                child.texts.any_key_starts_with(&format!("{message}:"))
                            }
                            None => st.waiting(id).is_some_and(|w| w.result == text),
                        }
                })
            })
            .cloned()
            .collect();
        let state = match metadata.get("state") {
            Some(Value::String(state)) => state.clone(),
            _ => String::new(),
        };
        if let [only] = matched.as_slice()
            && let Some(waiting) = st.waiting(only).cloned()
        {
            self.finish_detached(st, only, waiting.status, waiting.result.or(text).map(Some));
        } else if let ([], [only]) = (matched.as_slice(), candidates.as_slice())
            && let Some(waiting) = st.waiting(only).cloned()
            && !st.detached(only).is_some_and(|child| child.ambiguous)
            && waiting.result.is_none()
            && ["completed", "failed", "cancelled"].contains(&state.as_str())
        {
            self.finish_detached(st, only, waiting.status, Some(text));
        } else if candidates.is_empty() {
            let mut running: Vec<(bool, String)> = st
                .detached
                .iter()
                .filter(|(id, child)| child.child_id == child_id && st.waiting(id).is_none())
                .map(|(id, _)| (true, id.clone()))
                .collect();
            let early_ends = &st.early_ends;
            if let Some(turn) = &st.active {
                running.extend(
                    turn.tools
                        .iter()
                        .filter(|(id, tool)| {
                            tool.child_id.as_deref() == Some(child_id)
                                && (tool.background || early_ends.contains_key(id))
                        })
                        .map(|(id, _)| (false, id.clone())),
                );
            }
            if let [(detached, id)] = running.as_slice() {
                let tool = if *detached {
                    st.detached
                        .iter_mut()
                        .find(|(key, _)| key == id)
                        .map(|(_, child)| &mut child.tool)
                } else {
                    st.active.as_mut().and_then(|turn| turn.tool_mut(id))
                };
                if let Some(tool) = tool {
                    tool.early_report = text;
                }
            }
        }
    }

    /// Look for the notices of the shells the live stream can no longer settle
    /// ([State::shell_in_doubt]), one check at a time. The host asks again while one is left, so a
    /// failed read is only a later answer.
    pub(super) fn check_shells(self: &Arc<Self>, st: &mut State) {
        let mut sessions: HashMap<String, (Vec<String>, NoticeSearch)> = HashMap::new();
        for shell in st.shells.iter().filter(|shell| st.shell_in_doubt(shell)) {
            let (ids, search) = sessions.entry(shell.session.clone()).or_default();
            ids.push(shell.id.clone());
            search.calls.insert(shell.message.clone());
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if sessions.is_empty() || st.checking_shells || st.closed {
            return;
        }
        st.checking_shells = true;
        let generation = st.stream_generation;
        let inner = self.clone();
        runtime.spawn(async move {
            for (session, (ids, mut search)) in sessions {
                let complete = inner.find_notices(&session, &mut search).await;
                inner
                    .st()
                    .settle_shells(&ids, &search.ended, complete, generation);
            }
            inner.st().checking_shells = false;
        });
    }

    /// Search `session` for shell notices: the inbox first, since a notice moves from there into the
    /// history. True when nothing since the shells' calls was left out.
    async fn find_notices(&self, session: &str, search: &mut NoticeSearch) -> bool {
        let bound = Duration::from_secs(5);
        let Ok(inbox) = self.call(bound, self.api.inbox_list(session)).await else {
            return false;
        };
        let waiting = inbox.as_array().into_iter().flatten();
        let notices = waiting.filter_map(|entry| shell_notice(&entry["payload"]["metadata"]));
        search.ended.extend(notices.map(str::to_owned));
        walk_notices(search, |cursor| async move {
            let read = self
                .api
                .message_list(session, NOTICE_PAGE, cursor.as_deref());
            self.call(bound, read).await.ok()
        })
        .await
    }

    /// `session.ts:337-346` `offerWake`: offer a held execution as a continuation; deferred offers
    /// go out on a later task, after any offer already queued.
    pub(super) fn offer_wake(self: &Arc<Self>, st: &mut State, key: &str, deferred: bool) {
        if !deferred && !st.wake_offers_scheduled {
            self.sink
                .continuation_requested(key, "OpenCode background work");
            return;
        }
        st.pending_wake_offers.push(key.to_owned());
        if st.wake_offers_scheduled {
            return;
        }
        st.wake_offers_scheduled = true;
        let inner = self.clone();
        tokio::spawn(async move {
            let mut st = inner.st();
            st.wake_offers_scheduled = false;
            let pending: Vec<String> = st.pending_wake_offers.drain(..).collect();
            for key in pending {
                if !st.closed && st.wakes.iter().any(|wake| wake.key == key) {
                    inner
                        .sink
                        .continuation_requested(&key, "OpenCode background work");
                }
            }
        });
    }
}

/// Take the pages `read` gives, newest first, until `search` has passed every call or the history
/// ends (an empty page: the cursor names the last message of a page). False when that is unknown: a
/// page could not be read, or the history does not advance.
pub(super) async fn walk_notices<F>(
    search: &mut NoticeSearch,
    mut read: impl FnMut(Option<String>) -> F,
) -> bool
where
    F: Future<Output = Option<Value>>,
{
    let mut cursor: Option<String> = None;
    loop {
        let Some(page) = read(cursor.clone()).await else {
            return false;
        };
        let Some(messages) = page["data"].as_array() else {
            return false;
        };
        let next = next_page(&page);
        if search.take(messages) || next.is_none() || messages.is_empty() {
            return true;
        }
        if next == cursor {
            return false;
        }
        cursor = next;
    }
}

/// The cursor of the page after `page`.
pub(super) fn next_page(page: &Value) -> Option<String> {
    let next = page["cursor"]["next"].as_str()?;
    (!next.is_empty()).then(|| next.to_owned())
}

/// `this.detached.set(id, child)` (a Map keeps an existing key's position).
pub(super) fn set_detached(st: &mut State, id: String, child: Detached) {
    match st.detached.iter_mut().find(|(key, _)| *key == id) {
        Some(entry) => entry.1 = child,
        None => st.detached.push((id, child)),
    }
}

/// A new detached child from a tool (`texts: tool.texts ?? new Map()`).
pub(super) fn detach(
    child_id: &str,
    turn_id: &str,
    id: &str,
    tool: super::state::Tool,
    ambiguous: bool,
) -> Detached {
    Detached {
        child_id: child_id.to_owned(),
        turn_id: turn_id.to_owned(),
        id: id.to_owned(),
        texts: tool.texts.clone().unwrap_or_default(),
        tool,
        ambiguous,
    }
}
