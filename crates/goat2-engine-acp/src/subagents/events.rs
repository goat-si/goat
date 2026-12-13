use super::*;

impl SubagentTracker {
    fn upsert_live_step(subagent: &mut Subagent, step: LiveStep) {
        subagent.last_ms = subagent.last_ms.max(step.at_ms);
        subagent.activity += 1;
        if let Some(key) = step.key.as_deref()
            && let Some(existing) = subagent
                .live_steps
                .iter_mut()
                .rev()
                .find(|s| s.key.as_deref() == Some(key))
        {
            *existing = step;
            return;
        }
        if subagent.live_steps.len() >= MAX_LIVE_STEPS {
            subagent.live_steps.remove(0);
            subagent.live_truncated = true;
        }
        subagent.live_steps.push(step);
    }

    /// Bind a child session; replays what it sent before (v1 :1957-1991). Returns any stashed
    /// child state and whether replayed frames updated visible progress.
    pub(super) fn bind(
        &mut self,
        index: usize,
        child: &str,
        flavor: &dyn AcpFlavor,
    ) -> (Option<(TurnItemStatus, Option<String>)>, bool) {
        self.subagents[index].child_session_id = Some(child.to_owned());
        let mut had_progress = false;
        for update in self.pending_child.remove(child).unwrap_or_default() {
            match update.get("sessionUpdate").and_then(Value::as_str) {
                Some("agent_message_chunk" | "agent_message")
                    if self.child_message(index, &update).is_some() =>
                {
                    had_progress = true;
                }
                Some("tool_call" | "tool_call_update") => {
                    if let Some(label) = self.record_child_tool(index, flavor, &update) {
                        self.subagents[index].live_progress = nonempty(&label);
                        had_progress = true;
                    }
                }
                _ => {}
            }
        }
        (self.child_states.remove(child), had_progress)
    }

    fn record_child_tool(
        &mut self,
        index: usize,
        flavor: &dyn AcpFlavor,
        update: &Value,
    ) -> Option<String> {
        let id = text_field(update, "toolCallId")?;
        let caller = self.session_id.clone();
        let subagent = &mut self.subagents[index];
        let is_new = !subagent.child_tools.contains_key(&id);
        let prev_label = subagent.child_tools.get(&id).map(child_tool_label);
        let tool = subagent
            .child_tools
            .entry(id.clone())
            .or_insert_with(|| ToolState {
                tool_call_id: id,
                started_ms: now_ms(),
                ..ToolState::default()
            });
        tool.merge(update);
        let normalized = flavor.normalize_tool_call(tool.clone());
        if let Some(report) = flavor.subagent_report(&normalized, &caller) {
            subagent.report = Some(report);
        }
        let label = child_tool_label(&normalized);
        let failed = matches!(normalized.status.as_deref(), Some("failed" | "error"));
        let at_ms = now_ms();
        Self::upsert_live_step(
            subagent,
            LiveStep {
                key: Some(format!("tool:{}", normalized.tool_call_id)),
                kind: SubagentStepKind::ToolOutput,
                at_ms,
                model: None,
                text: None,
                tools: vec![label.clone()],
                error: failed,
            },
        );
        if is_new
            || (prev_label.as_deref() != Some(label.as_str())
                && prev_label
                    .as_deref()
                    .is_some_and(is_generic_child_tool_label))
        {
            Some(label)
        } else {
            None
        }
    }

    fn emit_live(&mut self, index: usize, turn: &Option<TurnRef<'_>>, out: &mut Vec<EngineEvent>) {
        let Some(active) = turn.as_ref() else {
            return;
        };
        let subagent = &self.subagents[index];
        if is_terminal(subagent.status.clone()) || active.turn_id != subagent.owner_turn_id {
            return;
        }
        let progress = subagent
            .live_progress
            .clone()
            .or_else(|| nonempty(&subagent.assistant_text));
        let snapshot = LiveSubagentSnapshot {
            subagent_id: subagent.native_task_id.clone(),
            status: subagent.status.clone(),
            title: subagent.title.clone(),
            prompt: subagent.prompt.clone(),
            progress,
            model: subagent.model.clone(),
        };
        if subagent.last_live.as_ref() == Some(&snapshot) {
            return;
        }
        let item = self.item(subagent, false);
        out.push(EngineEvent::ItemStarted {
            turn_id: subagent.owner_turn_id.clone(),
            item: Box::new(item),
        });
        self.subagents[index].last_live = Some(snapshot);
    }

    pub(super) fn publish(
        &mut self,
        index: usize,
        turn: &Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let active = turn.as_ref().map(|t| t.turn_id.to_owned());
        let subagent = &self.subagents[index];
        let progress =
            nonempty(&subagent.assistant_text).or_else(|| subagent.live_progress.clone());
        out.push(EngineEvent::SubagentUpdate {
            turn_id: active.filter(|t| *t == subagent.owner_turn_id),
            subagent_id: subagent.native_task_id.clone(),
            status: subagent.status.clone(),
            title: subagent.title.clone(),
            progress,
        });
        if is_terminal(subagent.status.clone()) {
            if subagent.written != Some(subagent.status.clone()) && !subagent.quiet {
                let item = self.item(subagent, true);
                out.push(EngineEvent::ItemCompleted {
                    turn_id: subagent.owner_turn_id.clone(),
                    item: Box::new(item),
                    locator: None,
                });
                self.subagents[index].written = Some(self.subagents[index].status.clone());
            }
        } else {
            self.emit_live(index, turn, out);
        }
    }

    fn progress(
        &mut self,
        index: usize,
        progress: String,
        turn: &Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        self.subagents[index].live_progress = nonempty(&progress);
        let subagent = &self.subagents[index];
        let active = turn.as_ref().map(|t| t.turn_id.to_owned());
        out.push(EngineEvent::SubagentUpdate {
            turn_id: active.filter(|t| *t == subagent.owner_turn_id),
            subagent_id: subagent.native_task_id.clone(),
            status: subagent.status.clone(),
            title: subagent.title.clone(),
            progress: Some(progress),
        });
        self.emit_live(index, turn, out);
    }

    fn item(&self, subagent: &Subagent, completed: bool) -> TurnItem {
        let now = now_ms();
        let progress = if completed {
            nonempty(&subagent.assistant_text)
                .or_else(|| subagent.live_progress.clone())
                .filter(|text| subagent.result.as_deref() != Some(text.as_str()))
        } else {
            subagent
                .live_progress
                .clone()
                .or_else(|| nonempty(&subagent.assistant_text))
        };
        TurnItem {
            id: ItemId::new(Self::item_id_of(subagent)),
            thread_id: self.thread_id.clone().unwrap_or_else(|| ThreadId::new("")),
            run_id: None,
            provider_thread_id: Some(self.session_id.clone()),
            provider_turn_id: Some(subagent.owner_turn_id.clone()),
            native_item_ref: Some(NativeItemRef {
                driver: self.driver.clone(),
                native_id: Some(subagent.native_task_id.clone()),
                strength: NativeRefStrength::Strong,
                fingerprint: None,
                ordinal: None,
                auto_review: None,
            }),
            parent_item_id: None,
            ordinal: subagent.ordinal,
            status: subagent.status.clone(),
            title: subagent.title.clone(),
            started_at: Some(rfc3339_ms(subagent.started_ms)),
            completed_at: completed.then(|| rfc3339_ms(now)),
            updated_at: rfc3339_ms(now),
            body: TurnItemBody::Subagent {
                subagent_id: subagent.native_task_id.clone(),
                origin: SubagentOrigin::ProviderNative,
                driver: self.driver.clone(),
                provider_instance_id: self.provider_instance_id.clone(),
                child_thread_id: None,
                // G25 2C (C5-40): the agent's own child session and the child's model, when they
                // fit the contract's one-line bounds; a finished run's length.
                child_session_id: subagent
                    .child_session_id
                    .clone()
                    .filter(|id| contract_name(id, 256)),
                model: subagent.model.clone().filter(|m| contract_name(m, 200)),
                duration_ms: completed
                    .then(|| u64::try_from(now - subagent.started_ms).ok())
                    .flatten(),
                prompt: subagent.prompt.clone(),
                progress,
                result: subagent.result.clone(),
            },
        }
    }

    /// The child's reply text (v1 `projectSubagentNotification` :1646-1669). Returns the new text.
    fn child_message(&mut self, index: usize, update: &Value) -> Option<String> {
        let subagent = &mut self.subagents[index];
        let key = text_field(update, "messageId").unwrap_or_else(|| "result".into());
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("agent_message_chunk") => {
                let text = content_text(update.get("content"))?;
                let message = subagent.messages.entry(key.clone()).or_default();
                message.push_str(&text);
                subagent.assistant_text = message.clone();
            }
            Some("agent_message") => {
                let blocks = update.get("content")?.as_array()?;
                let text = blocks
                    .iter()
                    .filter_map(|block| content_text(Some(block)))
                    .collect::<Vec<_>>()
                    .join("\n");
                subagent.messages.insert(key.clone(), text.clone());
                subagent.assistant_text = text;
            }
            _ => return None,
        }
        subagent.live_progress = nonempty(&subagent.assistant_text);
        let trimmed = subagent.assistant_text.trim();
        if !trimmed.is_empty() {
            let (bounded, cut) = cut_live_step_text(trimmed);
            subagent.live_truncated |= cut;
            let model = subagent.model.clone();
            Self::upsert_live_step(
                subagent,
                LiveStep {
                    key: Some(format!("msg:{key}")),
                    kind: SubagentStepKind::Model,
                    at_ms: now_ms(),
                    model,
                    text: Some(bounded),
                    tools: Vec::new(),
                    error: false,
                },
            );
        }
        Some(subagent.assistant_text.clone())
    }

    /// An update on a session other than the root (v1 :3817-3879, :2335-2404).
    pub fn child_update(
        &mut self,
        flavor: &dyn AcpFlavor,
        native_children: bool,
        session: &str,
        update: &Value,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let index = self.by_child(session);
        let extraction = !flavor.follows_agent_work_state() || native_children;
        if native_children && kind == "state_update" {
            // v1 :2377-2392.
            let idle = update.get("state").and_then(Value::as_str) == Some("idle");
            let stop = update
                .get("stopReason")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let unfinished = if idle {
                unfinished_stop_message(stop)
            } else {
                None
            };
            let status = if !idle {
                TurnItemStatus::Running
            } else if stop == "error" || unfinished.is_some() {
                TurnItemStatus::Failed
            } else if stop == "cancelled" {
                TurnItemStatus::Cancelled
            } else {
                TurnItemStatus::Completed
            };
            let result = idle
                .then(|| {
                    update
                        .get("error")
                        .and_then(|e| text_field(e, "message"))
                        .or_else(|| unfinished.map(str::to_owned))
                })
                .flatten();
            self.child_state(flavor, session, status, result, turn, out);
            return;
        }
        match kind {
            "tool_call" | "tool_call_update" => {
                let Some(index) = index else {
                    if turn.is_some()
                        && (self.pending_child.contains_key(session)
                            || self.pending_child.len() < MAX_PENDING_CHILDREN)
                    {
                        let buffered = self.pending_child.entry(session.to_owned()).or_default();
                        if buffered.len() < MAX_PENDING_PER_CHILD {
                            buffered.push(update.clone());
                        }
                    }
                    return;
                };
                let Some(id) = text_field(update, "toolCallId") else {
                    return;
                };
                let subagent = &mut self.subagents[index];
                let is_new = !subagent.child_tools.contains_key(&id);
                let prev_label = subagent.child_tools.get(&id).map(child_tool_label);
                let tool = subagent
                    .child_tools
                    .entry(id.clone())
                    .or_insert_with(|| ToolState {
                        tool_call_id: id.clone(),
                        started_ms: now_ms(),
                        ..ToolState::default()
                    });
                tool.merge(update);
                let normalized = flavor.normalize_tool_call(tool.clone());
                let native = subagent.native_task_id.clone();
                if let Some(report) = flavor.subagent_report(&normalized, &self.session_id) {
                    subagent.report = Some(report);
                }
                if !normalized.is_screen
                    && !normalized.is_unresolved_goat_call
                    && !normalized.is_code_run
                    && extraction
                    && let Some(report) = flavor.extract_subagent(&normalized)
                {
                    // v1 :3834-3841: the child's own report of the same task.
                    if report.native_task_id == native
                        || report.child_session_id.as_deref() == Some(session)
                    {
                        self.apply(flavor, report, turn, out);
                    }
                    return;
                }
                let label = child_tool_label(&normalized);
                let failed = matches!(normalized.status.as_deref(), Some("failed" | "error"));
                Self::upsert_live_step(
                    subagent,
                    LiveStep {
                        key: Some(format!("tool:{}", normalized.tool_call_id)),
                        kind: SubagentStepKind::ToolOutput,
                        at_ms: now_ms(),
                        model: None,
                        text: None,
                        tools: vec![label.clone()],
                        error: failed,
                    },
                );
                self.note_woken(
                    flavor,
                    &flavor.subagent_message_recipients(&normalized),
                    turn,
                    out,
                );
                let upgraded = prev_label.as_deref() != Some(label.as_str())
                    && prev_label
                        .as_deref()
                        .is_some_and(is_generic_child_tool_label);
                if turn.is_some() && (is_new || upgraded) {
                    self.progress(index, label, turn, out);
                }
            }
            "agent_message_chunk" | "agent_message" => {
                let displayable = match kind {
                    "agent_message_chunk" => content_text(update.get("content")).is_some(),
                    _ => update.get("content").is_some_and(|c| !c.is_null()),
                };
                if !displayable {
                    return;
                }
                // v1 `projectNativeChildFrame` (adapter.ts:2298-2333): after its turn, a child
                // still projects into the subagent its completed turn left running (carryover),
                // so its later end carries the reply (final review finding 8). Children of an
                // interrupted turn the agent kept running (quiet) and unclaimed children are not
                // followed outside a turn.
                if turn.is_none()
                    && !index.is_some_and(|i| {
                        let subagent = &self.subagents[i];
                        !is_terminal(subagent.status.clone()) && !subagent.quiet
                    })
                {
                    return;
                }
                match index {
                    Some(index) => {
                        if let Some(text) = self.child_message(index, update) {
                            self.progress(index, text, turn, out);
                        }
                    }
                    None => {
                        if !self.pending_child.contains_key(session)
                            && self.pending_child.len() >= MAX_PENDING_CHILDREN
                        {
                            return;
                        }
                        let buffered = self.pending_child.entry(session.to_owned()).or_default();
                        if buffered.len() < MAX_PENDING_PER_CHILD {
                            buffered.push(update.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// A child's state (v1 `setNativeChildState` + `publishNativeChildStatus`).
    pub(super) fn child_state(
        &mut self,
        flavor: &dyn AcpFlavor,
        child: &str,
        status: TurnItemStatus,
        result: Option<String>,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let Some(index) = self.by_child(child) else {
            if self.child_states.len() < MAX_PENDING_CHILDREN
                || self.child_states.contains_key(child)
            {
                self.child_states.insert(child.to_owned(), (status, result));
            }
            return;
        };
        if status == TurnItemStatus::Running {
            return;
        }
        let subagent = &self.subagents[index];
        let update = SubagentUpdate {
            native_task_id: subagent.native_task_id.clone(),
            child_session_id: Some(child.to_owned()),
            prompt: subagent.prompt.clone(),
            title: subagent.title.clone(),
            model: subagent.model.clone(),
            status,
            result,
        };
        self.apply(flavor, update, turn, out);
    }

    /// v1 `extractSubagentSessionEvent` results (`followNativeChild` :2342-2369).
    pub fn session_event(
        &mut self,
        flavor: &dyn AcpFlavor,
        event: SubagentSessionEvent,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        match event {
            SubagentSessionEvent::State {
                child_session_id,
                status,
                result,
                ..
            } => self.child_state(flavor, &child_session_id, status, result, turn, out),
            SubagentSessionEvent::Metadata {
                child_session_id,
                status,
                title,
                result,
                ..
            } => {
                if let Some(new_title) = title
                    && let Some(index) = self.by_child(&child_session_id)
                    && self.subagents[index].title.as_deref() != Some(new_title.as_str())
                {
                    self.subagents[index].title = Some(new_title);
                    if status.is_none() {
                        self.emit_live(index, turn, out);
                    }
                }
                if let Some(status) = status {
                    self.child_state(flavor, &child_session_id, status, result, turn, out);
                }
            }
            SubagentSessionEvent::Delegation {
                child_session_id,
                delegation_id,
                ..
            } => {
                let owner = self
                    .subagents
                    .iter()
                    .position(|s| s.native_task_id == delegation_id);
                match owner {
                    Some(index) if self.subagents[index].child_session_id.is_none() => {
                        let (state, had_progress) = self.bind(index, &child_session_id, flavor);
                        if had_progress {
                            self.emit_live(index, turn, out);
                        }
                        if let Some((status, result)) = state {
                            self.child_state(flavor, &child_session_id, status, result, turn, out);
                        }
                    }
                    Some(_) => {}
                    None => {
                        if self.delegations.len() < MAX_PENDING_CHILDREN {
                            self.delegations.insert(delegation_id, child_session_id);
                        }
                    }
                }
            }
        }
    }

    /// An extension said the child session ended (v1 `finishSubagentFromNotice` :4675-4725).
    pub fn finish(
        &mut self,
        flavor: &dyn AcpFlavor,
        child: &str,
        status: TurnItemStatus,
        result: Option<String>,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let Some(index) = self.by_child(child).or_else(|| {
            self.subagents
                .iter()
                .position(|s| s.native_task_id == child)
        }) else {
            return;
        };
        let subagent = &self.subagents[index];
        if !blocks_settlement(subagent.status.clone()) {
            return;
        }
        let update = SubagentUpdate {
            native_task_id: subagent.native_task_id.clone(),
            child_session_id: Some(child.to_owned()),
            prompt: subagent.prompt.clone(),
            title: subagent.title.clone(),
            model: subagent.model.clone(),
            status,
            result,
        };
        self.apply(flavor, update, turn, out);
    }

    /// v1 `extractSubagentEndNotice` (adapter.ts:3775-3797, 4088-4111): a subagent end the agent
    /// announced in injected user text (xAI `Background subagent <id> ... completed`).
    pub fn injected_user_text(
        &mut self,
        flavor: &dyn AcpFlavor,
        text: &str,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        if let Some(notice) = flavor.subagent_end_notice(text) {
            self.finish(
                flavor,
                &notice.child_session_id,
                notice.status,
                None,
                turn,
                out,
            );
        }
    }

    /// v1 `hasAcpDeferredBackgroundWork` (deferredBackground.ts:13-43): a subagent the turn
    /// started still runs.
    pub fn blocks_turn(&self, turn_id: &str) -> bool {
        self.subagents
            .iter()
            .any(|s| s.owner_turn_id == turn_id && blocks_settlement(s.status.clone()))
    }

    /// A message to a child (agy `send_message` from the parent or a peer) wakes it. Its quiet
    /// window starts again, its earlier report no longer stands for what it does next, and an idle
    /// answer counts only from a record line written after the message (review round 2: agy may
    /// take longer than the quiet window to start the new work, and the record's old `DONE` must
    /// not complete a child that is working again).
    ///
    /// A child the idle watch already completed in its still-running turn reopens, as a Codex
    /// child turn reopens its subagent (v1 `reopen`): running again with its old result cleared,
    /// so its card does not say Completed while it works (final review P1).
    pub(super) fn note_woken(
        &mut self,
        flavor: &dyn AcpFlavor,
        recipients: &[String],
        turn: &Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        if recipients.is_empty() {
            return;
        }
        let now = now_ms();
        let active = turn.as_ref().map(|t| t.turn_id);
        let mut reopened = Vec::new();
        for (index, subagent) in self.subagents.iter_mut().enumerate() {
            let Some(child) = subagent.child_session_id.as_deref() else {
                continue;
            };
            if !recipients.iter().any(|r| r.eq_ignore_ascii_case(child)) {
                continue;
            }
            subagent.last_ms = subagent.last_ms.max(now);
            subagent.activity += 1;
            subagent.report = None;
            subagent.idle_floor = Some(flavor.subagent_child_record_len(child).unwrap_or(u64::MAX));
            if subagent.status == TurnItemStatus::Completed
                && !subagent.quiet
                && active == Some(subagent.owner_turn_id.as_str())
            {
                subagent.status = TurnItemStatus::Running;
                subagent.written = None;
                subagent.result = None;
                subagent.messages.clear();
                subagent.assistant_text.clear();
                subagent.live_progress = None;
                subagent.last_live = None;
                reopened.push(index);
            }
        }
        for index in reopened {
            self.publish(index, turn, out);
        }
    }

    /// The child sessions an idle watch ([crate::flavor::SubagentIdleWatch]) checks now: running
    /// subagents of `turn_id` with a known child session whose own wire activity was quiet for
    /// `quiet_ms`, each with its activity count for [Self::child_idle]. None when the turn has
    /// no running subagent with a known child (the watch ends).
    pub fn idle_watch_due(
        &self,
        turn_id: &str,
        now_ms: i64,
        quiet_ms: i64,
    ) -> Option<Vec<(String, u64)>> {
        let mut watched = false;
        let due = self
            .subagents
            .iter()
            .filter(|s| {
                s.owner_turn_id == turn_id && !s.quiet && blocks_settlement(s.status.clone())
            })
            .filter_map(|s| {
                let child = s.child_session_id.as_ref()?;
                watched = true;
                (now_ms.saturating_sub(s.last_ms) >= quiet_ms).then(|| (child.clone(), s.activity))
            })
            .collect();
        watched.then_some(due)
    }

    /// The child's own record shows it idle (agy 1.5 leaves a finished subagent alive and idle and
    /// never says so on the wire): its running subagent completes, with the child's report to its
    /// caller as the result, else the record's last answer. `scrub` takes the session's own
    /// secrets out of the report (the record's answer comes scrubbed).
    ///
    /// The record was read off the lock ([IdleRead]); a read taken before the child's latest
    /// activity, or for another turn, no longer counts (review P1).
    ///
    /// A child whose record says its parent stopped it ends as stopped (`Cancelled`), with its
    /// report to its caller if it sent one: it never wakes again, so a read taken before its
    /// latest activity still holds, and its own transcript (which may end in a line cut off by
    /// the stop) gives no answer and no error.
    pub fn child_idle(
        &mut self,
        flavor: &dyn AcpFlavor,
        read: IdleRead<'_>,
        scrub: &dyn Fn(&str) -> String,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let IdleRead {
            turn_id,
            child,
            seen_activity,
            final_response,
            step_offset,
            stopped,
        } = read;
        let Some(index) = self.by_child(child) else {
            return;
        };
        let subagent = &self.subagents[index];
        if subagent.quiet
            || !blocks_settlement(subagent.status.clone())
            || subagent.owner_turn_id != turn_id
            || (!stopped
                && (subagent.activity != seen_activity
                    || subagent.idle_floor.is_some_and(|floor| step_offset < floor)))
        {
            return;
        }
        // Redacted whole, then cut: a secret across the cut would keep its prefix (final review P1).
        let result = subagent
            .report
            .as_deref()
            .map(|report| {
                cut_text(
                    &scrub(&goat2_secret_redaction::redact_text(report)),
                    REPORT_MAX_UTF16,
                )
                .0
            })
            .or(final_response);
        let update = SubagentUpdate {
            native_task_id: subagent.native_task_id.clone(),
            child_session_id: Some(child.to_owned()),
            prompt: subagent.prompt.clone(),
            title: subagent.title.clone(),
            model: subagent.model.clone(),
            status: if stopped {
                TurnItemStatus::Cancelled
            } else {
                TurnItemStatus::Completed
            },
            result,
        };
        self.apply(flavor, update, turn, out);
    }

    /// The child sessions of `turn_id`'s running subagents, whose records a look measures
    /// ([Self::note_child_record_lengths]).
    pub fn running_children(&self, turn_id: &str) -> Vec<String> {
        self.subagents
            .iter()
            .filter(|s| {
                s.owner_turn_id == turn_id && !s.quiet && blocks_settlement(s.status.clone())
            })
            .filter_map(|s| s.child_session_id.clone())
            .collect()
    }

    /// Record lengths measured off the lock ([AcpFlavor::subagent_child_record_len]) for
    /// `turn_id`'s children: true when the record of a child still running in that turn grew
    /// since its previous measure, so it works even where the wire shows nothing. The first
    /// measure of a child only sets its baseline; a length that could not be told, or one for a
    /// child that finished or belongs to another turn by now, is ignored.
    pub fn note_child_record_lengths(
        &mut self,
        turn_id: &str,
        lengths: &[(String, Option<u64>)],
    ) -> bool {
        let mut grew = false;
        for (child, len) in lengths {
            let Some(len) = *len else {
                continue;
            };
            let Some(subagent) = self.subagents.iter_mut().find(|s| {
                s.child_session_id.as_deref() == Some(child.as_str())
                    && s.owner_turn_id == turn_id
                    && !s.quiet
                    && blocks_settlement(s.status.clone())
            }) else {
                continue;
            };
            grew |= subagent.record_len_seen.is_some_and(|seen| len > seen);
            subagent.record_len_seen = Some(len);
        }
        grew
    }

    /// True while any tracked subagent (including carried-over background subagents after their
    /// parent turn settled) is still non-terminal.
    pub fn has_running(&self) -> bool {
        self.subagents
            .iter()
            .any(|s| !is_terminal(s.status.clone()))
    }

    /// Before the turn's projector finishes: held tools that never became subagents are tools.
    /// The turn's launch ids end with it (v1 `suppressNormalTool` is per turn).
    pub fn release_held_tools(&mut self, projector: &mut TurnProjector) {
        let held = std::mem::take(&mut self.held_tools);
        let launches = std::mem::take(&mut self.launch_tools);
        for (id, tool) in held {
            if !launches.contains(&id) && projector.tool(&id).is_none() {
                projector.observe_tool_call(&tool_json(&tool));
            }
        }
    }

    /// The turn ended. An interrupted or failed turn interrupts its running subagents
    /// (v1 `terminalizeCarryoverSubagents` :4833-4851); after a completed turn they carry over.
    /// `kept_running`: the turn was interrupted after its prompt answered and the agent was left
    /// running (v1 `preserveRuntimeOnSettledInterrupt`, :7874-7900, 6544-6556): its subagents are
    /// written as interrupted with the turn but keep running, and their later ends only update
    /// their status.
    pub fn turn_settled(
        &mut self,
        flavor: &dyn AcpFlavor,
        turn_id: &str,
        completed: bool,
        kept_running: bool,
        out: &mut Vec<EngineEvent>,
    ) {
        if completed {
            // v1 `subagentsIdleOnTurnCompletion` (`AntigravityAdapterV2.ts:257`,
            // `adapter.ts:6394-6407`): flavors whose subagents do not emit explicit completion
            // frames settle remaining running subagents to `Completed` when their turn finishes
            // so host, thread-store, and web UI all observe a terminal status and prune state.
            if flavor.subagents_complete_on_turn_completion() {
                for index in 0..self.subagents.len() {
                    if self.subagents[index].owner_turn_id == turn_id
                        && !is_terminal(self.subagents[index].status.clone())
                    {
                        self.subagents[index].status = TurnItemStatus::Completed;
                        self.publish(index, &None, out);
                    }
                }
            }
            self.prune();
            if self.subagents.is_empty() || flavor.subagents_complete_on_turn_completion() {
                self.pending_child.clear();
            }
            return;
        }
        if kept_running {
            for index in 0..self.subagents.len() {
                let subagent = &self.subagents[index];
                if subagent.owner_turn_id != turn_id || is_terminal(subagent.status.clone()) {
                    continue;
                }
                let mut item = self.item(subagent, true);
                item.status = TurnItemStatus::Interrupted;
                out.push(EngineEvent::ItemCompleted {
                    turn_id: turn_id.to_owned(),
                    item: Box::new(item),
                    locator: None,
                });
                self.subagents[index].written = Some(TurnItemStatus::Interrupted);
                self.subagents[index].quiet = true;
            }
            self.prune();
            if self.subagents.is_empty() {
                self.pending_child.clear();
            }
            return;
        }
        self.interrupt_where(|s| s.owner_turn_id == turn_id, out);
        self.prune();
        if self.subagents.is_empty() {
            self.pending_child.clear();
        }
    }

    /// The agent process ended: every subagent still running is interrupted.
    pub fn exited(&mut self, out: &mut Vec<EngineEvent>) {
        self.interrupt_all(out);
    }

    /// Interrupt every non-terminal subagent (including carryover subagents from earlier turns)
    /// and clear all pending child/delegation/held-tool buffers (T3Code #49409).
    pub fn interrupt_all(&mut self, out: &mut Vec<EngineEvent>) {
        self.interrupt_where(|_| true, out);
        self.prune();
        self.pending_child.clear();
        self.child_states.clear();
        self.delegations.clear();
        self.held_tools.clear();
        self.launch_tools.clear();
    }

    fn interrupt_where(&mut self, matches: impl Fn(&Subagent) -> bool, out: &mut Vec<EngineEvent>) {
        for index in 0..self.subagents.len() {
            if matches(&self.subagents[index]) && !is_terminal(self.subagents[index].status.clone())
            {
                self.subagents[index].status = TurnItemStatus::Interrupted;
                self.publish(index, &None, out);
            }
        }
    }
}
