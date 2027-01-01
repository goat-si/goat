use super::*;

pub(super) async fn observe(host: &Host, seen: Seen) {
    let (thread, run) = match seen {
        Seen::Message { run, text, .. } => {
            let mut guards = guards(host);
            if let Some(state) = guards.runs.get_mut(&run)
                && !state.first_settled
                && state.first_message.is_none()
            {
                // An engine's own directive line is not the session speaking.
                let text = goat2_contracts::leaf_directives::strip_leaf_directives(&text, false);
                if let Some(reply) = visible_bot_reply(&text) {
                    state.first_message = Some(reply.trim().to_owned());
                }
            }
            return;
        }
        Seen::Work { thread, run } => (thread, run),
        Seen::Cancelled { inputs } => {
            let mut guards = guards(host);
            for input in &inputs {
                forget_cancelled(host, &mut guards, input);
            }
            return;
        }
    };
    let sealed = {
        let guards = guards(host);
        guards
            .runs
            .get(&run)
            .filter(|s| !s.first_settled)
            .and_then(|s| s.first_message.clone())
    };
    let Some(text) = sealed else {
        return;
    };
    // Under the thread's fence, as goat_send_to_user and the 55 s line write theirs.
    let fence = host.fence_lock(&thread);
    let _fenced = fence.lock().await;
    session_first(host, &thread, &run, text);
}

/// v1 commit(source session): the oldest message of the run still owed a receipt gets the
/// session's first line. Written under the guards lock, like [commit].
fn session_first(host: &Host, thread: &ThreadId, run: &RunId, text: String) {
    let mut guards = guards(host);
    let Guards { pending, runs, .. } = &mut *guards;
    let Some(state) = runs.get_mut(run) else {
        return;
    };
    if state.first_settled {
        return;
    }
    state.first_settled = true;
    state.first_message = None;
    let Some(input) = state
        .inputs
        .iter()
        .find(|i| pending.get(*i).is_some_and(Pending::owes_receipt))
        .cloned()
    else {
        return;
    };
    let event = LogEvent::UserNotified(UserNotified {
        work: None,
        stall: None,
        webhook: None,
        run_id: Some(run.clone()),
        kind: NotifyKind::Ack,
        text: text.clone(),
        source: Some(Source::Session.wire()),
    });
    if let Err(err) = host.append(thread, vec![event]) {
        tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "session's first line not written");
        state.first_settled = false;
        state.first_message = Some(text);
        return;
    }
    state.acks += 1;
    state.ack = Some(text);
    if let Some(p) = pending.get_mut(&input) {
        p.receipt = Some(Source::Session);
    }
    cover_run(pending, &state.inputs);
}

/// v1 sessionProgress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Answering,
    Composing,
    /// The kinds of work done so far, each once, newest last.
    Working(Vec<Step>),
    Queued,
}

/// A kind of work toward the answer (v1 workStep without its raw text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Checks,
    Lookups,
    WebSearch,
    FileSearch,
    FileChange,
    Helper,
    /// Work handed to a worker (task.create / thread.start).
    Delegated,
}

/// Whether a tool call hands work to a worker: `goat_call` naming `task.create` or
/// `thread.start` (the only part of its input the log keeps), or the listed tool itself under any
/// server prefix.
fn delegates(tool_name: Option<&str>, input: &serde_json::Value) -> bool {
    let path = input.get("path").and_then(serde_json::Value::as_str);
    matches!(path, Some("task.create" | "thread.start"))
        || tool_name.is_some_and(|n| n.ends_with("task_create") || n.ends_with("thread_start"))
}

/// v1 workStep: a finished item that is work toward the answer, as its kind.
pub fn work_step(body: &TurnItemBody) -> Option<Step> {
    Some(match body {
        TurnItemBody::CommandExecution { .. } => Step::Checks,
        TurnItemBody::DynamicTool {
            tool_name, input, ..
        } => {
            if tool_name
                .as_deref()
                .is_some_and(|n| n.ends_with("send_to_user"))
                || input.get("path").and_then(serde_json::Value::as_str) == Some("user.send")
            {
                return None;
            }
            if delegates(tool_name.as_deref(), input) {
                return Some(Step::Delegated);
            }
            Step::Lookups
        }
        TurnItemBody::WebSearch { .. } => Step::WebSearch,
        TurnItemBody::FileSearch { .. } => Step::FileSearch,
        TurnItemBody::FileChange { .. } => Step::FileChange,
        TurnItemBody::Subagent { .. } => Step::Helper,
        _ => return None,
    })
}

/// The 20 s line for a session that has not replied itself (v1 progressSummary, written for the
/// person instead of for a reception model), in English; a message's guard writes it in the
/// person's language ([ReceiptLang]).
pub fn progress_line(progress: &Progress) -> Option<String> {
    ReceiptLang::En.progress_line(progress)
}

/// v1 sessionFinalText: a final message that opens with the ack line sends only what follows.
pub fn final_text(ack: Option<&str>, text: &str) -> String {
    let final_ = text.trim();
    match ack.map(str::trim) {
        Some(line)
            if !line.is_empty()
                && final_.starts_with(line)
                && (final_ == line
                    || (line.ends_with(['.', '!', '?', '…', '。', '！', '？'])
                        && final_[line.len()..].starts_with(char::is_whitespace))) =>
        {
            final_[line.len()..].trim().to_owned()
        }
        _ => final_.to_owned(),
    }
}

fn progress(host: &Host, p: &Pending) -> Progress {
    let Some(run) = &p.run else {
        return Progress::Queued;
    };
    if host.is_streaming(&p.thread) {
        return Progress::Composing;
    }
    let store = host.store();
    let last = store.last_seq(&p.thread).unwrap_or(0);
    let lines = store
        .read_page(&p.thread, last + 1, 400)
        .map(|(l, _)| l)
        .unwrap_or_default();
    let mut steps: Vec<Step> = Vec::new();
    for line in lines {
        let LogEvent::ItemCompleted(done) = line.event else {
            continue;
        };
        if &done.run_id != run || done.item.parent_item_id.is_some() {
            continue;
        }
        match &done.item.body {
            // v1 sessionProgress: any assistant message (commentary too) means it is answering.
            TurnItemBody::AssistantMessage { .. } => return Progress::Answering,
            body => {
                if let Some(step) = work_step(body) {
                    steps.retain(|s| *s != step);
                    steps.push(step);
                }
            }
        }
    }
    if steps.is_empty() {
        return Progress::Composing;
    }
    let skip = steps.len().saturating_sub(STEPS_TOLD);
    Progress::Working(steps.split_off(skip))
}

/// A person's message to a bot was accepted and stands at seq in the log: start its guard.
pub fn watch(host: &Host, thread: &ThreadId, input: &InputId, seq: u64, lang: ReceiptLang) {
    reset_promise_chain(&mut guards(host), thread, input.clone());
    guards(host).pending.insert(
        input.clone(),
        Pending {
            thread: thread.clone(),
            accepted: Instant::now(),
            seq,
            run: None,
            receipt: None,
            covered: false,
            lang,
        },
    );
    let host = host.clone();
    let input = input.clone();
    let tracker = host.clone();
    let task = tokio::spawn(async move { run_guard(host, input).await });
    tracker.track(&task);
}

async fn run_guard(host: Host, input: InputId) {
    let opts = host.options().bot_guards.clone();
    let Some(accepted) = pending_of(&host, &input).map(|p| p.accepted) else {
        return;
    };
    tokio::time::sleep_until((accepted + opts.ack_after).into()).await;
    loop {
        let now = Instant::now();
        if now >= accepted + opts.fixed_after {
            break;
        }
        match check(&host, &input).await {
            Checked::Done => return,
            Checked::Later => {}
        }
        let next = (Instant::now() + opts.check_every).min(accepted + opts.fixed_after);
        tokio::time::sleep_until(next.into()).await;
    }
    fixed(&host, &input).await;
}

fn pending_of(host: &Host, input: &InputId) -> Option<Pending> {
    guards(host).pending.get(input).cloned()
}

pub(super) enum Checked {
    Done,
    Later,
}

/// What [commit] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Committed {
    Written,
    /// The append failed: the guard stays and tries again.
    Failed,
    /// The message moved since the snapshot (its run changed, or it got a receipt, or it is
    /// gone): nothing written, the guard looks again.
    Stale,
    /// The message was cancelled: its guard ends without a line.
    Cancelled,
}

/// Write a host receipt for this message (every message keeps its own timer). Written for a run, it
/// is the receipt of every message that run carries ([cover_run]).
/// The binding is checked and the line written under the guards lock, the same lock a requeue
/// (unbind) and a run's end take, so a line never goes out for a run the message already left:
/// it is written either before the unbind (true then) or not at all.
pub(super) fn commit(
    host: &Host,
    p: &Pending,
    input: &InputId,
    source: Source,
    text: String,
) -> Committed {
    let queued = if p.run.is_none() {
        queued_at(host, &p.thread, input)
    } else {
        None
    };
    commit_at(host, p, input, source, text, queued)
}

// RunStarted precedes bind. The run must belong to another input.
pub(super) fn queued_at(
    host: &Host,
    thread: &ThreadId,
    input: &InputId,
) -> Option<goat2_contracts::ThreadCursor> {
    let (card, fold) = host.store().card_and_fold(thread)?;
    (fold.active_run_id.is_some()
        && !fold.active_run_input_ids.contains(input)
        && fold.queued_inputs.iter().any(|q| &q.input_id == input))
    .then_some(goat2_contracts::ThreadCursor {
        epoch: card.epoch,
        seq: card.applied_seq,
    })
}

pub(super) fn commit_at(
    host: &Host,
    p: &Pending,
    input: &InputId,
    source: Source,
    text: String,
    queued: Option<goat2_contracts::ThreadCursor>,
) -> Committed {
    let mut guards = guards(host);
    if forget_cancelled(host, &mut guards, input) {
        return Committed::Cancelled;
    }
    match guards.pending.get(input) {
        Some(now) if now.owes_receipt() && now.run == p.run => {}
        _ => return Committed::Stale,
    }
    let event = LogEvent::UserNotified(UserNotified {
        work: None,
        stall: None,
        webhook: None,
        run_id: p.run.clone(),
        kind: NotifyKind::Ack,
        text,
        source: Some(source.wire()),
    });
    // Decided under the thread's publication order: a cancel appended first has been published
    // (and noted) by then, so the line never follows the cancel in the log.
    let mut cancelled = false;
    let mut stale = false;
    let appended = host.append_decided(&p.thread, |card| {
        cancelled = is_cancelled(host, input);
        // A steer can remove the input from the queue without changing the active run.
        stale = p.run.is_none()
            && queued
                .as_ref()
                .is_none_or(|at| at.epoch != card.epoch || at.seq != card.applied_seq);
        if cancelled || stale {
            Vec::new()
        } else {
            vec![event.clone()]
        }
    });
    if cancelled {
        forget_cancelled(host, &mut guards, input);
        return Committed::Cancelled;
    }
    let line = match appended {
        Ok(None) if stale => return Committed::Stale,
        Ok(Some(written)) => written.lines.last().map_or(0, |line| line.seq),
        Ok(None) => {
            tracing::warn!(target: "goat2_host_core::bot::guards", thread = %p.thread, "bot receipt not written: thread missing");
            return Committed::Failed;
        }
        Err(err) => {
            tracing::warn!(target: "goat2_host_core::bot::guards", thread = %p.thread, %err, "bot receipt not written");
            return Committed::Failed;
        }
    };
    let Guards {
        pending,
        runs,
        told,
        ..
    } = &mut *guards;
    if let Some(p) = pending.get_mut(input) {
        p.receipt = Some(source);
    }
    if let Some(run) = &p.run {
        told.insert(p.thread.clone(), (run.clone(), line));
        if let Some(state) = runs.get(run) {
            cover_run(pending, &state.inputs);
        }
    }
    Committed::Written
}

/// Test hook: the race a requeue can open (a guard took its snapshot while the message was in
/// a run, then the message was unbound) replayed in that order. True when a line was written.
#[doc(hidden)]
pub fn replay_commit_after_unbind(host: &Host, input: &InputId) -> bool {
    let Some(snapshot) = pending_of(host, input) else {
        return false;
    };
    if let Some(run) = &snapshot.run {
        unbind(host, run, std::slice::from_ref(input));
    }
    commit(host, &snapshot, input, Source::Fallback, "stale".to_owned()) == Committed::Written
}

pub(super) async fn check(host: &Host, input: &InputId) -> Checked {
    let Some(p) = pending_of(host, input) else {
        return Checked::Done;
    };
    if p.receipt.is_some() {
        return Checked::Done;
    }
    // Its steer can still come back to the queue, and then it is owed a receipt again.
    if p.covered {
        return Checked::Later;
    }
    let fence = host.fence_lock(&p.thread);
    let _fenced = fence.lock().await;
    let Some(p) = pending_of(host, input) else {
        return Checked::Done;
    };
    if p.receipt.is_some() {
        return Checked::Done;
    }
    // Its steer can still come back to the queue, and then it is owed a receipt again.
    if p.covered {
        return Checked::Later;
    }
    match p.lang.progress_line(&progress(host, &p)) {
        Some(text) => match commit(host, &p, input, Source::Fallback, text) {
            Committed::Written | Committed::Cancelled => Checked::Done,
            Committed::Failed | Committed::Stale => Checked::Later,
        },
        None => Checked::Later,
    }
}

/// The 55 s line; a failed write is tried again every check interval while the message is still
/// owed a receipt (its run has not ended).
pub(super) async fn fixed(host: &Host, input: &InputId) {
    let every = host.options().bot_guards.check_every;
    loop {
        let Some(p) = pending_of(host, input) else {
            return;
        };
        {
            let fence = host.fence_lock(&p.thread);
            let _fenced = fence.lock().await;
            match pending_of(host, input) {
                Some(p) if p.receipt.is_none() && (p.run.is_none() || p.covered) => {}
                Some(p) if p.receipt.is_none() => {
                    match commit(
                        host,
                        &p,
                        input,
                        Source::Fixed,
                        p.lang.session_working().to_owned(),
                    ) {
                        Committed::Written | Committed::Cancelled => return,
                        // Bound differently now: look again at once.
                        Committed::Stale => continue,
                        Committed::Failed => {}
                    }
                }
                _ => return,
            }
        }
        tokio::time::sleep(every).await;
    }
}
