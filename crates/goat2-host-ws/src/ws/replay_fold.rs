//! Settled-turn folding for fresh replays (`subscribe_thread.foldSettledTurns`, Perf-R3).
//!
//! A fresh replay sends the latest turns whole. With folding on, every settled turn before the
//! latest one keeps what a reader of the conversation needs (the user's input, run start and finish,
//! the checkpoint, approval and question pauses, file changes, child and notice lines, and the
//! answer) and leaves out the work in between: reasoning, command and tool calls with their output,
//! searches, screen cells and the commentary messages between them. Each folded turn gets a
//! [FoldedTurnDigest] naming the seq range those lines lie in, so a client expands it with
//! `read_page`. Nothing in the store changes.

use goat2_contracts::{FoldedTurnDigest, LogEvent, LogLine, RunId, TurnItemBody};

/// A turn's answer shorter than this many characters, with no heading, code, table or list, is
/// thin ("Done.", "Fixed, see above."): the substantive message before it is kept with it.
pub const THIN_ANSWER_CHARS: usize = 260;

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
    let answers: Vec<(usize, &str)> = items
        .iter()
        .filter_map(|(index, body)| match body {
            TurnItemBody::AssistantMessage {
                delivery: None,
                text,
                ..
            } => Some((*index, text.as_str())),
            _ => None,
        })
        .collect();
    let mut keep = Vec::with_capacity(2);
    if let Some((terminal, text)) = answers.last() {
        keep.push(*terminal);
        if is_thin(text) {
            let before = &answers[..answers.len() - 1];
            if let Some((index, _)) = before.iter().rev().find(|(_, text)| !is_thin(text)) {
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
fn is_intermediate(body: &TurnItemBody) -> bool {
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
/// list item.
fn is_thin(text: &str) -> bool {
    let text = text.trim();
    text.chars().count() < THIN_ANSWER_CHARS
        && !text.lines().any(|line| {
            let line = line.trim_start();
            line.starts_with('#')
                || line.starts_with("```")
                || line.starts_with('|')
                || line.starts_with("- ")
                || line.starts_with("* ")
                || line.starts_with("+ ")
                || line
                    .split_once(". ")
                    .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

fn duration_ms(started: &str, finished: &str) -> Option<u64> {
    let parse = goat2_host_engines::engine::time::parse_rfc3339_ms;
    let elapsed = parse(finished)?.checked_sub(parse(started)?)?;
    u64::try_from(elapsed).ok()
}

#[cfg(test)]
#[path = "replay_fold_tests.rs"]
mod tests;
