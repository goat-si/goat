//! Where a prompt boundary (a steer, or the clean end of the prompt it superseded) may cut the text
//! the agent is streaming (live QA #3).
//!
//! Neither moment says the agent stopped writing: agy answers the running prompt as soon as a steer
//! arrives and goes on with the same model step. The step's own end (`usage_update`) does, so on
//! a flavor that reports it ([crate::flavor::AcpFlavor::reply_ends_with_usage_update]) text that can
//! still continue stays open until then. Other agents give no later signal, so their open text
//! closes at the boundary: the answer to the steer would otherwise join it.

use std::collections::HashSet;

use goat2_contracts::AssistantMessagePhase;
use goat2_engine_api::EngineEvent;

use super::TurnProjector;

/// Characters that may close a sentence after its final mark: quotes, brackets, emphasis.
const CLOSERS: &[char] = &[
    '"', '\'', ')', ']', '}', '*', '_', '~', '`', '”', '’', '»', '」', '』', '）', '】', '》',
];

impl TurnProjector {
    /// Close open segments at a prompt boundary (before dispatching a mid-turn steer or when a
    /// superseded prompt ends cleanly), unless that would cut text the agent is still writing: then
    /// the segment stays open, takes the rest of its step, and ends with it
    /// ([Self::close_reply_at_step_end]) or at the next tool, thought or message.
    /// Pre-tool commentary closed earlier stays unphased; an open completed reply with no running
    /// tools and no unfinished markdown construct is stamped `FinalAnswer` so timeline folding keeps
    /// it visible above the steer.
    pub fn close_segments_for_prompt_boundary(
        &mut self,
        ignored_tools: &HashSet<String>,
        out: &mut Vec<EngineEvent>,
    ) {
        if self.boundary_cuts_open_text() {
            self.boundary_pending = true;
            return;
        }
        self.close_reasoning(out);
        let phase = self
            .open_reply_finished(ignored_tools)
            .then_some(AssistantMessagePhase::FinalAnswer);
        self.close_assistant_with_phase(phase, out);
    }

    /// At the end of a model step (ACP `usage_update`) in a steered turn: when the step ended on
    /// its reply (assistant text after its last tool call) and that reply is finished, close it as
    /// `FinalAnswer` so the next step (the answer to a steer, a wakeup tool) cannot merge into it
    /// or close it unphased. Text a prompt boundary left open ends here in any case.
    pub fn close_reply_at_step_end(
        &mut self,
        ignored_tools: &HashSet<String>,
        out: &mut Vec<EngineEvent>,
    ) {
        let finished = self.reply_ends_in_text && self.open_reply_finished(ignored_tools);
        if !finished && !self.boundary_pending {
            return;
        }
        self.close_reasoning(out);
        let phase = finished.then_some(AssistantMessagePhase::FinalAnswer);
        self.close_assistant_with_phase(phase, out);
    }

    /// A `usage_update` was projected: whether it ended the model step that wrote the open text.
    pub(super) fn note_usage_update(&mut self) {
        self.step_ended = self.usage_update_ends_steps();
    }

    fn usage_update_ends_steps(&self) -> bool {
        self.hooks
            .as_ref()
            .is_some_and(|hooks| hooks.0.reply_ends_with_usage_update())
    }

    /// The agent is still in the step that writes the open text, and the text can go on from here.
    fn boundary_cuts_open_text(&self) -> bool {
        if self.step_ended || !self.usage_update_ends_steps() {
            return false;
        }
        self.assistant
            .as_ref()
            .or(self.reasoning.as_ref())
            .is_some_and(|segment| {
                self.text_withheld
                    || segment.held.is_some()
                    || segment.scan.unfinished()
                    || !ends_a_sentence(&segment.text)
            })
    }
}

/// Whether streamed text is complete as it stands: it ends right at a sentence's final mark, outside
/// a list. Doubtful text counts as unfinished, because it then only waits for its step to end.
fn ends_a_sentence(text: &str) -> bool {
    // A finished reply ends at its last word: whitespace after it means more is being written.
    if text.ends_with(char::is_whitespace) || in_list(text) {
        return false;
    }
    let text = text.trim_end_matches(CLOSERS);
    match text.chars().next_back() {
        Some('。' | '！' | '？' | '!' | '?') => true,
        Some('.') => {
            let word = text.split_whitespace().next_back().unwrap_or_default();
            let word = &word[..word.len() - 1];
            // Not the middle of a number, a version, a path, a file name or an ellipsis.
            !word.is_empty()
                && !word.ends_with(|c: char| c.is_ascii_digit())
                && !word.contains(['.', '/', '\\', '_', ':', '@', '='])
        }
        _ => false,
    }
}

/// The last paragraph of `text` is a list item or an indented continuation of one.
fn in_list(text: &str) -> bool {
    text.lines()
        .rev()
        .take_while(|line| !line.trim().is_empty())
        .any(|line| line.starts_with("  ") || line.starts_with('\t') || starts_list_item(line))
}

fn starts_list_item(line: &str) -> bool {
    let line = line.trim_start();
    let rest = match line.strip_prefix(['-', '*', '+']) {
        Some(rest) => rest,
        None => {
            let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            match line[digits..].strip_prefix(['.', ')']) {
                Some(rest) if digits > 0 => rest,
                _ => return false,
            }
        }
    };
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}
