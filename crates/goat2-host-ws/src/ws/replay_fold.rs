//! Settled-turn folding for fresh replays (`subscribe_thread.foldSettledTurns`, Perf-R3).
//!
//! A fresh replay sends the latest turns whole. With folding on, every settled turn before the
//! latest one keeps what a reader of the conversation needs (the user's input, run start and finish,
//! the checkpoint, approval and question pauses, file changes, child and notice lines, and the
//! answer) and leaves out the work in between: reasoning, command and tool calls with their output,
//! searches, screen cells and the commentary messages between them. Every reply the engine marked
//! final and every substantive reply without a phase (an answer written before a steer or a
//! wakeup, from an engine that sends no phase) stays too, and so does the message a question
//! still open or answered was about (#6048, #6296). Each folded turn gets a
//! [FoldedTurnDigest] naming the seq range those lines lie in, so a client expands it with
//! `read_page`. Nothing in the store changes.

use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    AssistantMessagePhase, DeliveredAs, DeliveryOutcome, FoldedTurnDigest, LogEvent, LogLine,
    RequestOutcome, RunId, TurnItemBody, is_substantive_assistant_reply_text,
};

/// A turn's answer shorter than this many characters, with no heading, code, table or list, is
/// thin ("Done.", "Fixed, see above."): the substantive message before it is kept with it.
pub const THIN_ANSWER_CHARS: usize = goat2_contracts::THIN_ASSISTANT_REPLY_CHARS;

/// Maximum folded turn digests emitted on `thread_caught_up` (matches `#[schemars(length(max = 50))]`
/// in `crates/goat2-contracts/src/subscribe/host_frame_cards_threads.rs`).
pub(super) const MAX_FOLDED_TURNS: usize = 50;

/// Conservative check for whether a log line contributes a visible row in Bot Chat (mirrors
/// `botChatRows.ts`, `botChatText.ts`, and `GoatBotCleanView.kt`). Used by `scan_fresh_tail` and
/// `fold_settled_turns_for` on `ThreadKind::Bot` threads so hidden internal/watchdog/audit runs
/// do not push real user/bot messages out of the initial replay window.
pub(super) fn is_bot_visible_line(line: &LogLine) -> bool {
    match &line.event {
        LogEvent::InputAccepted(accepted) => {
            matches!(accepted.from, goat2_contracts::InputSource::User)
        }
        LogEvent::UserNotified(notified) => {
            let is_host_notice = notified.kind == goat2_contracts::NotifyKind::Notice
                && matches!(
                    notified.source.as_ref().map(|s| s.as_str()),
                    Some("watchdog" | "routine")
                );
            !is_host_notice
                && goat2_thread_store::fold::silence::visible_bot_reply(&notified.text).is_some()
        }
        LogEvent::RequestOpened(_) | LogEvent::SessionCleared(_) => true,
        LogEvent::ItemCompleted(completed) => match &completed.item.body {
            TurnItemBody::UserMessage {
                created_by,
                creation_source,
                text,
                ..
            } => {
                let trimmed = text.trim_start();
                *created_by == goat2_contracts::Actor::User
                    && *creation_source != goat2_contracts::CreationSource::Provider
                    && !trimmed.starts_with("<remote_reports>")
                    && !trimmed.starts_with("[GOAT watchdog:")
                    && !trimmed.starts_with("[GOAT work queue]")
            }
            TurnItemBody::AssistantMessage {
                phase,
                text,
                attachments,
                ..
            } => {
                !matches!(
                    phase,
                    Some(AssistantMessagePhase::Commentary | AssistantMessagePhase::PartialAnswer)
                ) && (attachments.as_ref().is_some_and(|a| !a.is_empty())
                    || goat2_thread_store::fold::silence::visible_bot_reply(text).is_some())
            }
            TurnItemBody::Error { .. }
            | TurnItemBody::Handoff { .. }
            | TurnItemBody::UserInputRequest { .. }
            | TurnItemBody::ApprovalRequest { .. } => true,
            _ => false,
        },
        _ => false,
    }
}

/// Folds every settled turn of a replay except the latest (see the module docs). A turn runs from
/// its `run.started` line to the next one; it is settled when it holds its own
/// `run.finished` and a `checkpoint` after it. The last turn of the replay, and any
/// turn that is not settled, goes out whole. Only `item.completed` lines of the turn's own run are
/// ever omitted. Returns the kept lines in their order and one digest per turn that omitted lines.
pub fn fold_settled_turns(
    lines: Vec<(LogLine, usize)>,
) -> (Vec<(LogLine, usize)>, Vec<FoldedTurnDigest>) {
    fold_settled_turns_for(lines, false)
}

/// Like [fold_settled_turns], and when `is_bot` is true also folds the latest turn if it is
/// settled (`run.finished` + `checkpoint`) and contains zero bot-chat-visible lines (e.g. a giant
/// background audit/watchdog turn ending in `NO_REPLY`), so it cannot evict earlier visible bot
/// messages from the client's live window. Emits at most [MAX_FOLDED_TURNS] digests.
pub fn fold_settled_turns_for(
    lines: Vec<(LogLine, usize)>,
    is_bot: bool,
) -> (Vec<(LogLine, usize)>, Vec<FoldedTurnDigest>) {
    let starts: Vec<(usize, RunId)> = lines
        .iter()
        .enumerate()
        .filter_map(|(index, (line, _))| match &line.event {
            LogEvent::RunStarted(started) => Some((index, started.run_id.clone())),
            _ => None,
        })
        .collect();
    if starts.is_empty() || (!is_bot && starts.len() < 2) {
        return (lines, Vec::new());
    }
    let questions = QuestionRequests::read(&lines);
    let mut omit = vec![false; lines.len()];
    let mut digests = Vec::new();
    for (turn, window) in starts.windows(2).enumerate() {
        if digests.len() >= MAX_FOLDED_TURNS {
            break;
        }
        let ((start, run), (end, _)) = (&window[0], &window[1]);
        if let Some(digest) = fold_turn(&lines, *start, *end, run, turn, &questions, &mut omit) {
            digests.push(digest);
        }
    }
    if is_bot
        && digests.len() < MAX_FOLDED_TURNS
        && let Some((last_start, last_run)) = starts.last()
        && lines[*last_start..]
            .iter()
            .all(|(line, _)| !is_bot_visible_line(line))
        && let Some(digest) = fold_turn(
            &lines,
            *last_start,
            lines.len(),
            last_run,
            starts.len() - 1,
            &questions,
            &mut omit,
        )
    {
        digests.push(digest);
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

/// Where each request of the replay stands, for the question items that point at one: the clients
/// keep the message before a question that is still open or that a person answered, and fold it
/// once the question closed without an answer (cancel, expired, withdrawn) or when the replay has
/// no line about its request (web `turnFolds.ts` questionKeepsContext, mobile
/// answeredQuestionContextIds). The fold keeps that message here so the clients have it.
#[derive(Default)]
struct QuestionRequests {
    /// The request a `request.opened` names for an item, keyed by the request's run (empty for a
    /// thread-level request) and the item id, as the web's `runId/itemId` key (a host request id
    /// can differ from the engine item's own request id, and item ids can repeat across runs).
    request_by_item: HashMap<(String, String), String>,
    open: HashSet<String>,
    answered: HashSet<String>,
}

impl QuestionRequests {
    fn read(lines: &[(LogLine, usize)]) -> Self {
        let mut requests = Self::default();
        for (line, _) in lines {
            match &line.event {
                LogEvent::RequestOpened(opened) => {
                    let id = opened.request_id.as_str().to_owned();
                    if let Some(item) = &opened.item_id {
                        let run = opened.run_id.as_ref().map_or("", |run| run.as_str());
                        requests
                            .request_by_item
                            .insert((run.to_owned(), item.as_str().to_owned()), id.clone());
                    }
                    requests.open.insert(id);
                }
                LogEvent::RequestResolved(resolved) => {
                    let id = resolved.request_id.as_str().to_owned();
                    requests.open.remove(&id);
                    if resolved.outcome == RequestOutcome::Answered {
                        requests.answered.insert(id);
                    }
                }
                _ => {}
            }
        }
        requests
    }

    /// The question item keeps the message before it: its request is open or answered.
    fn keeps_context(&self, run: &RunId, item_id: &str, request_id: &str) -> bool {
        let by_item = self
            .request_by_item
            .get(&(run.as_str().to_owned(), item_id.to_owned()));
        [Some(request_id), by_item.map(String::as_str)]
            .into_iter()
            .flatten()
            .any(|id| self.answered.contains(id) || self.open.contains(id))
    }
}

/// The message a question that keeps its context was about: the nearest assistant message of the
/// turn's own run before each such question. The walk stops at an earlier question, a user message
/// and a steer the engine accepted into the run, as the clients' walk does (a declined or refused
/// steer shows no message in the timeline, so it splits nothing).
fn question_context(
    lines: &[(LogLine, usize)],
    start: usize,
    end: usize,
    run: &RunId,
    questions: &QuestionRequests,
) -> Vec<usize> {
    let mut kept = Vec::new();
    for index in start..end {
        let LogEvent::ItemCompleted(completed) = &lines[index].0.event else {
            continue;
        };
        let TurnItemBody::UserInputRequest { request_id, .. } = &completed.item.body else {
            continue;
        };
        if &completed.run_id != run
            || !questions.keeps_context(run, completed.item.id.as_str(), request_id.as_str())
        {
            continue;
        }
        for previous in (start..index).rev() {
            match &lines[previous].0.event {
                LogEvent::ItemCompleted(item) if &item.run_id == run => match &item.item.body {
                    TurnItemBody::UserInputRequest { .. } | TurnItemBody::UserMessage { .. } => {
                        break;
                    }
                    TurnItemBody::AssistantMessage { .. } => {
                        kept.push(previous);
                        break;
                    }
                    _ => {}
                },
                LogEvent::InputDelivered(delivered)
                    if &delivered.run_id == run
                        && delivered.delivered_as == DeliveredAs::Steer
                        && delivered.outcome == DeliveryOutcome::Accepted =>
                {
                    break;
                }
                _ => {}
            }
        }
    }
    kept
}

/// Marks the foldable lines of one turn (`lines[start..end]`) and describes them, or `None` when
/// the turn is not settled or has nothing to fold.
fn fold_turn(
    lines: &[(LogLine, usize)],
    start: usize,
    end: usize,
    run: &RunId,
    turn: usize,
    questions: &QuestionRequests,
    omit: &mut [bool],
) -> Option<FoldedTurnDigest> {
    let span = &lines[start..end];
    let finished = span.iter().position(|(line, _)| {
        matches!(&line.event, LogEvent::RunFinished(finished) if &finished.run_id == run)
    })?;
    let bot = span[finished + 1..]
        .iter()
        .find_map(|(line, _)| match &line.event {
            LogEvent::Checkpoint(cp) => Some(cp.card.kind == goat2_contracts::ThreadKind::Bot),
            _ => None,
        })?;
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
        // The client hides a bot's closing control. Its previous visible reply can be
        // short and unphased, so keep it even when it falls below the usual threshold.
        if bot
            && goat2_thread_store::fold::silence::is_no_reply_placeholder(text)
            && let Some((index, _, _)) = answers.iter().rev().skip(1).find(|(_, phase, text)| {
                matches!(phase, None | Some(AssistantMessagePhase::FinalAnswer))
                    && goat2_thread_store::fold::silence::visible_bot_reply(text).is_some()
            })
        {
            keep.push(*index);
        }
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
    // A last message of files alone does not replace the words before it (turnFolds.ts).
    if let Some((_, _, text)) = answers.last()
        && text.trim().is_empty()
        && let Some((index, _, _)) = answers.iter().rev().find(|(_, _, t)| !t.trim().is_empty())
        && items.iter().any(|(at, body)| {
            Some(*at) == answers.last().map(|(last, _, _)| *last)
                && matches!(body, TurnItemBody::AssistantMessage { attachments: Some(files), .. } if !files.is_empty())
        })
    {
        keep.push(*index);
    }
    keep.extend(question_context(lines, start, end, run, questions));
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
    /// Whether this charge tracks a `ThreadKind::Bot` replay (where commentary assistant messages
    /// on settled turns are also folded out).
    is_bot: bool,
    /// Runs of the current window met with `run.finished` and a checkpoint after it.
    settled: Vec<RunId>,
    /// Left-out candidates of the current window: their run and bytes.
    pending: Vec<(RunId, usize)>,
}

impl FoldCharge {
    /// Starts in the window of the checkpoint the scan just passed (the newest line of its window).
    #[cfg(test)]
    pub(super) fn after_checkpoint() -> Self {
        Self::after_checkpoint_for(false)
    }

    pub(super) fn after_checkpoint_for(is_bot: bool) -> Self {
        Self {
            checkpoint_seen: true,
            is_bot,
            ..Self::default()
        }
    }

    /// Bytes of the current window not charged yet: owed if the replay ends inside this window.
    pub(super) fn pending_bytes(&self) -> usize {
        self.pending.iter().map(|(_, bytes)| bytes).sum()
    }

    fn is_omittable(&self, body: &TurnItemBody) -> bool {
        is_intermediate(body)
            || (self.is_bot
                && matches!(
                    body,
                    TurnItemBody::AssistantMessage {
                        delivery: None,
                        phase: Some(
                            AssistantMessagePhase::Commentary
                                | AssistantMessagePhase::PartialAnswer
                        ),
                        ..
                    }
                ))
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
                    && self.is_omittable(&completed.item.body) =>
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
                let is_bot = self.is_bot;
                *self = Self {
                    is_bot,
                    ..Self::default()
                };
                bytes + owed
            }
            _ => bytes,
        }
    }
}

#[cfg(test)]
#[path = "replay_fold_tests.rs"]
mod tests;
