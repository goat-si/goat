//! Codex native subagents (collab agents), projected as v1 projects them.
//!
//! v1 (`apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts@916b5ccc1b2`):
//! `registerSubagentThreads` / `registerSubagentActivity` / `updateSubagentStates`
//! (:2515-2620), `emitSubagentTaskUpdate` (:1922-1996), `reportSubagentProgress` (:2011-2025),
//! child turns (`emitSubagentProviderTurnStarted` :2027-2110, `rememberSubagentTurnStarted`
//! :2165-2185, child turn end :6030-6045), the child's final answer as the result (:4825-4840),
//! Stop (`codexSubagents.ts` stopped / late turns, #1636 #1643).
//!
//! GOAT 2 has no child thread for a native subagent (`child_thread_id` stays None; the Codex
//! child thread id is the subagent id). A subagent is one `subagent` item in the GOAT turn that
//! spawned it: [Emit::Live] while it works (ItemStarted plus SubagentUpdate, live only) and
//! [Emit::Final] when it ends (ItemCompleted, stored), written again if a later turn of the child
//! reopens it or its result arrives after its end. Only direct children of the session's own
//! thread are tracked; a grandchild (spawned by a child) shows only through its parent.

use std::collections::{BTreeMap, HashMap, HashSet};

use goat2_contracts::{
    SubagentActivity, SubagentOrigin, SubagentStep, SubagentStepKind,
    limits::{
        SUBAGENT_ACTIVITY_MAX_BYTES, SUBAGENT_STEP_TEXT_MAX_UTF16, TOOL_OUTPUT_TRUNCATED_MARKER,
    },
};

use crate::contract::{
    ItemId, NativeItemRef, NativeRefStrength, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use crate::items::rfc3339_ms;
use crate::protocol::client::TurnStatusWire;
use crate::protocol::server::CollabAgentState;

/// GOAT 2 bound: a subagent's prompt and result are cut to this many characters ("…" last), so
/// its item stays well under the thread log's 64 KiB line limit. v1 kept them whole in its DB.
pub const TEXT_MAX_CHARS: usize = 6_000;
/// Bounded step history kept per native subagent (<= `SUBAGENT_ACTIVITY_MAX_STEPS`).
pub const MAX_STEPS: usize = 128;
/// GOAT 2 bound on subagents kept per session; the oldest finished one goes first.
const MAX_AGENTS: usize = 256;
/// v1 `pendingSubagentTurns`: child turns seen before their subagent registered. Bounded here.
const MAX_PENDING_THREADS: usize = 64;
const MAX_PENDING_TURNS: usize = 16;
const MAX_TOOL_NAME_UTF16: usize = 200;
const MAX_MODEL_NAME_UTF16: usize = 200;
const MAX_CHILD_ID_UTF16: usize = 256;
const MAX_TOOLS_PER_STEP: usize = 16;

/// v1 `isOrchestrationV2WorkActive` negated, as ACP's `subagents::is_terminal`.
pub fn is_terminal(status: &TurnItemStatus) -> bool {
    !matches!(status, TurnItemStatus::Running | TurnItemStatus::Pending)
}

/// v1 `updateSubagentStates` statuses (CodexAdapterV2.ts:2597-2606).
pub fn collab_status(status: &str) -> Option<TurnItemStatus> {
    Some(match status {
        "pendingInit" => TurnItemStatus::Pending,
        "running" => TurnItemStatus::Running,
        "interrupted" => TurnItemStatus::Interrupted,
        "completed" => TurnItemStatus::Completed,
        "errored" | "notFound" => TurnItemStatus::Failed,
        "shutdown" | "archived" => TurnItemStatus::Cancelled,
        _ => return None,
    })
}

/// A child turn's end as its subagent's status (v1 child turn terminal status).
pub fn turn_status(status: Option<TurnStatusWire>) -> TurnItemStatus {
    match status {
        Some(TurnStatusWire::Completed) => TurnItemStatus::Completed,
        Some(TurnStatusWire::Interrupted) => TurnItemStatus::Interrupted,
        _ => TurnItemStatus::Failed,
    }
}

fn cut(text: &str) -> String {
    if text.chars().count() <= TEXT_MAX_CHARS {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(TEXT_MAX_CHARS - 1).collect();
    out.push('…');
    out
}

fn valid_contract_name(value: &str, max_utf16: usize) -> bool {
    !value.trim().is_empty()
        && value.encode_utf16().count() <= max_utf16
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn sanitize_one_line_name(raw: &str, max_utf16: usize) -> Option<String> {
    let mut cleaned = String::new();
    let mut utf16 = 0usize;
    let mut last_was_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            ' '
        } else {
            ch
        };
        if mapped.is_whitespace() {
            if cleaned.is_empty() || last_was_space {
                continue;
            }
            if utf16 + 1 > max_utf16 {
                break;
            }
            cleaned.push(' ');
            utf16 += 1;
            last_was_space = true;
        } else {
            let need = mapped.len_utf16();
            if utf16 + need > max_utf16 {
                break;
            }
            cleaned.push(mapped);
            utf16 += need;
            last_was_space = false;
        }
    }
    let trimmed = cleaned.trim().to_owned();
    valid_contract_name(&trimmed, max_utf16).then_some(trimmed)
}

fn cut_step_text(text: &str) -> (String, bool) {
    if text.encode_utf16().count() <= SUBAGENT_STEP_TEXT_MAX_UTF16 {
        return (text.to_owned(), false);
    }
    let marker_utf16 = TOOL_OUTPUT_TRUNCATED_MARKER.encode_utf16().count();
    let budget = SUBAGENT_STEP_TEXT_MAX_UTF16.saturating_sub(marker_utf16);
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = ch.len_utf16();
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str(TOOL_OUTPUT_TRUNCATED_MARKER);
    (out, true)
}

#[derive(Debug, Clone)]
struct RecordedStep {
    kind: SubagentStepKind,
    at_ms: i64,
    model: Option<String>,
    text: Option<String>,
    tools: Vec<String>,
    error: bool,
}

/// What the session sends for a subagent after a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Emit {
    /// It works: ItemStarted (running or pending) and SubagentUpdate.
    Live(String),
    /// It ended (or its stored item changed after it ended): SubagentUpdate and ItemCompleted.
    Final(String),
}

/// What a child turn's start means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnStart {
    Nothing,
    Show(Emit),
    /// Work GOAT stopped started late: interrupt this turn (v1 #1643 `interruptLateTurn`).
    Interrupt,
}

/// A subagent the spawning turn registers.
pub struct Spawn<'a> {
    pub thread: &'a str,
    pub item_id: String,
    pub origin_turn: &'a str,
    pub ordinal: u32,
    pub started_ms: i64,
    pub prompt: &'a str,
    pub title: Option<&'a str>,
}

#[derive(Debug)]
struct Agent {
    item_id: String,
    origin_turn: String,
    ordinal: u32,
    started_ms: i64,
    last_ms: i64,
    prompt: String,
    title: Option<String>,
    model: Option<String>,
    status: TurnItemStatus,
    progress: Option<String>,
    result: Option<String>,
    /// Bounded live activity steps (oldest first, at most `MAX_STEPS`).
    steps: Vec<RecordedStep>,
    truncated: bool,
    /// Child turns running now.
    turns: HashSet<String>,
    /// The status last stored as ItemCompleted, and whether the result changed since.
    written: Option<TurnItemStatus>,
    dirty: bool,
    /// GOAT stopped the turn it works for: a late child turn is interrupted, not shown (v1
    /// `workStopped`); new input from a later turn clears it.
    stopped: bool,
}

/// Where the items go: the GOAT thread, the session's own Codex thread and the instance.
pub struct Frame<'a> {
    pub thread_id: &'a ThreadId,
    pub codex_thread: &'a str,
    pub instance: &'a str,
}

/// A subagent's item and update, built for an [Emit].
pub struct Projected {
    pub origin_turn: String,
    pub subagent_id: String,
    pub item: TurnItem,
}

#[derive(Debug, Default)]
pub struct Subagents {
    agents: HashMap<String, Agent>,
    pending: HashMap<String, Vec<String>>,
    /// Archived child threads that must not be reopened or restored on startup/recovery.
    archived: HashSet<String>,
    /// Current session model inherited by newly spawned native subagents when known.
    default_model: Option<String>,
}

impl Subagents {
    /// Sets the session's active model so newly spawned subagents inherit it unless overridden.
    pub fn set_default_model(&mut self, model: &str) {
        self.default_model = sanitize_one_line_name(model, MAX_MODEL_NAME_UTF16);
    }

    /// Updates a specific subagent's recorded model (e.g. from a child turn/session signal).
    pub fn set_model(&mut self, thread: &str, model: &str) {
        if let Some(agent) = self.agents.get_mut(thread)
            && let Some(clean) = sanitize_one_line_name(model, MAX_MODEL_NAME_UTF16)
        {
            agent.model = Some(clean);
        }
    }

    fn push_step(agent: &mut Agent, step: RecordedStep) {
        agent.last_ms = agent.last_ms.max(step.at_ms);
        if agent.steps.len() >= MAX_STEPS {
            agent.steps.remove(0);
            agent.truncated = true;
        }
        agent.steps.push(step);
    }

    /// v1 `registerSubagentThread`: once per child thread (a second spawn or activity of the
    /// same thread only fills a missing prompt or title). Child turns seen earlier apply now.
    pub fn register(&mut self, spawn: Spawn<'_>) -> Option<Emit> {
        if self.archived.contains(spawn.thread) {
            return None;
        }
        if let Some(agent) = self.agents.get_mut(spawn.thread) {
            if agent.prompt.is_empty() && !spawn.prompt.is_empty() {
                agent.prompt = cut(spawn.prompt);
                let has_input = agent
                    .steps
                    .iter()
                    .any(|step| step.kind == SubagentStepKind::Input);
                if !has_input && !spawn.prompt.trim().is_empty() {
                    let (text, was_cut) = cut_step_text(spawn.prompt);
                    if was_cut {
                        agent.truncated = true;
                    }
                    let step = RecordedStep {
                        kind: SubagentStepKind::Input,
                        at_ms: spawn.started_ms,
                        model: None,
                        text: Some(text),
                        tools: Vec::new(),
                        error: false,
                    };
                    if agent.steps.len() >= MAX_STEPS {
                        agent.truncated = true;
                    } else {
                        agent.steps.insert(0, step);
                    }
                }
            }
            if agent.title.is_none() {
                agent.title = spawn.title.map(str::to_owned);
            }
            if agent.model.is_none() {
                agent.model = self.default_model.clone();
            }
            return None;
        }
        if self.agents.len() >= MAX_AGENTS {
            let oldest = self
                .agents
                .iter()
                .filter(|(_, a)| is_terminal(&a.status))
                .min_by_key(|(_, a)| a.started_ms)
                .map(|(id, _)| id.clone())?;
            self.agents.remove(&oldest);
        }
        let turns: HashSet<String> = self
            .pending
            .remove(spawn.thread)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let mut steps = Vec::new();
        let mut truncated = false;
        if !spawn.prompt.trim().is_empty() {
            let (text, was_cut) = cut_step_text(spawn.prompt);
            truncated |= was_cut;
            steps.push(RecordedStep {
                kind: SubagentStepKind::Input,
                at_ms: spawn.started_ms,
                model: None,
                text: Some(text),
                tools: Vec::new(),
                error: false,
            });
        }
        self.agents.insert(
            spawn.thread.to_owned(),
            Agent {
                item_id: spawn.item_id,
                origin_turn: spawn.origin_turn.to_owned(),
                ordinal: spawn.ordinal,
                started_ms: spawn.started_ms,
                last_ms: spawn.started_ms,
                prompt: cut(spawn.prompt),
                title: spawn.title.map(str::to_owned),
                model: self.default_model.clone(),
                status: TurnItemStatus::Running,
                progress: None,
                result: None,
                steps,
                truncated,
                turns,
                written: None,
                dirty: false,
                stopped: false,
            },
        );
        Some(Emit::Live(spawn.thread.to_owned()))
    }

    /// Records a completed command execution on a known child thread.
    pub fn record_command(
        &mut self,
        thread: &str,
        command: &str,
        output: Option<&str>,
        failed: bool,
        at_ms: i64,
    ) {
        let Some(agent) = self.agents.get_mut(thread) else {
            return;
        };
        let label = sanitize_one_line_name(command, MAX_TOOL_NAME_UTF16)
            .unwrap_or_else(|| "Shell".to_owned());
        let text = output.map(str::trim).filter(|s| !s.is_empty()).map(|s| {
            let (cut_text, was_cut) = cut_step_text(s);
            if was_cut {
                agent.truncated = true;
            }
            cut_text
        });
        Self::push_step(
            agent,
            RecordedStep {
                kind: SubagentStepKind::ToolOutput,
                at_ms,
                model: None,
                text,
                tools: vec![label],
                error: failed,
            },
        );
    }

    /// Records a completed MCP or dynamic tool call on a known child thread.
    pub fn record_tool(
        &mut self,
        thread: &str,
        tool_name: &str,
        summary: Option<&str>,
        failed: bool,
        at_ms: i64,
    ) {
        let Some(agent) = self.agents.get_mut(thread) else {
            return;
        };
        let label = sanitize_one_line_name(tool_name, MAX_TOOL_NAME_UTF16)
            .unwrap_or_else(|| "Tool".to_owned());
        let text = summary.map(str::trim).filter(|s| !s.is_empty()).map(|s| {
            let (cut_text, was_cut) = cut_step_text(s);
            if was_cut {
                agent.truncated = true;
            }
            cut_text
        });
        Self::push_step(
            agent,
            RecordedStep {
                kind: SubagentStepKind::ToolOutput,
                at_ms,
                model: None,
                text,
                tools: vec![label],
                error: failed,
            },
        );
    }

    /// Records a completed file change item on a known child thread.
    pub fn record_file_change(&mut self, thread: &str, paths: &[String], failed: bool, at_ms: i64) {
        let Some(agent) = self.agents.get_mut(thread) else {
            return;
        };
        let joined = paths
            .iter()
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let text = (!joined.is_empty()).then(|| {
            let (cut_text, was_cut) = cut_step_text(&joined);
            if was_cut {
                agent.truncated = true;
            }
            cut_text
        });
        let label = if paths.len() == 1 {
            sanitize_one_line_name(&format!("Edit {}", paths[0]), MAX_TOOL_NAME_UTF16)
                .unwrap_or_else(|| "Edit file".to_owned())
        } else {
            "Edit files".to_owned()
        };
        Self::push_step(
            agent,
            RecordedStep {
                kind: SubagentStepKind::ToolOutput,
                at_ms,
                model: None,
                text,
                tools: vec![label],
                error: failed,
            },
        );
    }

    /// Records model commentary or assistant text on a known child thread.
    pub fn record_model_message(
        &mut self,
        thread: &str,
        text: &str,
        model: Option<&str>,
        at_ms: i64,
    ) {
        let Some(agent) = self.agents.get_mut(thread) else {
            return;
        };
        if let Some(m) = model.and_then(|m| sanitize_one_line_name(m, MAX_MODEL_NAME_UTF16)) {
            agent.model = Some(m);
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            agent.last_ms = agent.last_ms.max(at_ms);
            return;
        }
        let (cut_text, was_cut) = cut_step_text(trimmed);
        if was_cut {
            agent.truncated = true;
        }
        // Avoid duplicating identical consecutive model messages (e.g. commentary echoed as final).
        if agent.steps.last().is_some_and(|last| {
            last.kind == SubagentStepKind::Model && last.text.as_deref() == Some(&cut_text)
        }) {
            agent.last_ms = agent.last_ms.max(at_ms);
            return;
        }
        let step_model = agent.model.clone();
        Self::push_step(
            agent,
            RecordedStep {
                kind: SubagentStepKind::Model,
                at_ms,
                model: step_model,
                text: Some(cut_text),
                tools: Vec::new(),
                error: false,
            },
        );
    }

    /// Updates `last_ms` on a known child thread (used when turns complete or state settles).
    pub fn touch(&mut self, thread: &str, at_ms: i64) {
        if let Some(agent) = self.agents.get_mut(thread) {
            agent.last_ms = agent.last_ms.max(at_ms);
        }
    }

    /// Reply-only subagent detail (`EngineSession::read_subagent_detail`) for `item_id`, redacted
    /// with `scrub` and bounded to the contract's step and byte limits.
    pub fn detail_for_item(
        &self,
        item_id: &str,
        scrub: &dyn Fn(&str) -> String,
    ) -> Option<goat2_engine_api::SubagentDetail> {
        let agent = self.agents.values().find(|a| a.item_id == item_id)?;
        let mut total = 32usize;
        let mut steps = Vec::new();
        let mut truncated = agent.truncated;
        for step in agent.steps.iter().rev() {
            let scrubbed_text = step.text.as_deref().map(|t| {
                let s = scrub(t);
                let (bounded, was_cut) = cut_step_text(&s);
                if was_cut {
                    truncated = true;
                }
                bounded
            });
            let scrubbed_tools: Vec<String> = step
                .tools
                .iter()
                .take(MAX_TOOLS_PER_STEP)
                .filter_map(|t| sanitize_one_line_name(&scrub(t), MAX_TOOL_NAME_UTF16))
                .collect();
            let at = serde_json::from_value(serde_json::Value::String(rfc3339_ms(step.at_ms))).ok();
            let kept = SubagentStep {
                kind: step.kind.clone(),
                at,
                model: step
                    .model
                    .as_deref()
                    .and_then(|m| sanitize_one_line_name(m, MAX_MODEL_NAME_UTF16)),
                text: scrubbed_text,
                tools: (!scrubbed_tools.is_empty()).then_some(scrubbed_tools),
                error: step.error.then_some(true),
            };
            let Ok(bytes) = serde_json::to_vec(&kept) else {
                truncated = true;
                continue;
            };
            if total + bytes.len() + 1 > SUBAGENT_ACTIVITY_MAX_BYTES {
                truncated = true;
                break;
            }
            total += bytes.len() + 1;
            steps.push(kept);
        }
        if steps.len() < agent.steps.len() {
            truncated = true;
        }
        steps.reverse();
        let result = agent.result.as_deref().map(|r| cut(&scrub(r)));
        let duration_ms =
            (agent.last_ms > agent.started_ms).then(|| (agent.last_ms - agent.started_ms) as u64);
        Some(goat2_engine_api::SubagentDetail {
            activity: SubagentActivity { steps, truncated },
            result,
            model: agent
                .model
                .clone()
                .filter(|m| valid_contract_name(m, MAX_MODEL_NAME_UTF16)),
            duration_ms,
        })
    }

    /// A child thread's turn started: it works (again). A finished subagent reopens with its old
    /// result cleared (v1 `reopen`).
    pub fn turn_started(&mut self, thread: &str, turn: &str) -> TurnStart {
        if self.archived.contains(thread) {
            return TurnStart::Nothing;
        }
        let Some(agent) = self.agents.get_mut(thread) else {
            if self.pending.len() < MAX_PENDING_THREADS || self.pending.contains_key(thread) {
                let turns = self.pending.entry(thread.to_owned()).or_default();
                if turns.len() < MAX_PENDING_TURNS && !turns.iter().any(|t| t == turn) {
                    turns.push(turn.to_owned());
                }
            }
            return TurnStart::Nothing;
        };
        agent.turns.insert(turn.to_owned());
        if agent.stopped {
            return TurnStart::Interrupt;
        }
        if agent.status == TurnItemStatus::Running {
            return TurnStart::Nothing;
        }
        if is_terminal(&agent.status) {
            agent.result = None;
            agent.progress = None;
        }
        agent.status = TurnItemStatus::Running;
        TurnStart::Show(Emit::Live(thread.to_owned()))
    }

    /// A child thread's turn ended; with no other turn of it running, the subagent ends with
    /// that turn's status unless it already ended.
    pub fn turn_completed(
        &mut self,
        thread: &str,
        turn: &str,
        status: TurnItemStatus,
    ) -> Option<Emit> {
        let Some(agent) = self.agents.get_mut(thread) else {
            if let Some(turns) = self.pending.get_mut(thread) {
                turns.retain(|t| t != turn);
                if turns.is_empty() {
                    self.pending.remove(thread);
                }
            }
            return None;
        };
        if !agent.turns.remove(turn) || !agent.turns.is_empty() {
            return None;
        }
        if !is_terminal(&agent.status) {
            agent.status = status;
        }
        Self::finish(thread, agent)
    }

    /// v1 `reportSubagentProgress`: the child's newest running tool, while it works.
    pub fn progress(&mut self, thread: &str, line: &str) -> Option<Emit> {
        let agent = self.agents.get_mut(thread)?;
        let line = crate::items::summary_line(line);
        if line.is_empty() || is_terminal(&agent.status) || agent.progress.as_deref() == Some(&line)
        {
            return None;
        }
        agent.progress = Some(line);
        Some(Emit::Live(thread.to_owned()))
    }

    /// The child's final answer is the subagent's result (v1 :4825-4840). Stored at its end; one
    /// that arrives after the end writes the item again.
    pub fn result(&mut self, thread: &str, text: &str) -> Option<Emit> {
        let agent = self.agents.get_mut(thread)?;
        if text.is_empty() {
            return None;
        }
        let text = cut(text);
        if agent.result.as_deref() == Some(&text) {
            return None;
        }
        agent.result = Some(text);
        agent.dirty = true;
        if is_terminal(&agent.status) {
            return Self::finish(thread, agent);
        }
        None
    }

    /// v1 `updateSubagentStates`: a collab tool call's last known states. A finished subagent
    /// keeps its status (only a real turn reopens it, v1 `settled && !reopen`); a message is
    /// its result.
    pub fn states(&mut self, states: &BTreeMap<String, CollabAgentState>) -> Vec<Emit> {
        let mut out = Vec::new();
        for (thread, state) in states {
            if state.status == "archived" {
                out.extend(self.archive(thread));
                continue;
            }
            if self.archived.contains(thread) {
                continue;
            }
            let Some(agent) = self.agents.get_mut(thread) else {
                continue;
            };
            if let Some(message) = state.message.as_deref().filter(|m| !m.is_empty()) {
                let message = cut(message);
                if agent.result.as_deref() != Some(&message) {
                    agent.result = Some(message);
                    agent.dirty = true;
                }
            }
            let Some(status) = collab_status(&state.status) else {
                continue;
            };
            if is_terminal(&agent.status) {
                out.extend(Self::finish(thread, agent));
            } else if is_terminal(&status) {
                agent.status = status;
                out.extend(Self::finish(thread, agent));
            } else if agent.status != status {
                agent.status = status;
                out.push(Emit::Live(thread.clone()));
            }
        }
        out
    }

    /// v1 `registerSubagentActivity` for interrupted / completed.
    pub fn activity_ended(&mut self, thread: &str, status: TurnItemStatus) -> Option<Emit> {
        let agent = self.agents.get_mut(thread)?;
        if !is_terminal(&agent.status) {
            agent.status = status;
        }
        Self::finish(thread, agent)
    }

    /// New input for these children (sendInput and the like from a later GOAT turn): work GOAT
    /// stopped before may run again. Archived children are skipped cleanly.
    pub fn resume(&mut self, threads: &[String]) {
        for thread in threads {
            if self.archived.contains(thread) {
                continue;
            }
            if let Some(agent) = self.agents.get_mut(thread) {
                agent.stopped = false;
            }
        }
    }

    /// Marks a child thread archived so restart/recovery skips restoring or tracking it.
    pub fn archive(&mut self, thread: &str) -> Option<Emit> {
        if self.archived.len() >= MAX_AGENTS && !self.archived.contains(thread) {
            self.archived.clear();
        }
        self.archived.insert(thread.to_owned());
        self.pending.remove(thread);
        let agent = self.agents.get_mut(thread)?;
        agent.turns.clear();
        if !is_terminal(&agent.status) {
            agent.status = TurnItemStatus::Cancelled;
        }
        Self::finish(thread, agent)
    }

    pub fn unarchive(&mut self, thread: &str) {
        self.archived.remove(thread);
    }

    pub fn is_archived(&self, thread: &str) -> bool {
        self.archived.contains(thread)
    }

    /// GOAT stops `origin_turn`: its working subagents are stopped, and their running child
    /// turns (thread, turn) are to be interrupted too (v1 Stop interrupts descendants).
    pub fn stop(&mut self, origin_turn: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (thread, agent) in &mut self.agents {
            if agent.origin_turn == origin_turn && !is_terminal(&agent.status) {
                agent.stopped = true;
                out.extend(agent.turns.iter().map(|t| (thread.clone(), t.clone())));
            }
        }
        out.sort();
        out
    }

    /// The stopped turn ended: its stopped subagents with no turn running end interrupted (v1
    /// `endSweptSubagent`); the others end when their interrupted turns report.
    pub fn sweep(&mut self, origin_turn: &str) -> Vec<Emit> {
        let mut threads: Vec<&String> = self
            .agents
            .iter()
            .filter(|(_, a)| {
                a.origin_turn == origin_turn
                    && a.stopped
                    && a.turns.is_empty()
                    && !is_terminal(&a.status)
            })
            .map(|(t, _)| t)
            .collect();
        threads.sort();
        let threads: Vec<String> = threads.into_iter().cloned().collect();
        self.end(threads)
    }

    /// The process ends: every working subagent ends interrupted.
    pub fn end_all(&mut self) -> Vec<Emit> {
        let mut threads: Vec<String> = self
            .agents
            .iter()
            .filter(|(_, a)| !is_terminal(&a.status))
            .map(|(t, _)| t.clone())
            .collect();
        threads.sort();
        self.end(threads)
    }

    fn end(&mut self, threads: Vec<String>) -> Vec<Emit> {
        let mut out = Vec::new();
        for thread in threads {
            if let Some(agent) = self.agents.get_mut(&thread) {
                agent.status = TurnItemStatus::Interrupted;
                agent.turns.clear();
                out.extend(Self::finish(&thread, agent));
            }
        }
        out
    }

    /// Some subagent still works: the process must stay (v1 keeps background subagents alive).
    pub fn any_active(&self) -> bool {
        self.agents.values().any(|a| !is_terminal(&a.status))
    }

    pub fn is_known(&self, thread: &str) -> bool {
        self.agents.contains_key(thread)
    }

    fn finish(thread: &str, agent: &mut Agent) -> Option<Emit> {
        if !is_terminal(&agent.status)
            || (agent.written.as_ref() == Some(&agent.status) && !agent.dirty)
        {
            return None;
        }
        agent.written = Some(agent.status.clone());
        agent.dirty = false;
        Some(Emit::Final(thread.to_owned()))
    }

    /// The item and update an [Emit] stands for (v1 `emitSubagentTaskUpdate`'s turn item).
    pub fn project(&self, emit: &Emit, frame: &Frame<'_>, now_ms: i64) -> Option<Projected> {
        let thread = match emit {
            Emit::Live(t) | Emit::Final(t) => t,
        };
        let agent = self.agents.get(thread)?;
        let timestamp = rfc3339_ms(now_ms);
        let terminal = is_terminal(&agent.status);
        let end_ms = if terminal {
            agent.last_ms.max(now_ms)
        } else {
            agent.last_ms
        };
        let duration_ms = (end_ms > agent.started_ms).then(|| (end_ms - agent.started_ms) as u64);
        Some(Projected {
            origin_turn: agent.origin_turn.clone(),
            subagent_id: thread.clone(),
            item: TurnItem {
                id: ItemId::from(agent.item_id.as_str()),
                thread_id: frame.thread_id.clone(),
                run_id: None,
                provider_thread_id: Some(frame.codex_thread.to_owned()),
                provider_turn_id: Some(agent.origin_turn.clone()),
                native_item_ref: Some(NativeItemRef {
                    driver: "codex".into(),
                    native_id: Some(agent.item_id.clone()),
                    strength: NativeRefStrength::Strong,
                    fingerprint: None,
                    ordinal: None,
                    auto_review: None,
                }),
                parent_item_id: None,
                ordinal: agent.ordinal,
                status: agent.status.clone(),
                title: agent.title.clone(),
                started_at: Some(rfc3339_ms(agent.started_ms)),
                completed_at: terminal.then(|| timestamp.clone()),
                updated_at: timestamp,
                body: TurnItemBody::Subagent {
                    subagent_id: thread.clone(),
                    origin: SubagentOrigin::ProviderNative,
                    driver: "codex".into(),
                    provider_instance_id: frame.instance.to_owned(),
                    child_thread_id: None,
                    child_session_id: valid_contract_name(thread, MAX_CHILD_ID_UTF16)
                        .then(|| thread.clone()),
                    model: agent
                        .model
                        .clone()
                        .filter(|m| valid_contract_name(m, MAX_MODEL_NAME_UTF16)),
                    duration_ms,
                    prompt: agent.prompt.clone(),
                    progress: agent.progress.clone(),
                    result: agent.result.clone(),
                },
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn<'a>(thread: &'a str, prompt: &'a str) -> Spawn<'a> {
        Spawn {
            thread,
            item_id: format!("call:{thread}"),
            origin_turn: "turn-1",
            ordinal: 1,
            started_ms: 1_795_953_000_000,
            prompt,
            title: Some("Explorer"),
        }
    }

    #[test]
    fn records_steps_model_child_session_duration_and_redacts_detail() {
        let mut s = Subagents::default();
        s.set_default_model("gpt-5.4");
        let live = s.register(spawn("child-1", "Inspect crate")).unwrap();
        s.record_command(
            "child-1",
            "rg -n foo src/",
            Some("token=secret-tok-123\nsrc/lib.rs:10"),
            false,
            1_795_953_002_000,
        );
        s.record_tool(
            "child-1",
            "mcp.read_file",
            Some("Read Cargo.toml"),
            false,
            1_795_953_003_000,
        );
        s.record_file_change("child-1", &["src/lib.rs".into()], false, 1_795_953_004_000);
        s.record_model_message(
            "child-1",
            "Found the root cause in src/lib.rs.",
            None,
            1_795_953_005_000,
        );
        let _ = s.result("child-1", "Fixed with secret-tok-123");

        let thread_id = ThreadId::new("t-1");
        let frame = Frame {
            thread_id: &thread_id,
            codex_thread: "parent-1",
            instance: "codex",
        };
        let projected = s.project(&live, &frame, 1_795_953_005_000).unwrap();
        match projected.item.body {
            TurnItemBody::Subagent {
                child_session_id,
                model,
                duration_ms,
                ..
            } => {
                assert_eq!(child_session_id.as_deref(), Some("child-1"));
                assert_eq!(model.as_deref(), Some("gpt-5.4"));
                assert_eq!(duration_ms, Some(5_000));
            }
            other => panic!("{other:?}"),
        }

        let detail = s
            .detail_for_item("call:child-1", &|text| {
                text.replace("secret-tok-123", "[REDACTED]")
            })
            .expect("detail");
        assert_eq!(detail.model.as_deref(), Some("gpt-5.4"));
        assert_eq!(detail.duration_ms, Some(5_000));
        assert_eq!(detail.result.as_deref(), Some("Fixed with [REDACTED]"));
        assert!(!detail.activity.truncated);
        assert_eq!(detail.activity.steps.len(), 5);
        assert_eq!(detail.activity.steps[0].kind, SubagentStepKind::Input);
        assert_eq!(detail.activity.steps[1].kind, SubagentStepKind::ToolOutput);
        assert!(
            detail.activity.steps[1]
                .text
                .as_deref()
                .unwrap()
                .contains("[REDACTED]")
        );
        assert_eq!(detail.activity.steps[4].kind, SubagentStepKind::Model);
        assert!(s.detail_for_item("unknown", &|t| t.to_owned()).is_none());
    }

    #[test]
    fn bounds_steps_to_max_steps_and_marks_truncated() {
        let mut s = Subagents::default();
        s.register(spawn("child-2", "Big task"));
        for i in 0..(MAX_STEPS + 10) {
            s.record_tool(
                "child-2",
                &format!("tool_{i}"),
                Some(&format!("output {i}")),
                false,
                1_795_953_000_000 + (i as i64 + 1) * 100,
            );
        }
        let detail = s
            .detail_for_item("call:child-2", &|t| t.to_owned())
            .expect("detail");
        assert!(detail.activity.truncated);
        assert_eq!(detail.activity.steps.len(), MAX_STEPS);
        assert_eq!(
            detail.activity.steps.last().unwrap().tools.as_deref(),
            Some(&[format!("tool_{}", MAX_STEPS + 9)][..])
        );
    }
}
