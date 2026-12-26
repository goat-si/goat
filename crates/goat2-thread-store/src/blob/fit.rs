//! Making one event fit its log line (#7241). An engine can put any amount of text on an item or a
//! request; the line then keeps the start and the end of each long text around a marker that says
//! how much is missing, and the first entries of each long list. An item cut this way is kept
//! whole in a blob of its own ([ItemCompleted::full_item]).
//!
//! Never cut: ids, statuses, decisions, an option's answer value, and a person's input
//! (input.accepted, input.changed), which is refused instead. The matches over the event and item
//! kinds are exhaustive, so a new kind has to decide here.

use super::*;
use goat2_contracts::text::CUT_MARK;

/// Room on an item's line for what is added after it is measured: seq, time and blob references.
const LINE_ROOM: usize = 2048;
/// The most an item takes on its line.
pub(super) const ITEM_MAX: usize = BLOB_THRESHOLD_BYTES - LINE_ROOM;

/// How much one try keeps.
#[derive(Clone, Copy)]
struct Keep {
    /// Bytes of each text.
    text: usize,
    /// Entries of each list.
    entries: usize,
    /// Bytes of a tool input's JSON; one still over it once cut is kept as cut JSON text.
    value: usize,
    /// Run the secret rules over each text instead of cutting it.
    redact: bool,
}

/// The secret rules read each text whole before any cut: a cut through a secret would leave a
/// part no rule knows.
const REDACT: Keep = Keep {
    text: usize::MAX,
    entries: usize::MAX,
    value: usize::MAX,
    redact: true,
};

impl Keep {
    const fn cut(text: usize, entries: usize) -> Self {
        Self {
            text,
            entries,
            value: ITEM_MAX / 2,
            redact: false,
        }
    }
}

/// Tried in order, each from the original, until the event fits.
const TRIES: [Keep; 6] = [
    Keep::cut(16 * 1024, 512),
    Keep::cut(8 * 1024, 256),
    Keep::cut(2 * 1024, 64),
    Keep::cut(512, 16),
    Keep::cut(128, 4),
    Keep::cut(32, 1),
];

/// The most a whole item keeps in its blob: a reader loads it at once.
const FULL_ITEM_MAX: usize = 16 * 1024 * 1024;

/// Cut the item so that it takes at most [ITEM_MAX] bytes on its line, and return the whole item
/// as JSON. Err only when what is never cut (its ids) is already too long.
pub(super) fn fit_item(item: &mut ItemCompleted) -> Result<String> {
    cut_item(&mut item.item, REDACT);
    let mut whole = item.item.clone();
    bound_item(&mut whole, FULL_ITEM_MAX);
    let full = serde_json::to_string(&whole)?;
    drop(whole);
    for keep in TRIES {
        let mut cut = item.clone();
        cut_item(&mut cut.item, keep);
        if encoded_len(&cut)? <= ITEM_MAX {
            *item = cut;
            return Ok(full);
        }
    }
    Err(StoreError::PayloadTooLarge(format!(
        "{} item is {} bytes and cannot be cut to fit",
        item.item.body.type_tag(),
        full.len()
    )))
}

/// Cut a hydrated item's texts and lists so that it takes at most max bytes as JSON (a reply to a
/// client). An item that fits, or that cannot be cut that far, stays as it is.
pub fn bound_item(item: &mut TurnItem, max: usize) {
    if encoded_len(item).is_ok_and(|size| size <= max) {
        return;
    }
    // A tool input keeps its shape unless no cut of its strings is enough.
    let whole = usize::MAX;
    for (text, value) in [
        (max / 2, whole),
        (max / 8, whole),
        (max / 32, whole),
        (max / 8, max / 2),
    ] {
        let mut cut = item.clone();
        let keep = Keep {
            value,
            ..Keep::cut(text, usize::MAX)
        };
        cut_item(&mut cut, keep);
        if encoded_len(&cut).is_ok_and(|size| size <= max) {
            *item = cut;
            return;
        }
    }
}

/// Cut an event other than item.completed so that it takes at most [BLOB_THRESHOLD_BYTES]. Err when
/// it is still larger: a person's input, or a command's own data, which its sender must shorten.
pub(crate) fn fit_event(event: &mut LogEvent) -> Result<()> {
    if let LogEvent::RequestOpened(e) = event
        && let Some(context) = &mut e.context
    {
        *context = goat2_contracts::text::clamp_chars(
            context,
            goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS,
        );
    }
    let size = encoded_len(event).map_err(|e| {
        // Nothing was written: a value past a contract bound is a refused event, not a failure.
        StoreError::InvalidEvent(format!("{} event: {e}", event.type_tag()))
    })?;
    // A checkpoint is the store's own fold snapshot; readers take its size as it is.
    if size <= ITEM_MAX || matches!(event, LogEvent::Checkpoint(_)) {
        return Ok(());
    }
    cut_event(event, REDACT);
    if fit_blocked_args(event)? {
        return Ok(());
    }
    for keep in TRIES {
        let mut cut = event.clone();
        if !cut_event(&mut cut, keep) {
            break;
        }
        if encoded_len(&cut)? <= ITEM_MAX {
            *event = cut;
            return Ok(());
        }
    }
    if size <= BLOB_THRESHOLD_BYTES {
        return Ok(());
    }
    Err(StoreError::PayloadTooLarge(format!(
        "{} event is {size} bytes",
        event.type_tag()
    )))
}

/// Least room worth giving a blocked call's arguments before the rest of its card gives way too.
const BLOCKED_ARGS_MIN: usize = 2 * 1024;

/// Fit an approval of a script's call by its arguments alone, so the card's own words stay whole. True when it fits.
fn fit_blocked_args(event: &mut LogEvent) -> Result<bool> {
    let size = encoded_len(event)?;
    let LogEvent::RequestOpened(e) = event else {
        return Ok(false);
    };
    let Some(args) = (e.code_cell_approval.as_mut()).and_then(|c| c.blocked_args_summary.as_mut())
    else {
        return Ok(size <= ITEM_MAX);
    };
    let room = (encoded_len(args)? + ITEM_MAX).saturating_sub(size);
    if size > ITEM_MAX {
        if room < BLOCKED_ARGS_MIN {
            return Ok(false);
        }
        cut_with_mark(args, room);
    }
    Ok(encoded_len(event)? <= ITEM_MAX)
}

/// Cut text so that it takes at most room bytes as a JSON string, and end it with [CUT_MARK].
fn cut_with_mark(text: &mut String, room: usize) {
    let whole = text.strip_suffix(CUT_MARK).unwrap_or(text);
    let mut left = room.saturating_sub(CUT_MARK.len() + 2);
    let mut end = 0;
    for c in whole.chars() {
        let takes = match c {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            '\0'..='\u{1f}' => 6,
            _ => c.len_utf8(),
        };
        if takes > left {
            break;
        }
        left -= takes;
        end += c.len_utf8();
    }
    *text = format!("{}{CUT_MARK}", &whole[..end]);
}

/// Cut the event's own texts. False for a kind whose content is never cut.
fn cut_event(event: &mut LogEvent, keep: Keep) -> bool {
    match event {
        LogEvent::GoalUpdated(e) => {
            if let Some(goal) = &mut e.goal {
                text(&mut goal.objective, keep);
                opt(&mut goal.last_check, keep);
            }
        }
        LogEvent::ThreadChanged(e) => {
            if let Some(Some(report)) = &mut e.report {
                text(&mut report.summary, keep);
            }
        }
        LogEvent::RequestOpened(e) => {
            opt(&mut e.context, keep);
            for option in e.options.iter_mut().flatten() {
                text(&mut option.label, keep);
                text(&mut option.consequence, keep);
            }
            questions(e.restart_questions.as_mut(), keep);
            if let Some(item) = &mut e.item {
                cut_item(item, keep);
            }
            if let Some(cell) = &mut e.code_cell_approval {
                match &mut cell.blocked_args_summary {
                    Some(args) if !keep.redact && args.len() > keep.text => {
                        cut_with_mark(args, keep.text);
                    }
                    args => opt(args, keep),
                }
            }
        }
        LogEvent::RequestResolved(e) => {
            opt(&mut e.text, keep);
            for (_, answer) in e.answers.iter_mut().flatten() {
                value(answer, keep);
            }
        }
        LogEvent::RunFinished(e) => {
            opt(&mut e.reason, keep);
            if let Some(model) = &mut e.model_unavailable {
                list(&mut model.unsupported_options, keep);
                model.unsupported_options.iter_mut().for_each(|o| text(o, keep));
            }
        }
        LogEvent::ChildStarted(e) => text(&mut e.task, keep),
        LogEvent::ChildReported(e) => text(&mut e.summary, keep),
        LogEvent::UserNotified(e) => text(&mut e.text, keep),
        LogEvent::ItemCompleted(e) => cut_item(&mut e.item, keep),
        // What a person or a command sent: its sender is told, nothing is shortened silently.
        LogEvent::ThreadCreated(_)
        | LogEvent::InputAccepted(_)
        | LogEvent::InputChanged(_)
        | LogEvent::ProviderSwitched(_)
        | LogEvent::BranchSwitched(_)
        // Ids and small values only.
        | LogEvent::InputDelivered(_)
        | LogEvent::InputSteering(_)
        | LogEvent::InputSteerRead(_)
        | LogEvent::RunStarted(_)
        | LogEvent::RunAccepted(_)
        | LogEvent::SessionCleared(_)
        | LogEvent::GoogleWorkspaceData(_)
        | LogEvent::Checkpoint(_) => return false,
    }
    true
}

fn cut_item(item: &mut TurnItem, keep: Keep) {
    opt(&mut item.title, keep);
    match &mut item.body {
        TurnItemBody::UserMessage {
            text: t,
            attachments,
            ..
        } => {
            text(t, keep);
            list(attachments, keep);
        }
        TurnItemBody::AssistantMessage {
            text: t,
            attachments,
            ..
        } => {
            text(t, keep);
            opt_list(attachments, keep);
        }
        TurnItemBody::Reasoning { text: t, .. } => text(t, keep),
        TurnItemBody::ProposedPlan { markdown, .. } => text(markdown, keep),
        TurnItemBody::TodoList {
            steps, explanation, ..
        } => {
            opt(explanation, keep);
            list(steps, keep);
            steps.iter_mut().for_each(|s| text(&mut s.text, keep));
        }
        TurnItemBody::UserInputRequest { questions: q, .. } => questions(Some(q), keep),
        TurnItemBody::ApprovalRequest {
            prompt,
            reason,
            options,
            ..
        } => {
            opt(prompt, keep);
            opt(reason, keep);
            for option in options.iter_mut().flatten() {
                text(&mut option.label, keep);
                opt(&mut option.warning, keep);
            }
        }
        TurnItemBody::FileChange {
            file_name,
            diff_str,
            patch,
            changes,
            ..
        } => {
            text(file_name, keep);
            opt(diff_str, keep);
            opt(patch, keep);
            opt_list(changes, keep);
            for change in changes.iter_mut().flatten() {
                text(&mut change.path, keep);
                opt(&mut change.old_path, keep);
            }
        }
        TurnItemBody::CommandExecution {
            input,
            command_actions,
            output,
            ..
        } => {
            text(input, keep);
            opt(output, keep);
            opt_list(command_actions, keep);
            for action in command_actions.iter_mut().flatten() {
                match action {
                    CommandAction::Read { path } => text(path, keep),
                    CommandAction::List { path } => opt(path, keep),
                    CommandAction::Search { query, path } => {
                        opt(query, keep);
                        opt(path, keep);
                    }
                }
            }
        }
        TurnItemBody::WebSearch { patterns, results } => {
            opt_list(patterns, keep);
            patterns.iter_mut().flatten().for_each(|p| text(p, keep));
            opt_list(results, keep);
            for result in results.iter_mut().flatten() {
                opt(&mut result.title, keep);
                opt(&mut result.url, keep);
                opt(&mut result.snippet, keep);
            }
        }
        TurnItemBody::FileSearch { pattern, results } => {
            opt(pattern, keep);
            opt_list(results, keep);
            for result in results.iter_mut().flatten() {
                text(&mut result.file_name, keep);
                opt(&mut result.preview, keep);
            }
        }
        TurnItemBody::Checkpoint {
            files, files_total, ..
        } => {
            if files.len() > keep.entries && files_total.is_none() {
                let sum = |f: fn(&CheckpointFileSummary) -> u32| {
                    files.iter().map(f).fold(0u32, u32::saturating_add)
                };
                *files_total = Some(goat2_contracts::CheckpointFileTotals {
                    count: u32::try_from(files.len()).unwrap_or(u32::MAX),
                    additions: sum(|f| f.additions),
                    deletions: sum(|f| f.deletions),
                });
            }
            list(files, keep);
            files.iter_mut().for_each(|f| text(&mut f.path, keep));
        }
        TurnItemBody::DynamicTool {
            tool_name,
            input,
            output,
            tool_summary,
            ..
        } => {
            opt(tool_name, keep);
            value(input, keep);
            if let Some(output) = output {
                value(output, keep);
            }
            opt(tool_summary, keep);
        }
        TurnItemBody::Compaction { summary, .. } | TurnItemBody::Handoff { summary, .. } => {
            opt(summary, keep);
        }
        TurnItemBody::SystemNotice { message, .. } => text(message, keep),
        TurnItemBody::Error { failure, .. } => {
            text(&mut failure.message, keep);
            opt(&mut failure.code, keep);
            opt(&mut failure.log, keep);
        }
        TurnItemBody::Subagent {
            prompt,
            progress,
            result,
            ..
        } => {
            text(prompt, keep);
            opt(progress, keep);
            opt(result, keep);
        }
        TurnItemBody::WorkspacePreparation {
            setup_script_approval,
            ..
        } => {
            if let Some(approval) = setup_script_approval {
                text(&mut approval.name, keep);
                text(&mut approval.command, keep);
            }
        }
        // Bounded by their types, or a newer build's item, which is never appended.
        TurnItemBody::ThreadCreated { .. }
        | TurnItemBody::ScreenCell { .. }
        | TurnItemBody::Unknown(_) => {}
    }
}

fn questions(questions: Option<&mut Vec<UserInputQuestion>>, keep: Keep) {
    let Some(questions) = questions else { return };
    list(questions, keep);
    for question in questions {
        text(&mut question.header, keep);
        text(&mut question.question, keep);
        opt(&mut question.initial_answer, keep);
        list(&mut question.options, keep);
        for option in &mut question.options {
            // The label is what the engine gets back when the option has no value of its own.
            if option.value.is_some() {
                text(&mut option.label, keep);
            }
            text(&mut option.description, keep);
            opt(&mut option.preview, keep);
        }
    }
}

fn list<T>(entries: &mut Vec<T>, keep: Keep) {
    entries.truncate(keep.entries);
}

fn opt_list<T>(entries: &mut Option<Vec<T>>, keep: Keep) {
    if let Some(entries) = entries {
        list(entries, keep);
    }
}

fn opt(field: &mut Option<String>, keep: Keep) {
    if let Some(field) = field {
        text(field, keep);
    }
}

fn text(field: &mut String, keep: Keep) {
    if keep.redact {
        redact_string(field);
    } else if let Some(cut) = head_and_tail(field, keep.text) {
        *field = cut;
    }
}

/// The first two thirds and the last third of max bytes of s, on character boundaries, around a
/// marker naming what is left out. None when s is short enough that a cut would save nothing.
fn head_and_tail(s: &str, max: usize) -> Option<String> {
    const MARKER_ROOM: usize = 64;
    if s.len() <= max.saturating_add(MARKER_ROOM) {
        return None;
    }
    let mut head = max / 3 * 2;
    while !s.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = s.len() - max / 3;
    while !s.is_char_boundary(tail) {
        tail += 1;
    }
    Some(format!(
        "{}\n… [{} bytes left out] …\n{}",
        &s[..head],
        tail - head,
        &s[tail..]
    ))
}

/// Cut a JSON value's strings and lists; one still too long becomes cut JSON text.
fn value(v: &mut Value, keep: Keep) {
    if keep.redact {
        redact_value(v);
        return;
    }
    cut_value(v, keep);
    if !json_fits(v, keep.value) {
        let json = v.to_string();
        *v = Value::String(head_and_tail(&json, keep.text).unwrap_or(json));
    }
}

fn cut_value(v: &mut Value, keep: Keep) {
    match v {
        Value::String(s) => text(s, keep),
        Value::Array(entries) => {
            let left_out = entries.len().saturating_sub(keep.entries);
            list(entries, keep);
            entries.iter_mut().for_each(|e| cut_value(e, keep));
            if left_out > 0 {
                entries.push(Value::String(format!("… [{left_out} entries left out]")));
            }
        }
        Value::Object(map) => {
            let left_out = map.len().saturating_sub(keep.entries);
            if left_out > 0 {
                *map = std::mem::take(map).into_iter().take(keep.entries).collect();
            }
            map.values_mut().for_each(|e| cut_value(e, keep));
            if left_out > 0 {
                map.insert(
                    "…".into(),
                    Value::String(format!("{left_out} entries left out")),
                );
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_keeps_whole_characters_and_counts_what_it_left_out() {
        let s = "가".repeat(1000);
        for max in 0..200 {
            let cut = head_and_tail(&s, max).unwrap();
            let kept = cut.matches('가').count() * '가'.len_utf8();
            let named: usize = cut
                .split_once('[')
                .and_then(|(_, rest)| rest.split_once(' '))
                .unwrap()
                .0
                .parse()
                .unwrap();
            assert_eq!(kept + named, s.len(), "max {max}");
            assert!(kept <= max);
        }
        assert_eq!(head_and_tail("short", 2), None);
    }

    /// Deep nesting multiplies what each level keeps: the value then becomes cut JSON text.
    #[test]
    fn a_value_that_cannot_be_cut_by_level_becomes_text() {
        let mut v = Value::String("x".repeat(100));
        for _ in 0..16 {
            v = Value::Array(vec![v.clone(), v]);
        }
        value(&mut v, Keep::cut(512, 16));
        assert!(v.as_str().is_some_and(|s| s.contains("bytes left out")));
    }

    /// A reply has more room than a log line: a tool input too long for it is still an object.
    #[test]
    fn a_long_tool_input_in_a_reply_stays_an_object() {
        let mut item: TurnItem = serde_json::from_value(serde_json::json!({
            "id": "i", "threadId": "t", "runId": "r", "ordinal": 1, "status": "completed",
            "updatedAt": "2026-12-24T00:00:00Z",
            "type": "dynamic_tool", "toolName": "write",
            "input": {"path": "a.txt", "content": "x".repeat(300_000)},
        }))
        .unwrap();
        bound_item(&mut item, 200_000);
        assert!(encoded_len(&item).unwrap() <= 200_000);
        let item = serde_json::to_value(&item).unwrap();
        assert_eq!(item["input"]["path"], "a.txt");
        let content = item["input"]["content"].as_str().unwrap();
        assert!(content.contains("bytes left out") && content.len() > ITEM_MAX);
    }
}
