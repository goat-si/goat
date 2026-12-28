//! The OpenCode 2 event pump, stream recovery and reconciliation
//! (`apps/engine-helper/src/engines/opencode2/session.ts:160-324` `consume`, `reconcile`,
//! `discoverActiveChildren`; v1 `adapter.ts:2290-2550`: subscribe first, then backfill from the
//! owned prompt and reconcile requests).

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::TurnItemStatus;
use goat2_engine_api::TurnOutcome;
use serde_json::{Value, json};

use super::Inner;
use super::api::ApiError;
use super::state::{ChildStatus, SteerOutcome, Tool, bytes, is_in};
use crate::seam::LogLevel;
use crate::v2::events::{CompactionStatus, TextKind};
use crate::v2::runtime::Runtime;
use crate::v2::timing::{Signal, bounded};

const SECOND: Duration = Duration::from_secs(1);
/// What a reconnect's recovery buffer may hold (`session.ts:172`).
const MAX_RECOVERY_EVENTS: usize = 4096;
const MAX_RECOVERY_BYTES: usize = 4 * 1024 * 1024;
const MAX_ACTIVE_SESSIONS: usize = 2048;
const MAX_ANCESTRY: usize = 64;

/// One read from the stream.
enum Pumped {
    Event(Value),
    /// The stream failed or ended (the TS pump's `for await` threw or returned).
    Ended,
}

/// Events read while recovery runs (`recoveryBuffer`); `bytes` only grows, as in the TS.
#[derive(Default)]
struct Recovery {
    buffer: VecDeque<Value>,
    bytes: usize,
    ended: bool,
}

/// Why reconciliation failed; the caller fails the session visibly.
#[derive(Debug)]
pub(super) struct Unreconciled;

impl From<ApiError> for Unreconciled {
    fn from(_: ApiError) -> Self {
        Self
    }
}

impl Inner {
    /// The next event, or `None` once the session shut down.
    async fn next_event(&self, runtime: &mut Runtime) -> Option<Pumped> {
        tokio::select! {
            _ = self.shutdown.cancelled() => None,
            // An event that is not JSON (the SDK decoder's `MalformedResponse`) fails the stream in
            // the runtime, which then allows a reconnect.
            next = runtime.next_value() => Some(match next {
                Ok(value) => Pumped::Event(value),
                Err(_) => Pumped::Ended,
            }),
        }
    }

    /// Run `work` while the pump keeps buffering events; `fail_on_end`: a stream end aborts at once
    /// (`pump.then(() => throw)` in the reconcile race). `None` when the recovery must fail.
    async fn pump_while<T>(
        &self,
        runtime: &mut Runtime,
        recovery: &mut Recovery,
        fail_on_end: bool,
        work: impl Future<Output = T>,
    ) -> Option<T> {
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                done = &mut work => return Some(done),
                next = self.next_event(runtime), if !recovery.ended => match next {
                    None | Some(Pumped::Ended) => {
                        recovery.ended = true;
                        if fail_on_end {
                            return None;
                        }
                    }
                    Some(Pumped::Event(event)) => {
                        if self.st().closed {
                            recovery.ended = true;
                            continue;
                        }
                        self.report_delivery(&event);
                        let size = bytes(&event);
                        if recovery.buffer.len() >= MAX_RECOVERY_EVENTS || recovery.bytes + size > MAX_RECOVERY_BYTES {
                            return None;
                        }
                        recovery.bytes += size;
                        recovery.buffer.push_back(event);
                    }
                },
            }
        }
    }

    /// `session.ts:160-214` `consume`: route the stream; on loss reconnect (5 tries, 2 s apart) and
    /// reconcile before routing again.
    pub(super) async fn consume(self: Arc<Self>, mut runtime: Runtime) {
        let mut recovery: Option<Recovery> = None;
        loop {
            if self.st().closed {
                return;
            }
            if let Some(mut pending) = recovery.take()
                && !self.recover(&mut runtime, &mut pending).await
            {
                let mut st = self.st();
                if !st.closed {
                    self.broken(&mut st, "OpenCode 2 could not reconcile the event stream");
                }
                return;
            }
            loop {
                match self.next_event(&mut runtime).await {
                    None => return,
                    Some(Pumped::Ended) => break,
                    Some(Pumped::Event(event)) => {
                        if self.st().closed {
                            return;
                        }
                        self.report_delivery(&event);
                        self.route(event, false).await;
                    }
                }
            }
            if self.st().closed {
                return;
            }
            self.st().recovering = true;
            let mut reconnected = false;
            for attempt in 0..5 {
                if self.st().closed {
                    return;
                }
                let attempt_result = tokio::select! {
                    _ = self.shutdown.cancelled() => return,
                    result = runtime.reconnect_with(10 * SECOND, None) => result,
                };
                if attempt_result.is_ok() {
                    reconnected = true;
                    break;
                }
                if attempt < 4
                    && !self.st().closed
                    && (self.timer)(2 * SECOND, self.shutdown.clone())
                        .await
                        .is_err()
                {
                    return;
                }
            }
            let mut st = self.st();
            if st.closed {
                return;
            }
            if !reconnected {
                self.broken(&mut st, "OpenCode 2 event stream could not reconnect");
                return;
            }
            st.mcp_added = false;
            st.external_mcp_owned.clear();
            recovery = Some(Recovery::default());
        }
    }

    /// `session.ts:179-200`: reconcile from the reconnected stream's snapshot, then replay what
    /// arrived meanwhile. False when the session must fail.
    async fn recover(self: &Arc<Self>, runtime: &mut Runtime, recovery: &mut Recovery) -> bool {
        self.st().stream_generation += 1;
        let reconcile = bounded(15 * SECOND, Some(&self.shutdown), |signal| {
            self.reconcile(signal, true)
        });
        if !matches!(
            self.pump_while(runtime, recovery, true, reconcile).await,
            Some(Ok(Ok(())))
        ) {
            return false;
        }
        let mut passes = 0;
        loop {
            if self.st().closed {
                break;
            }
            if passes >= 128 {
                return false;
            }
            passes += 1;
            loop {
                if self.st().closed {
                    break;
                }
                let Some(event) = recovery.buffer.pop_front() else {
                    break;
                };
                let route = self.route(event, false);
                if self
                    .pump_while(runtime, recovery, false, route)
                    .await
                    .is_none()
                {
                    return false;
                }
            }
            {
                let st = self.st();
                let held = st.active.as_ref().is_some_and(|turn| turn.held.is_some());
                if !held || st.running_children.is_empty() {
                    break;
                }
            }
            let check = self.call(5 * SECOND, self.api.session_active());
            let Some(Ok(active)) = self.pump_while(runtime, recovery, false, check).await else {
                return false;
            };
            if !recovery.buffer.is_empty() {
                continue;
            }
            self.st().running_children.retain(|id| is_in(&active, id));
            break;
        }
        if recovery.ended {
            return false;
        }
        // A change of the goal may have been lost with the stream.
        self.refresh_goal();
        let mut st = self.st();
        st.recovering = false;
        if let Some(turn) = st.active.as_ref().filter(|turn| turn.held.is_some()) {
            let id = turn.id.clone();
            if !turn.steers.is_empty() || turn.awaiting_start {
                self.schedule_settlement(&mut st, &id);
            } else {
                self.settle_if_ready(&mut st, &id);
            }
        }
        true
    }

    /// `session.ts:306-324` `discoverActiveChildren`: adopt running sessions descended from ours.
    async fn discover_active_children(&self, active: &Value) -> Result<(), Unreconciled> {
        let ids: Vec<String> = active
            .as_object()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        if ids.len() > MAX_ACTIVE_SESSIONS {
            return Err(Unreconciled);
        }
        let mut parents: HashMap<String, Option<String>> = HashMap::new();
        for id in ids {
            if id == self.engine_ref || self.st().has_child(&id) {
                continue;
            }
            let mut chain: Vec<String> = Vec::new();
            let mut current = Some(id);
            while let Some(session) = current.clone() {
                if session == self.engine_ref || self.st().has_child(&session) {
                    break;
                }
                if chain.contains(&session) || chain.len() >= MAX_ANCESTRY {
                    return Err(Unreconciled);
                }
                chain.push(session.clone());
                if !parents.contains_key(&session) {
                    let native = self.api.session_get(&session).await?;
                    if native.get("id").and_then(Value::as_str) != Some(session.as_str()) {
                        return Err(Unreconciled);
                    }
                    parents.insert(
                        session.clone(),
                        native
                            .get("parentID")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    );
                }
                current = parents.get(&session).cloned().flatten();
            }
            let mut st = self.st();
            let ours = current
                .as_deref()
                .is_some_and(|c| c == self.engine_ref || st.has_child(c));
            if ours {
                for child in chain {
                    st.add_child(&child);
                }
            }
        }
        Ok(())
    }

    /// The running sessions of ours that session `ancestor` started, however deep.
    pub(super) async fn running_under(
        &self,
        ancestor: &str,
        active: &Value,
    ) -> Result<Vec<String>, ApiError> {
        let running: Vec<String> = (self.st().children.iter())
            .filter(|id| *id != ancestor && is_in(active, id))
            .cloned()
            .collect();
        let mut under = Vec::new();
        for id in running {
            let mut current = id.clone();
            for _ in 0..MAX_ANCESTRY {
                let native = self
                    .call(5 * SECOND, self.api.session_get(&current))
                    .await?;
                match native.get("parentID").and_then(Value::as_str) {
                    Some(parent) if parent == ancestor => {
                        under.push(id);
                        break;
                    }
                    Some(parent) if parent != self.engine_ref => current = parent.to_owned(),
                    _ => break,
                }
            }
        }
        Ok(under)
    }

    /// Our session and its children that are running.
    fn owned_running(&self, active: &Value) -> Vec<String> {
        let st = self.st();
        std::iter::once(&self.engine_ref)
            .chain(st.children.iter())
            .filter(|id| is_in(active, id))
            .cloned()
            .collect()
    }

    /// Permission requests and forms of `owned` sessions.
    async fn owned_requests(
        &self,
        owned: &[String],
    ) -> Result<(Vec<Value>, Vec<Value>), Unreconciled> {
        let permissions = self.api.permission_list(&self.cfg.cwd).await?;
        let mut forms = Vec::new();
        for session in owned {
            forms.extend(
                self.api
                    .form_list(session)
                    .await?
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
        }
        let owned: HashSet<&str> = owned.iter().map(String::as_str).collect();
        let requests = permissions
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|request| {
                request
                    .get("sessionID")
                    .and_then(Value::as_str)
                    .is_some_and(|s| owned.contains(s))
            })
            .collect();
        let forms = forms
            .into_iter()
            .filter(|form| {
                form.get("sessionID")
                    .and_then(Value::as_str)
                    .is_some_and(|s| owned.contains(s))
            })
            .collect();
        Ok((requests, forms))
    }

    /// `session.ts:216-305` `reconcile`. `defer_terminal`: hold an ended turn's outcome for the caller.
    pub(super) async fn reconcile(
        self: &Arc<Self>,
        signal: Signal,
        defer_terminal: bool,
    ) -> Result<(), Unreconciled> {
        let _ = signal;
        let turn_id = self.st().active.as_ref().map(|turn| turn.id.clone());
        let active = self.api.session_active().await?;
        let had_background = {
            let mut st = self.st();
            let had_background = !st.wakes.is_empty() || !st.detached.is_empty();
            if had_background {
                if is_in(&active, &self.engine_ref) && st.wakes.iter().any(|wake| wake.running) {
                    st.discarding_wake = true;
                    self.sink.log(LogLevel::Warn, &format!("OpenCode 2 session {}: discarding output from a background execution after reconnect", self.engine_ref));
                }
                for wake in std::mem::take(&mut st.wakes) {
                    self.sink.continuation_withdrawn(&wake.key);
                }
                let lost: Vec<String> = st
                    .detached
                    .iter()
                    .filter(|(_, c)| !is_in(&active, &c.child_id))
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in lost {
                    let result = "GOAT lost its connection to OpenCode while this subagent ran, so its result is not shown.";
                    self.finish_detached(
                        &mut st,
                        &id,
                        ChildStatus::Interrupted,
                        Some(Some(result.into())),
                    );
                }
            }
            had_background
        };
        let Some(turn_id) = turn_id else {
            if !had_background && is_in(&active, &self.engine_ref) {
                return Err(Unreconciled);
            }
            if had_background {
                self.discover_active_children(&active).await?;
                let owned = self.owned_running(&active);
                let known: Vec<String> = self.st().requests.iter().map(|r| r.key.clone()).collect();
                let (requests, forms) = self.owned_requests(&owned).await?;
                let present: HashSet<String> = requests
                    .iter()
                    .chain(forms.iter())
                    .filter_map(|r| r.get("id").and_then(Value::as_str).map(str::to_owned))
                    .collect();
                {
                    let mut st = self.st();
                    for key in &known {
                        if st.session_requests.contains(key)
                            && !present.contains(key)
                            && st.remove_request(key)
                        {
                            st.session_requests.remove(key);
                            self.sink.request_closed(key);
                        }
                    }
                    for request in &requests {
                        if !known.iter().any(|key| {
                            Some(key.as_str()) == request.get("id").and_then(Value::as_str)
                        }) {
                            self.open_permission(&mut st, false, request);
                        }
                    }
                }
                for form in forms {
                    if !known
                        .iter()
                        .any(|key| Some(key.as_str()) == form.get("id").and_then(Value::as_str))
                    {
                        self.open_form(false, form).await;
                    }
                }
            }
            return Ok(());
        };
        let history = self.history(&turn_id).await?;
        let Some(history) = history else {
            return Ok(());
        };
        let idle = self.apply_history(&turn_id, &history)?;
        self.discover_active_children(&active).await?;
        {
            let mut st = self.st();
            let running: Vec<String> = st
                .children
                .iter()
                .filter(|id| is_in(&active, id))
                .cloned()
                .collect();
            st.running_children = running;
        }
        let owned = self.owned_running(&active);
        let (requests, forms) = self.owned_requests(&owned).await?;
        let inbox = self.api.inbox_list(&self.engine_ref).await?;
        {
            let mut st = self.st();
            if !st.is_active(&turn_id) {
                return Ok(());
            }
            let known: HashSet<String> = requests
                .iter()
                .chain(forms.iter())
                .filter_map(|r| r.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect();
            let stale: Vec<String> = st
                .requests
                .iter()
                .filter(|r| !known.contains(&r.key))
                .map(|r| r.key.clone())
                .collect();
            for key in stale {
                st.remove_request(&key);
                self.sink.request_closed(&key);
            }
            for request in &requests {
                let id = request
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if st.is_active(&turn_id) && !st.has_request(id) {
                    self.open_permission(&mut st, true, request);
                }
            }
        }
        for form in forms {
            let open = {
                let st = self.st();
                st.is_active(&turn_id)
                    && !st.has_request(form.get("id").and_then(Value::as_str).unwrap_or_default())
            };
            if open {
                self.open_form(true, form).await;
            }
        }
        let queued: HashSet<String> = inbox
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect();
        let mut st = self.st();
        let Some(turn) = st.active.as_mut().filter(|turn| turn.id == turn_id) else {
            return Ok(());
        };
        if turn
            .steers
            .iter()
            .any(|(id, steer)| steer.outcome.is_none() && !queued.contains(id))
        {
            return Err(Unreconciled);
        }
        if is_in(&active, &self.engine_ref) {
            turn.held = None;
            turn.running = true;
            return Ok(());
        }
        let outcome = match idle.as_deref() {
            Some("succeeded") if turn.interrupted => TurnOutcome::Interrupted,
            Some("succeeded") => TurnOutcome::Done,
            Some("failed") => TurnOutcome::Failed {
                reason: "OpenCode 2 turn failed while reconnecting".into(),
            },
            _ => TurnOutcome::Interrupted,
        };
        if defer_terminal || !turn.steers.is_empty() || turn.awaiting_start {
            turn.held = Some(outcome);
        } else {
            self.finish(&mut st, &turn_id, outcome);
        }
        Ok(())
    }

    /// History back to the owned prompt, newest first (`session.ts:246-256`). `None` when the turn
    /// ended meanwhile.
    async fn history(&self, turn_id: &str) -> Result<Option<Vec<Value>>, Unreconciled> {
        let prompt_id = self
            .st()
            .active
            .as_ref()
            .filter(|turn| turn.id == turn_id)
            .map(|turn| turn.prompt_id.clone())
            .unwrap_or_default();
        let mut history = Vec::new();
        // V1 skips history backfill when an autonomous continuation has no native boundary.
        let mut found = prompt_id.is_empty();
        if found {
            self.sink.log(LogLevel::Warn, &format!("OpenCode 2 session {}: continuation has no history boundary; reconnect backfill was skipped", self.engine_ref));
        }
        let mut cursor: Option<String> = None;
        for _ in 0..100 {
            if found {
                break;
            }
            let page = self
                .api
                .message_list(&self.engine_ref, 50, cursor.as_deref())
                .await?;
            let messages = page
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for message in &messages {
                history.push(message.clone());
                if message.get("id").and_then(Value::as_str) == Some(prompt_id.as_str()) {
                    found = true;
                    break;
                }
            }
            let next = page
                .get("cursor")
                .and_then(|c| c.get("next"))
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty());
            match next {
                Some(next) if !found && !messages.is_empty() => cursor = Some(next.to_owned()),
                _ => break,
            }
        }
        if !self.st().is_active(turn_id) {
            return Ok(None);
        }
        if !found {
            return Err(Unreconciled);
        }
        Ok(Some(history))
    }

    /// Replay history into the turn (`session.ts:257-286`); returns the idle message's outcome.
    fn apply_history(
        self: &Arc<Self>,
        turn_id: &str,
        history: &[Value],
    ) -> Result<Option<String>, Unreconciled> {
        let mut st = self.st();
        let Some(turn) = st.active.as_mut().filter(|turn| turn.id == turn_id) else {
            return Ok(None);
        };
        for message in history
            .iter()
            .filter(|m| m.get("type").and_then(Value::as_str) == Some("user"))
        {
            let id = message
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(steer) = turn.steer_mut(id)
                && steer.outcome.is_none()
            {
                steer.outcome = Some(SteerOutcome::Completed);
                self.emit_steer(turn, id);
            }
        }
        let idle = history
            .iter()
            .find(|m| m.get("type").and_then(Value::as_str) == Some("idle"))
            .and_then(|m| m.get("outcome").and_then(Value::as_str).map(str::to_owned));
        if let Some(turn) = st.active.as_mut().filter(|turn| turn.id == turn_id) {
            turn.projection.recover_step(history);
        }
        let mut compaction_ordinal = 0;
        for message in history.iter().rev() {
            let id = message
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            match message.get("type").and_then(Value::as_str) {
                Some("compaction") => {
                    let status = message
                        .get("status")
                        .and_then(Value::as_str)
                        .and_then(CompactionStatus::parse)
                        .unwrap_or(CompactionStatus::Running);
                    let summary = message.get("summary").and_then(Value::as_str);
                    if let Some(turn) = st.active.as_mut() {
                        turn.projection.recover_compaction(
                            &id,
                            compaction_ordinal,
                            status,
                            summary,
                        );
                    }
                    compaction_ordinal += 1;
                    continue;
                }
                Some("assistant") if st.is_active(turn_id) => {}
                _ => continue,
            }
            let content = message
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let streamed = message
                .get("time")
                .and_then(|t| t.get("streamed"))
                .is_some_and(|s| !s.is_null());
            let (mut texts, mut reasonings) = (0u64, 0u64);
            for (index, part) in content.iter().enumerate() {
                let part_type = part.get("type").and_then(Value::as_str).unwrap_or_default();
                if part_type == "text" || part_type == "reasoning" {
                    let open = !streamed && index + 1 == content.len();
                    let (kind, ordinal) = if part_type == "text" {
                        texts += 1;
                        (TextKind::Text, texts - 1)
                    } else {
                        reasonings += 1;
                        (TextKind::Reasoning, reasonings - 1)
                    };
                    let text = part.get("text").and_then(Value::as_str).unwrap_or_default();
                    if let Some(turn) = st.active.as_mut() {
                        turn.projection
                            .recover_text(&id, kind, ordinal, text, !open)
                            .map_err(|_| Unreconciled)?;
                    }
                    continue;
                }
                if part_type != "tool" {
                    continue;
                }
                self.recover_tool(&mut st, turn_id, &id, part);
            }
        }
        Ok(idle)
    }

    /// One tool part of history (`session.ts:268-284`).
    fn recover_tool(
        self: &Arc<Self>,
        st: &mut super::state::State,
        turn_id: &str,
        message_id: &str,
        part: &Value,
    ) {
        let part_id = part
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let name = part
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if name == "question" {
            return;
        }
        let state = part.get("state").cloned().unwrap_or(Value::Null);
        let now = self.now();
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        if turn.completed_tools.contains(&part_id) {
            return;
        }
        let existing = turn.tool(&part_id).cloned();
        let had = existing.is_some();
        let mut tool = existing.unwrap_or(Tool {
            name: name.clone(),
            message_id: message_id.to_owned(),
            input: json!({}),
            child_id: None,
            background: false,
            ambiguous: false,
            started_at: now,
            texts: None,
            early_report: None,
        });
        if let Some(input) = state.get("input").filter(|input| input.is_object()) {
            tool.input = input.clone();
        }
        let child = state
            .get("metadata")
            .and_then(|m| m.get("sessionID"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        if name == "subagent"
            && let Some(child) = &child
        {
            tool.child_id = Some(child.clone());
        }
        let status = state
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if status != "completed" && status != "error" {
            let title = tool.description();
            turn.set_tool(part_id.clone(), tool);
            if name == "subagent"
                && let Some(child) = &child
            {
                st.add_child(child);
            }
            if !had && name == "subagent" {
                self.sink.subagent_update(
                    Some(turn_id),
                    &part_id,
                    TurnItemStatus::Running,
                    title.as_deref(),
                    None,
                );
            }
            return;
        }
        turn.set_tool(part_id.clone(), tool);
        if name == "subagent"
            && let Some(child) = &child
        {
            st.add_child(child);
        }
        let mut data = json!({
            "sessionID": self.engine_ref,
            "assistantMessageID": message_id,
            "id": part_id,
            "executed": part.get("executed").cloned().filter(|e| !e.is_null()).unwrap_or(json!(true)),
        });
        if let Some(metadata) = state.get("metadata") {
            data["metadata"] = metadata.clone();
        }
        let kind = if status == "completed" {
            let content: Vec<Value> = state
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|mut entry| {
                    if entry.get("type").and_then(Value::as_str) == Some("file")
                        && entry.get("name").is_some_and(Value::is_null)
                        && let Some(object) = entry.as_object_mut()
                    {
                        object.remove("name");
                    }
                    entry
                })
                .collect();
            data["content"] = Value::Array(content);
            "session.tool.success"
        } else {
            data["error"] = state.get("error").cloned().unwrap_or(Value::Null);
            "session.tool.failed"
        };
        let recovered = json!({
            "id": format!("recovery:{part_id}"),
            "created": 0,
            "durable": {"aggregateID": self.engine_ref, "seq": 0, "version": 2},
            "type": kind,
            "data": data,
        });
        // A tool event never opens a form, so routing it needs no await.
        let _ = self.route_locked(st, &recovered, true);
    }
}
