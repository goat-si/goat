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

use goat2_contracts::SubagentOrigin;

use crate::contract::{
    ItemId, NativeItemRef, NativeRefStrength, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use crate::items::rfc3339_ms;
use crate::protocol::client::TurnStatusWire;
use crate::protocol::server::CollabAgentState;

/// GOAT 2 bound: a subagent's prompt and result are cut to this many characters ("…" last), so
/// its item stays well under the thread log's 64 KiB line limit. v1 kept them whole in its DB.
pub const TEXT_MAX_CHARS: usize = 6_000;
/// GOAT 2 bound on subagents kept per session; the oldest finished one goes first.
const MAX_AGENTS: usize = 256;
/// v1 `pendingSubagentTurns`: child turns seen before their subagent registered. Bounded here.
const MAX_PENDING_THREADS: usize = 64;
const MAX_PENDING_TURNS: usize = 16;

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
        "shutdown" => TurnItemStatus::Cancelled,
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
    prompt: String,
    title: Option<String>,
    status: TurnItemStatus,
    progress: Option<String>,
    result: Option<String>,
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
    nicknames: HashMap<String, String>,
}

impl Subagents {
    /// v1 `registerSubagentThread`: once per child thread (a second spawn or activity of the
    /// same thread only fills a missing prompt or title). Child turns seen earlier apply now.
    pub fn register(&mut self, spawn: Spawn<'_>) -> Option<Emit> {
        if let Some(agent) = self.agents.get_mut(spawn.thread) {
            if agent.prompt.is_empty() && !spawn.prompt.is_empty() {
                agent.prompt = cut(spawn.prompt);
            }
            if agent.title.is_none() {
                agent.title = spawn.title.map(str::to_owned);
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
        self.agents.insert(
            spawn.thread.to_owned(),
            Agent {
                item_id: spawn.item_id,
                origin_turn: spawn.origin_turn.to_owned(),
                ordinal: spawn.ordinal,
                started_ms: spawn.started_ms,
                prompt: cut(spawn.prompt),
                title: self
                    .nicknames
                    .remove(spawn.thread)
                    .or_else(|| spawn.title.map(str::to_owned)),
                status: TurnItemStatus::Running,
                progress: None,
                result: None,
                turns,
                written: None,
                dirty: false,
                stopped: false,
            },
        );
        Some(Emit::Live(spawn.thread.to_owned()))
    }

    pub fn nickname(&mut self, thread: &str, nickname: &str) -> Option<Emit> {
        if nickname.is_empty() {
            return None;
        }
        let Some(agent) = self.agents.get_mut(thread) else {
            if self.nicknames.len() < MAX_PENDING_THREADS {
                self.nicknames
                    .insert(thread.to_owned(), nickname.to_owned());
            }
            return None;
        };
        if agent.title.as_deref() == Some(nickname) {
            return None;
        }
        agent.title = Some(nickname.to_owned());
        agent.dirty = true;
        if is_terminal(&agent.status) {
            Self::finish(thread, agent)
        } else {
            Some(Emit::Live(thread.to_owned()))
        }
    }

    /// A child thread's turn started: it works (again). A finished subagent reopens with its old
    /// result cleared (v1 `reopen`).
    pub fn turn_started(&mut self, thread: &str, turn: &str) -> TurnStart {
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
            if let Some(nickname) = state.agent_nickname.as_deref()
                && let Some(emit) = self.nickname(thread, nickname)
            {
                out.push(emit);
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
    /// stopped before may run again.
    pub fn resume(&mut self, threads: &[String]) {
        for thread in threads {
            if let Some(agent) = self.agents.get_mut(thread) {
                agent.stopped = false;
            }
        }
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
                    prompt: agent.prompt.clone(),
                    progress: agent.progress.clone(),
                    result: agent.result.clone(),
                },
            },
        })
    }
}
