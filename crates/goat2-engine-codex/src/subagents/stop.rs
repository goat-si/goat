//! Stopping the subagents of a turn, or one of them.

use super::{Emit, Subagents, is_terminal};

/// What stopping one subagent takes ([Subagents::stop_one]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopOne {
    /// Its running child turns (thread, turn), to be interrupted; it ends when they report.
    pub interrupts: Vec<(String, String)>,
    /// It ran no turn and ended now.
    pub ended: Option<Emit>,
}

impl Subagents {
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

    /// GOAT stops this one subagent; the turn that started it and its other subagents go on. None
    /// when it is unknown or already ended.
    pub fn stop_one(&mut self, thread: &str) -> Option<StopOne> {
        let agent = self
            .agents
            .get_mut(thread)
            .filter(|a| !is_terminal(&a.status))?;
        agent.stopped = true;
        let mut turns: Vec<String> = agent.turns.iter().cloned().collect();
        turns.sort();
        let ended = if turns.is_empty() {
            self.end(vec![thread.to_owned()]).pop()
        } else {
            None
        };
        Some(StopOne {
            interrupts: turns
                .into_iter()
                .map(|turn| (thread.to_owned(), turn))
                .collect(),
            ended,
        })
    }
}
