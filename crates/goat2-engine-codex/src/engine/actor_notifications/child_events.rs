use super::*;

impl Actor {
    // ---- native subagents (src/subagents.rs) ----

    /// A subagent's change as events: SubagentUpdate (idle protection and progress), then its
    /// item, running (ItemStarted, live only) or ended (ItemCompleted, stored), in the GOAT turn
    /// that spawned it.
    pub(in crate::engine) fn emit_subagent(&self, emit: crate::subagents::Emit) {
        let frame = crate::subagents::Frame {
            thread_id: &self.spec_thread,
            codex_thread: &self.codex_thread,
            instance: &self.instance,
        };
        let Some(projected) = self.subagents.project(&emit, &frame, now_ms()) else {
            return;
        };
        let progress = match &projected.item.body {
            TurnItemBody::Subagent { progress, .. } => progress.clone(),
            _ => None,
        };
        self.emit(EngineEvent::SubagentUpdate {
            turn_id: Some(projected.origin_turn.clone()),
            subagent_id: projected.subagent_id,
            status: projected.item.status.clone(),
            title: projected.item.title.clone(),
            progress,
            detail: None,
        });
        let turn_id = projected.origin_turn;
        let item = Box::new(projected.item);
        self.emit(match emit {
            crate::subagents::Emit::Live(_) => EngineEvent::ItemStarted { turn_id, item },
            crate::subagents::Emit::Final(_) => EngineEvent::ItemCompleted {
                turn_id,
                item,
                locator: None,
            },
        });
    }

    /// A child thread's turn or item: the subagent it belongs to (v1 child turn contexts).
    pub(in crate::engine) fn on_child_notification(&mut self, notification: Notification) {
        use crate::protocol::server::ThreadItem;
        use crate::subagents::{TurnStart, turn_status};
        match notification {
            Notification::TurnStarted(n) => {
                match self.subagents.turn_started(&n.thread_id, &n.turn.id) {
                    TurnStart::Show(emit) => self.emit_subagent(emit),
                    TurnStart::Interrupt => self.spawn_interrupt_on(&n.thread_id, &n.turn.id),
                    TurnStart::Nothing => {}
                }
            }
            Notification::TurnCompleted(n) => {
                self.forget_file_changes_of(&n.thread_id);
                let status = turn_status(n.turn.status);
                self.subagents.touch(&n.thread_id, now_ms());
                if let Some(emit) = self
                    .subagents
                    .turn_completed(&n.thread_id, &n.turn.id, status)
                {
                    self.emit_subagent(emit);
                }
            }
            // v1 reportSubagentProgress: the child's running command or tool is its row's line.
            Notification::ItemStarted(n) => {
                self.note_file_change(&n);
                let line = match &n.item {
                    ThreadItem::CommandExecution { command, .. } => Some(command.clone()),
                    ThreadItem::McpToolCall { .. } | ThreadItem::DynamicToolCall { .. } => {
                        let ctx = ItemContext {
                            thread_id: &self.spec_thread,
                            codex_thread_id: &n.thread_id,
                            turn_id: &n.turn_id,
                            ordinal: 0,
                            started_at_ms: n.started_at_ms,
                            completed_at_ms: now_ms(),
                            root: Some(self.cwd.as_str()),
                        };
                        items::started_item(&n.item, &ctx).and_then(|item| {
                            item.title.or(match item.body {
                                TurnItemBody::DynamicTool { tool_name, .. } => tool_name,
                                _ => None,
                            })
                        })
                    }
                    _ => None,
                };
                if let Some(line) = line
                    && let Some(emit) = self.subagents.progress(&n.thread_id, &line)
                {
                    self.emit_subagent(emit);
                }
            }
            Notification::ItemCompleted(n) => {
                self.forget_file_change(&n);
                let at_ms = n.completed_at_ms.unwrap_or_else(now_ms);
                match &n.item {
                    // v1 :4825-4840: the child's final answer is the subagent's result; record
                    // commentary and final assistant messages as bounded model steps.
                    ThreadItem::AgentMessage {
                        text,
                        phase,
                        delivery,
                        ..
                    } => {
                        self.subagents
                            .record_model_message(&n.thread_id, text, None, at_ms);
                        if delivery.as_deref() != Some("async")
                            && matches!(phase.as_deref(), None | Some("final_answer"))
                            && let Some(emit) = self.subagents.result(&n.thread_id, text)
                        {
                            self.emit_subagent(emit);
                        }
                    }
                    ThreadItem::CommandExecution {
                        command,
                        exit_code,
                        status,
                        aggregated_output,
                        ..
                    } => {
                        let failed = exit_code.is_some_and(|code| code != 0)
                            || matches!(status.as_deref(), Some("failed" | "error" | "declined"));
                        self.subagents.record_command(
                            &n.thread_id,
                            command,
                            aggregated_output.as_deref(),
                            failed,
                            at_ms,
                        );
                    }
                    ThreadItem::McpToolCall {
                        server,
                        tool,
                        status,
                        error,
                        ..
                    } => {
                        let failed = error.is_some()
                            || matches!(status.as_deref(), Some("failed" | "error"));
                        let name = if server.is_empty() {
                            tool.clone()
                        } else {
                            format!("{server}.{tool}")
                        };
                        self.subagents.record_tool(
                            &n.thread_id,
                            &name,
                            error.as_ref().map(|e| e.message.as_str()),
                            failed,
                            at_ms,
                        );
                    }
                    ThreadItem::DynamicToolCall {
                        tool,
                        namespace,
                        status,
                        success,
                        ..
                    } => {
                        let failed = *success == Some(false)
                            || matches!(status.as_deref(), Some("failed" | "error"));
                        let name = namespace
                            .as_deref()
                            .filter(|ns| !ns.is_empty())
                            .map_or_else(|| tool.clone(), |ns| format!("{ns}.{tool}"));
                        self.subagents
                            .record_tool(&n.thread_id, &name, None, failed, at_ms);
                    }
                    ThreadItem::FileChange {
                        changes, status, ..
                    } => {
                        let failed =
                            matches!(status.as_deref(), Some("failed" | "error" | "declined"));
                        let paths: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
                        self.subagents
                            .record_file_change(&n.thread_id, &paths, failed, at_ms);
                    }
                    // A child's wait or close reports its own children's states (v1 runs
                    // updateSubagentStates for every non-spawn collab item).
                    ThreadItem::CollabAgentToolCall {
                        tool,
                        agents_states,
                        ..
                    } if tool.as_deref() != Some("spawnAgent") => {
                        for emit in self.subagents.states(agents_states) {
                            self.emit_subagent(emit);
                        }
                    }
                    _ => {}
                }
            }
            Notification::ThreadArchived { thread_id } => {
                self.terminals.forget_thread(&thread_id);
                self.subagent_allowances.remove(&thread_id);
                self.forget_file_changes_of(&thread_id);
                if let Some(emit) = self.subagents.archive(&thread_id) {
                    self.emit_subagent(emit);
                }
            }
            Notification::ThreadUnarchived { thread_id } => {
                self.subagents.unarchive(&thread_id);
            }
            Notification::ThreadClosed { thread_id } => {
                self.terminals.forget_thread(&thread_id);
                self.forget_file_changes_of(&thread_id);
            }
            Notification::AutoReviewCompleted(n) if self.subagents.is_known(&n.thread_id) => {
                self.on_review_completed(n);
            }
            Notification::ModelRerouted(n) => {
                self.subagents.set_model(&n.thread_id, &n.to_model);
            }
            // A child thread's status never changes this thread's.
            _ => {}
        }
    }

    /// A child thread ended its turn, was archived or closed: no file change of it runs.
    fn forget_file_changes_of(&mut self, thread_id: &str) {
        let prefix = file_change_key(thread_id, "");
        self.file_change_kinds
            .retain(|key, _| !key.starts_with(&prefix));
    }

    /// This thread's collab tool calls and subagent activity (v1 emitCompletedItem
    /// :4474-4486, :4678-4697). True when the item was one: it is never an item of its own,
    /// the subagent rows stand for it.
    pub(in crate::engine) fn on_subagent_item(
        &mut self,
        n: &crate::protocol::server::ItemNotification,
    ) -> bool {
        use crate::protocol::server::ThreadItem;
        use crate::subagents::Spawn;
        let owned = self.owned.as_ref().is_some_and(|o| o.turn_id == n.turn_id);
        match &n.item {
            ThreadItem::CollabAgentToolCall {
                id,
                tool,
                prompt,
                receiver_thread_ids,
                agents_states,
                ..
            } => {
                // v1 drops the collab items of a turn GOAT stopped.
                if self.stopped_turns.contains(&n.turn_id) {
                    return true;
                }
                let reserved = self
                    .owned
                    .as_mut()
                    .filter(|_| owned)
                    .and_then(|o| o.positions.remove(id));
                if owned && tool.as_deref() == Some("spawnAgent") {
                    // v1 registerSubagentThreads: one subagent per spawned thread, the first in
                    // the place the call took when it started.
                    let started_ms = n
                        .started_at_ms
                        .or(reserved.and_then(|(_, at)| at))
                        .unwrap_or_else(now_ms);
                    let mut first = reserved.map(|(ordinal, _)| ordinal);
                    for thread in receiver_thread_ids {
                        let ordinal = first.take().unwrap_or_else(|| {
                            let owned = self.owned.as_mut().expect("owned turn");
                            owned.ordinal += 1;
                            owned.ordinal - 1
                        });
                        if let Some(emit) = self.subagents.register(Spawn {
                            thread,
                            item_id: format!("{id}:{thread}"),
                            origin_turn: &n.turn_id,
                            ordinal,
                            started_ms,
                            prompt: prompt.as_deref().unwrap_or_default(),
                            title: None,
                        }) {
                            self.emit_subagent(emit);
                        }
                    }
                } else if owned {
                    // New input for a child from a later turn: work a Stop ended may run again.
                    self.subagents.resume(receiver_thread_ids);
                }
                for emit in self.subagents.states(agents_states) {
                    self.emit_subagent(emit);
                }
                true
            }
            ThreadItem::SubAgentActivity {
                id,
                agent_thread_id,
                kind,
                ..
            } => {
                let ended = match kind.as_deref() {
                    Some("started") => {
                        self.register_activity(n);
                        None
                    }
                    Some("interrupted") => Some(TurnItemStatus::Interrupted),
                    Some("completed") => Some(TurnItemStatus::Completed),
                    _ => None,
                };
                if let Some(status) = ended
                    && let Some(emit) = self.subagents.activity_ended(agent_thread_id, status)
                {
                    self.emit_subagent(emit);
                }
                if let Some(o) = self.owned.as_mut().filter(|_| owned) {
                    o.positions.remove(id);
                }
                true
            }
            _ => false,
        }
    }

    /// v1 registerSubagentActivity "started": a subagent named by its path, in the place the
    /// activity took in the GOAT turn that runs.
    pub(in crate::engine) fn register_activity(
        &mut self,
        n: &crate::protocol::server::ItemNotification,
    ) {
        let crate::protocol::server::ThreadItem::SubAgentActivity {
            id,
            agent_path,
            agent_thread_id,
            ..
        } = &n.item
        else {
            return;
        };
        if self.subagents.is_known(agent_thread_id) {
            return;
        }
        let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id) else {
            return;
        };
        let (ordinal, at) = match owned.positions.get(id) {
            Some(&(ordinal, at)) => (ordinal, at),
            None => {
                let ordinal = owned.ordinal;
                owned.ordinal += 1;
                owned
                    .positions
                    .insert(id.clone(), (ordinal, n.started_at_ms));
                (ordinal, n.started_at_ms)
            }
        };
        if let Some(emit) = self.subagents.register(crate::subagents::Spawn {
            thread: agent_thread_id,
            item_id: format!("{id}:{agent_thread_id}"),
            origin_turn: &n.turn_id,
            ordinal,
            started_ms: n.started_at_ms.or(at).unwrap_or_else(now_ms),
            prompt: "",
            title: Some(agent_path),
        }) {
            self.emit_subagent(emit);
        }
    }
}
