//! Settled-turn folding for fresh replays (`subscribe_thread.foldSettledTurns`, Perf-R3).
//!
//! A fresh replay sends the latest turns whole. With folding on, every settled turn before the
//! latest one keeps what a reader of the conversation needs (the user's input, run start and finish,
//! the checkpoint, approval and question pauses, file changes, child and notice lines, and the
//! answer) and leaves out the work in between: reasoning, command and tool calls with their output,
//! searches, screen cells and the commentary messages between them. Every reply the engine marked
//! final and every substantive reply without a phase (an answer written before a steer or a
//! wakeup, from an engine that sends no phase) stays too. Each folded turn gets a
//! [FoldedTurnDigest] naming the seq range those lines lie in, so a client expands it with
//! `read_page`. Nothing in the store changes.

use goat2_contracts::{
    AssistantMessagePhase, FoldedTurnDigest, LogEvent, LogLine, RunId, TurnItemBody,
    is_substantive_assistant_reply_text,
};

/// A turn's answer shorter than this many characters, with no heading, code, table or list, is
/// thin ("Done.", "Fixed, see above."): the substantive message before it is kept with it.
pub const THIN_ANSWER_CHARS: usize = goat2_contracts::THIN_ASSISTANT_REPLY_CHARS;

/// Folds every settled turn of a replay except the latest (see the module docs). A turn runs from
/// its `run.started` line to the next one; it is settled when it holds its own
/// `run.finished` and a `checkpoint` after it. The last turn of the replay, and any
/// turn that is not settled, goes out whole. Only `item.completed` lines of the turn's own run are
/// ever omitted. Returns the kept lines in their order and one digest per turn that omitted lines.
pub fn fold_settled_turns(
    lines: Vec<(LogLine, usize)>,
) -> (Vec<(LogLine, usize)>, Vec<FoldedTurnDigest>) {
    let starts: Vec<(usize, RunId)> = lines
        .iter()
        .enumerate()
        .filter_map(|(index, (line, _))| match &line.event {
            LogEvent::RunStarted(started) => Some((index, started.run_id.clone())),
            _ => None,
        })
        .collect();
    if starts.len() < 2 {
        return (lines, Vec::new());
    }
    let mut omit = vec![false; lines.len()];
    let mut digests = Vec::new();
    for (turn, window) in starts.windows(2).enumerate() {
        let ((start, run), (end, _)) = (&window[0], &window[1]);
        if let Some(digest) = fold_turn(&lines, *start, *end, run, turn, &mut omit) {
            digests.push(digest);
        }
    }
    if digests.is_empty() {
        return (lines, digests);
    }
    let kept = lines
        .into_iter()
        .zip(omit)
        .filter_map(|(line, omitted)| (!omitted).then_some(line))
        .collect();
    (kept, digests)
}

/// Marks the foldable lines of one turn (`lines[start..end]`) and describes them, or `None` when
/// the turn is not settled or has nothing to fold.
fn fold_turn(
    lines: &[(LogLine, usize)],
    start: usize,
    end: usize,
    run: &RunId,
    turn: usize,
    omit: &mut [bool],
) -> Option<FoldedTurnDigest> {
    let span = &lines[start..end];
    let finished = span.iter().position(|(line, _)| {
        matches!(&line.event, LogEvent::RunFinished(finished) if &finished.run_id == run)
    })?;
    span[finished + 1..]
        .iter()
        .any(|(line, _)| matches!(line.event, LogEvent::Checkpoint(_)))
        .then_some(())?;
    // The turn's own items, by index into `lines`.
    let items: Vec<(usize, &TurnItemBody)> = span
        .iter()
        .enumerate()
        .filter_map(|(offset, (line, _))| match &line.event {
            LogEvent::ItemCompleted(completed) if &completed.run_id == run => {
                Some((start + offset, &completed.item.body))
            }
            _ => None,
        })
        .collect();
    // Answers: assistant messages that are not separate mid-turn deliveries (those always stay).
    let answers: Vec<(usize, Option<&AssistantMessagePhase>, &str)> = items
        .iter()
        .filter_map(|(index, body)| match body {
            TurnItemBody::AssistantMessage {
                delivery: None,
                phase,
                text,
                ..
            } => Some((*index, phase.as_ref(), text.as_str())),
            _ => None,
        })
        .collect();
    let commentary = |phase: Option<&AssistantMessagePhase>| {
        phase.is_some_and(|phase| *phase == AssistantMessagePhase::Commentary)
    };
    // Every reply marked final, and every substantive one without a phase, wherever it sits.
    let mut keep: Vec<usize> = answers
        .iter()
        .filter(|(_, phase, text)| match phase {
            Some(phase) => **phase == AssistantMessagePhase::FinalAnswer,
            None => !is_thin(text),
        })
        .map(|(index, _, _)| *index)
        .collect();
    // The last message stays unless it is explicit commentary after an answer already kept (a
    // commentary-only turn still keeps its message).
    if let Some((terminal, phase, text)) = answers.last()
        && (!commentary(*phase) || keep.is_empty())
    {
        keep.push(*terminal);
        if is_thin(text) {
            let before = &answers[..answers.len() - 1];
            if let Some((index, _, _)) = before
                .iter()
                .rev()
                .find(|(_, phase, text)| !commentary(*phase) && !is_thin(text))
            {
                keep.push(*index);
            }
        }
    }
    let mut digest = FoldedTurnDigest {
        turn_index: u32::try_from(turn).unwrap_or(u32::MAX),
        run_id: run.clone(),
        from_seq: u64::MAX,
        to_seq: 0,
        omitted_items: 0,
        omitted_bytes: 0,
        duration_ms: duration_ms(&lines[start].0.at, &span[finished].0.at),
    };
    for (index, body) in items {
        let foldable = match body {
            TurnItemBody::AssistantMessage { delivery: None, .. } => !keep.contains(&index),
            other => is_intermediate(other),
        };
        if !foldable {
            continue;
        }
        let (line, bytes) = &lines[index];
        omit[index] = true;
        digest.from_seq = digest.from_seq.min(line.seq);
        digest.to_seq = digest.to_seq.max(line.seq);
        digest.omitted_items += 1;
        digest.omitted_bytes += *bytes as u64;
    }
    (digest.omitted_items > 0).then_some(digest)
}

/// The work between a turn's input and its answer. Everything else (user messages, plans, todo
/// lists, questions, approvals, file changes, subagents, compactions, handoffs, notices, errors and
/// item types this build does not know) stays.
pub(super) fn is_intermediate(body: &TurnItemBody) -> bool {
    matches!(
        body,
        TurnItemBody::Reasoning { .. }
            | TurnItemBody::CommandExecution { .. }
            | TurnItemBody::DynamicTool { .. }
            | TurnItemBody::WebSearch { .. }
            | TurnItemBody::FileSearch { .. }
            | TurnItemBody::ScreenCell { .. }
            | TurnItemBody::WorkspacePreparation { .. }
    )
}

/// Short and plain: under [THIN_ANSWER_CHARS] characters with no heading, fenced code, table row or
/// list item (the shared rule, [is_substantive_assistant_reply_text]).
fn is_thin(text: &str) -> bool {
    !is_substantive_assistant_reply_text(text)
}

fn duration_ms(started: &str, finished: &str) -> Option<u64> {
    let parse = goat2_host_engines::engine::time::parse_rfc3339_ms;
    let elapsed = parse(finished)?.checked_sub(parse(started)?)?;
    u64::try_from(elapsed).ok()
}

/// Budget bookkeeping for a folded fresh replay's backward scan (`scan_fresh_tail`), so the byte
/// budget pays only for lines that go out. Lines arrive newest first, one turn window (a
/// `run.started` line and everything after it up to the next one) at a time. An `item.completed`
/// that [fold_settled_turns] is sure to leave out costs nothing: an intermediate item (see
/// [is_intermediate]) of a run whose `run.finished`, with a checkpoint after it, sits in the same
/// window. Its bytes stay owed until the window's `run.started` names that run; a window that
/// starts with another run (or never starts in the scan) pays them after all.
#[derive(Debug, Default)]
pub(super) struct FoldCharge {
    /// A checkpoint was met in the current window (newer than the scan position).
    checkpoint_seen: bool,
    /// Runs of the current window met with `run.finished` and a checkpoint after it.
    settled: Vec<RunId>,
    /// Left-out candidates of the current window: their run and bytes.
    pending: Vec<(RunId, usize)>,
}

impl FoldCharge {
    /// Starts in the window of the checkpoint the scan just passed (the newest line of its window).
    pub(super) fn after_checkpoint() -> Self {
        Self {
            checkpoint_seen: true,
            ..Self::default()
        }
    }

    /// Bytes of the current window not charged yet: owed if the replay ends inside this window.
    pub(super) fn pending_bytes(&self) -> usize {
        self.pending.iter().map(|(_, bytes)| bytes).sum()
    }

    /// Notes the next older line and returns the bytes to charge for it now (with, on a
    /// `run.started`, the window's owed bytes of other runs).
    pub(super) fn charge(&mut self, line: &LogLine, bytes: usize) -> usize {
        match &line.event {
            LogEvent::Checkpoint(_) => {
                self.checkpoint_seen = true;
                bytes
            }
            LogEvent::RunFinished(finished) => {
                if self.checkpoint_seen && !self.settled.contains(&finished.run_id) {
                    self.settled.push(finished.run_id.clone());
                }
                bytes
            }
            LogEvent::ItemCompleted(completed)
                if self.settled.contains(&completed.run_id)
                    && is_intermediate(&completed.item.body) =>
            {
                self.pending.push((completed.run_id.clone(), bytes));
                0
            }
            LogEvent::RunStarted(started) => {
                let owed: usize = self
                    .pending
                    .iter()
                    .filter(|(run, _)| *run != started.run_id)
                    .map(|(_, bytes)| bytes)
                    .sum();
                *self = Self::default();
                bytes + owed
            }
            _ => bytes,
        }
    }
}

#[cfg(test)]
#[path = "replay_fold_tests.rs"]
mod tests;
