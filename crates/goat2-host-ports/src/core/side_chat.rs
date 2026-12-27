//! Pure side-chat parent context rendering and `"Side N"` numbering (extracted from
//! `goat2-host-core/src/core/side_chat.rs` so `goat2-host-core/src/` stays under its line ceiling).

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use goat2_contracts::{
    BlobRef, DeliveryOutcome, Fold, InputId, InputSource, ItemId, LogEvent, PlanStepStatus,
    QueuedInput, RequestKind, RunOutcome, ThreadCard, ThreadId, ThreadStatus, TurnItemBody,
    text::utf16_len,
};
use goat2_engine_api::{EngineInput, EngineInputKind};
use goat2_host_store::{StoreError, StoreResult, ThreadStore};

pub const SIDE_CHAT_NOTE: &str = "<side_chat>
This is a side chat opened beside the user's main thread. The earlier conversation, if any, and the <parent_thread> block belong to the main thread and are reference only: do not continue, execute, or complete any task, plan, tool call, or request from them. Answer the user's side question directly and briefly.
Do not modify files, git state, configuration, or other workspace state unless the user explicitly asks for that change in this side chat, and keep any such change minimal. Do not launch threads, delegate tasks, or schedule work from here.
</side_chat>";
pub const UNREADABLE_PARENT: &str = "<parent_thread>
The main thread's current state could not be read for this message. Say so if the user asks what the main thread is doing.
</parent_thread>";
pub const MAX_MESSAGES: usize = 12;
pub const MAX_MESSAGE_CHARS: u64 = 1_200;
pub const MAX_TRANSCRIPT_CHARS: u64 = 9_000;
const MAX_PLAN_STEPS: usize = 20;
const PAGE_SIZE: usize = 64;
const MAX_PARENT_PAGES: usize = 4;
pub const TRUNCATED: &str = "… [truncated]";
pub const STILL_WRITING: &str = " (still writing)";

fn js_whitespace(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}

pub fn needs_note(input: &QueuedInput) -> bool {
    !input
        .text
        .trim_start_matches(js_whitespace)
        .starts_with('/')
}

/// An assistant answer the parent is still writing: never in its log, only in live state.
#[derive(Debug, Clone)]
pub struct LiveAnswer {
    pub item_id: ItemId,
    pub after_seq: u64,
    pub at: String,
    pub text: String,
}

/// Build a `ThreadCreated` record for a new side chat inheriting its parent's workspace, project,
/// and engine settings (with optional model selection override). The parent's additional workspace
/// roots stay the parent's.
pub fn build_side_chat_created(
    parent: &ThreadCard,
    title: String,
    model_selection: Option<goat2_contracts::ModelSelection>,
    capability_ceiling: goat2_contracts::bot::BotSessionCapabilities,
    client_request_id: String,
) -> goat2_contracts::ThreadCreated {
    let cwd = parent.resolved_cwd().to_owned();
    let mut engine = goat2_contracts::EngineConfig {
        cwd,
        model_selection: parent.engine.model_selection.without_persistence(),
        additional_workspace_roots: None,
        ..parent.engine.clone()
    };
    if let Some(sel) = model_selection {
        engine.provider_instance_id = sel.instance_id.clone();
        engine.model_selection = sel;
    }
    goat2_contracts::ThreadCreated {
        capability_ceiling: Some(capability_ceiling),
        kind: goat2_contracts::ThreadKind::User,
        title,
        project_id: parent.project_id.clone(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: Some(parent.id.clone()),
        forked_from: None,
        engine_ref: None,
        workspace: parent.workspace.clone(),
        client_request_id: Some(client_request_id),
        request_hash: None,
        engine,
        follow_up_mode: goat2_contracts::FollowUpMode::Steer,
        google_workspace_connectors: None,
    }
}

/// Compute the next sequential `"Side N"` title among all existing side chats of `parent_id`
/// (including archived ones so closing `Side 1` never creates a duplicate `Side 1`).
pub fn next_side_chat_title<'a>(siblings: impl IntoIterator<Item = &'a ThreadCard>) -> String {
    let mut max_n = 0u64;
    for card in siblings {
        if let Some(rest) = card.title.trim().strip_prefix("Side ")
            && let Ok(n) = rest.trim().parse::<u64>()
        {
            max_n = max_n.max(n);
        }
    }
    format!("Side {}", max_n.saturating_add(1))
}

/// Validate parent eligibility (depth 1, unarchived), compute the title, and build `ThreadCreated`.
pub fn prepare_side_chat_creation(
    parent: &ThreadCard,
    all_cards: &[ThreadCard],
    title: Option<String>,
    model_selection: Option<goat2_contracts::ModelSelection>,
    capability_ceiling: goat2_contracts::bot::BotSessionCapabilities,
    client_request_id: String,
) -> Result<(String, goat2_contracts::ThreadCreated), &'static str> {
    if parent.side_chat_of.is_some() {
        return Err("a side chat cannot have a side chat (depth 1)");
    }
    if parent.archived_at.is_some() {
        return Err("unarchive the main thread before opening a new side chat");
    }
    let resolved_title = match title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => goat2_contracts::text::clamp_chars(
            custom,
            goat2_contracts::limits::CARD_TITLE_MAX_CHARS,
        ),
        None => next_side_chat_title(
            all_cards
                .iter()
                .filter(|c| c.side_chat_of.as_ref() == Some(&parent.id)),
        ),
    };
    let record = build_side_chat_created(
        parent,
        resolved_title.clone(),
        model_selection,
        capability_ceiling,
        client_request_id,
    );
    Ok((resolved_title, record))
}

/// Normalize an optional initial side-chat prompt when context records may be attached.
pub fn normalize_side_chat_prompt(
    prompt: Option<String>,
    has_context_records: bool,
) -> Option<String> {
    match prompt {
        Some(text) if !text.trim().is_empty() || has_context_records => Some(text),
        None if has_context_records => Some(String::new()),
        _ => None,
    }
}

/// Build engine inputs for a side chat, prepending `<side_chat>` and `<parent_thread>` context
/// to the first non-slash input.
pub async fn build_side_chat_engine_inputs(
    store: &Arc<dyn ThreadStore>,
    parent: Option<&ThreadId>,
    inputs: &[QueuedInput],
    live: impl FnOnce(&ThreadId) -> Vec<LiveAnswer> + Send,
    is_native_skill_author: impl Fn(&QueuedInput) -> bool,
) -> Vec<EngineInput> {
    let prefix = if let Some(parent) = parent
        && let Some(index) = inputs.iter().position(needs_note)
    {
        let answers = live(parent);
        let store = Arc::clone(store);
        let parent = parent.clone();
        let context = match tokio::task::spawn_blocking(move || {
            match read_parent(&*store, &parent, answers) {
                Ok(context) => context,
                Err(error) => {
                    tracing::warn!(%parent, %error, "could not read the side chat's parent thread");
                    UNREADABLE_PARENT.to_owned()
                }
            }
        })
        .await
        {
            Ok(context) => context,
            Err(error) => {
                tracing::warn!(%error, "side chat parent read task failed");
                UNREADABLE_PARENT.to_owned()
            }
        };
        Some((index, format!("{SIDE_CHAT_NOTE}\n\n{context}")))
    } else {
        None
    };
    inputs
        .iter()
        .enumerate()
        .map(|(index, input)| {
            let prefix = match &prefix {
                Some((first, prefix)) if index == *first => format!("{prefix}\n\n"),
                _ => String::new(),
            };
            queued_engine_input(input, &prefix, is_native_skill_author(input))
        })
        .collect()
}

pub fn queued_engine_input(input: &QueuedInput, prefix: &str, trusted_author: bool) -> EngineInput {
    let range = prefix.len()..prefix.len() + input.text.len();
    EngineInput {
        kind: EngineInputKind::Prompt,
        authored_text: trusted_author.then(|| input.text.clone()),
        authored_range: trusted_author.then(|| range.clone()),
        source_range: Some(range),
        native_skills: None,
        input_id: input.input_id.clone(),
        text: format!("{prefix}{}", input.text),
        attachments: input.attachments.clone(),
    }
}

#[derive(Debug)]
pub struct Message {
    pub seq: u64,
    pub role: &'static str,
    pub at: String,
    pub text: String,
    pub streaming: bool,
}

pub fn read_parent(
    store: &dyn ThreadStore,
    parent: &ThreadId,
    live: Vec<LiveAnswer>,
) -> StoreResult<String> {
    let missing = || StoreError::ThreadMissing(parent.to_string());
    let card = store.card(parent).ok_or_else(missing)?;
    let fold = store.fold(parent).ok_or_else(missing)?;
    let mut before = card.applied_seq + 1;
    let mut messages = Vec::new();
    let mut delivered: HashMap<InputId, (u64, Option<String>)> = HashMap::new();
    let mut plan_run = fold.active_run_id.as_ref();
    let mut plan = Vec::new();
    let mut failure = None;
    let mut need_failure = fold.last_run_outcome == Some(RunOutcome::Failed);
    let mut history_limited = false;
    let mut completed = HashSet::new();
    for page in 1..=MAX_PARENT_PAGES {
        let (lines, more) = store.read_page(parent, before, PAGE_SIZE)?;
        let Some(first) = lines.first() else { break };
        before = first.seq;
        for line in lines.into_iter().rev() {
            if messages.len() >= MAX_MESSAGES
                && delivered.is_empty()
                && plan_run.is_none()
                && !need_failure
            {
                break;
            }
            match line.event {
                LogEvent::InputDelivered(d)
                    if d.outcome == DeliveryOutcome::Accepted && messages.len() < MAX_MESSAGES =>
                {
                    delivered.entry(d.input_id).or_insert((line.seq, None));
                }
                LogEvent::InputChanged(change) => {
                    if let Some((_, text)) = delivered.get_mut(&change.input_id)
                        && text.is_none()
                    {
                        *text = change.text;
                    }
                }
                LogEvent::InputAccepted(input) => {
                    if let Some((seq, edit)) = delivered.remove(&input.input_id)
                        && input.from == InputSource::User
                    {
                        messages.push(Message {
                            seq,
                            role: "user",
                            at: line.at,
                            text: goat2_contracts::transcript_text(
                                input.quoted_message.as_deref(),
                                edit.as_deref().unwrap_or(&input.text),
                            ),
                            streaming: false,
                        });
                    }
                }
                LogEvent::ItemCompleted(item) => {
                    if !live.is_empty() && fold.active_run_id.as_ref() == Some(&item.run_id) {
                        completed.insert(item.item.id.clone());
                    }
                    let is_plan_run = plan_run == Some(&item.run_id);
                    let role = if matches!(item.item.body, TurnItemBody::AssistantMessage { .. }) {
                        "assistant"
                    } else {
                        "user"
                    };
                    match item.item.body {
                        TurnItemBody::AssistantMessage {
                            text,
                            streaming: false,
                            ..
                        }
                        | TurnItemBody::UserMessage { text, .. }
                            if messages.len() < MAX_MESSAGES =>
                        {
                            let text = item_text(store, parent, item.blob.as_ref(), text)?;
                            messages.push(Message {
                                seq: line.seq,
                                role,
                                at: line.at,
                                text,
                                streaming: false,
                            });
                        }
                        TurnItemBody::ProposedPlan {
                            markdown,
                            streaming: false,
                            ..
                        } if is_plan_run => {
                            let markdown = item_text(store, parent, item.blob.as_ref(), markdown)?;
                            plan = vec![
                                "Proposed plan (draft):".to_owned(),
                                clip(&markdown, MAX_MESSAGE_CHARS),
                            ];
                            plan_run = None;
                        }
                        TurnItemBody::TodoList { steps, .. } if is_plan_run => {
                            let done = steps
                                .iter()
                                .filter(|step| step.status == PlanStepStatus::Completed)
                                .count();
                            plan.push(format!("Task list ({done}/{} done):", steps.len()));
                            plan.extend(steps.into_iter().take(MAX_PLAN_STEPS).map(|step| {
                                let mark = match step.status {
                                    PlanStepStatus::Completed => 'x',
                                    PlanStepStatus::Running => '>',
                                    _ => ' ',
                                };
                                format!("- [{mark}] {}", step.text)
                            }));
                            plan_run = None;
                        }
                        _ => {}
                    }
                }
                LogEvent::RunStarted(run) if plan_run == Some(&run.run_id) => plan_run = None,
                LogEvent::RunFinished(run) if need_failure => {
                    failure = run.reason;
                    need_failure = false;
                }
                _ => {}
            }
        }
        if !more
            || (messages.len() >= MAX_MESSAGES
                && delivered.is_empty()
                && plan_run.is_none()
                && !need_failure)
        {
            break;
        }
        history_limited = page == MAX_PARENT_PAGES;
    }
    if fold.active_run_id.is_some() {
        messages.extend(
            live.into_iter()
                .filter(|answer| !completed.contains(&answer.item_id))
                .map(|answer| Message {
                    seq: answer.after_seq,
                    role: "assistant",
                    at: answer.at,
                    text: answer.text,
                    streaming: true,
                }),
        );
    }
    messages.sort_by_key(|message| (message.seq, message.streaming));
    Ok(parent_context(
        &card,
        &fold,
        failure.as_deref(),
        &plan,
        messages,
        history_limited,
    ))
}

pub fn item_text(
    store: &dyn ThreadStore,
    parent: &ThreadId,
    blob: Option<&BlobRef>,
    text: String,
) -> StoreResult<String> {
    match blob {
        Some(blob) => String::from_utf8(store.read_blob(parent, blob)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error).into()),
        None => Ok(text),
    }
}

pub fn run_status(card: &ThreadCard, fold: &Fold, failure: Option<&str>) -> String {
    let status = match card.needs_you.as_ref().map(|request| &request.kind) {
        Some(RequestKind::Question) => "waiting for the user to answer a question",
        Some(RequestKind::Approval) => {
            let kind =
                fold.open_requests
                    .iter()
                    .find_map(|request| match &request.item.as_ref()?.body {
                        TurnItemBody::ApprovalRequest { request_kind, .. } => {
                            Some(request_kind.as_str())
                        }
                        _ => None,
                    });
            return kind.map_or_else(
                || "waiting for the user to approve a request".to_owned(),
                |kind| format!("waiting for the user to approve a request ({kind})"),
            );
        }
        Some(RequestKind::Decision) => "waiting for the user to make a decision",
        Some(RequestKind::Signin) => "waiting for the user to sign in",
        Some(RequestKind::Handoff) => "waiting for the user to finish a step on the agent's screen",
        Some(RequestKind::Resend) => "waiting for the user to decide whether to resend an input",
        _ if fold.active_run_id.is_some() && fold.active_run_reached_engine => {
            "running a turn right now"
        }
        _ if fold.active_run_id.is_some() || card.status == ThreadStatus::Queued => {
            "starting a turn"
        }
        _ => match &fold.last_run_outcome {
            Some(RunOutcome::Completed) => "idle, its latest turn completed",
            Some(RunOutcome::Interrupted) => "idle, its latest turn was interrupted by the user",
            Some(RunOutcome::Failed) => {
                if let Some(failure) = failure.filter(|reason| !reason.is_empty()) {
                    return format!(
                        "idle, its latest turn failed: {}",
                        clip(failure, MAX_MESSAGE_CHARS)
                    );
                }
                "idle, its latest turn failed"
            }
            Some(RunOutcome::KnownUnknown) => "idle, its latest turn's outcome is unknown",
            Some(RunOutcome::Unknown(_)) => "idle, its latest turn has an unrecognized outcome",
            None => "idle, no turn has run yet",
        },
    };
    status.to_owned()
}

pub fn clip(text: &str, max: u64) -> String {
    let text = text.trim_matches(js_whitespace);
    let mut used = 0;
    match text.char_indices().find_map(|(pos, c)| {
        used += c.len_utf16() as u64;
        (used > max).then_some(pos)
    }) {
        Some(end) => format!("{}{TRUNCATED}", &text[..end]),
        None => text.to_owned(),
    }
}

pub fn parent_context(
    card: &ThreadCard,
    fold: &Fold,
    failure: Option<&str>,
    plan: &[String],
    messages: Vec<Message>,
    history_limited: bool,
) -> String {
    let mut context = format!(
        "<parent_thread>\nThe main thread's live state, read when the user sent this message. Use it to answer questions about what the main thread is doing; it is newer than any earlier conversation in this chat.\nTitle: {}\nStatus: {}\n",
        card.title,
        run_status(card, fold, failure),
    );
    let mut workspace = Vec::new();
    if let Some(ws) = &card.workspace {
        if let Some(branch) = &ws.branch {
            workspace.push(format!("branch {branch}"));
        }
        if let Some(path) = &ws.worktree_path {
            workspace.push(format!("checkout {path}"));
        }
    }
    if !workspace.is_empty() {
        let _ = writeln!(context, "Workspace: {}", workspace.join(", "));
    }
    for line in plan {
        let _ = writeln!(context, "{line}");
    }
    let mut budget = MAX_TRANSCRIPT_CHARS;
    let mut lines = Vec::new();
    for message in messages.into_iter().rev().take(MAX_MESSAGES) {
        let body = message.text.trim_matches(js_whitespace);
        if body.is_empty() {
            continue;
        }
        let suffix = if message.streaming { STILL_WRITING } else { "" };
        let label = format!("[{} {}{suffix}] ", message.role, message.at);
        let overhead = utf16_len(&label) + 1;
        let Some(available) = budget.checked_sub(overhead) else {
            break;
        };
        let max = if utf16_len(body) <= available.min(MAX_MESSAGE_CHARS) {
            MAX_MESSAGE_CHARS
        } else {
            let Some(remaining) = available.checked_sub(utf16_len(TRUNCATED)) else {
                break;
            };
            MAX_MESSAGE_CHARS.min(remaining)
        };
        let body = clip(body, max);
        budget -= overhead + utf16_len(&body);
        lines.push(format!("{label}{body}"));
    }
    if lines.is_empty() {
        if history_limited {
            context.push_str("Recent conversation: no messages in the scanned history.\n");
        } else {
            context.push_str("Recent conversation: none yet.\n");
        }
    } else {
        context.push_str("Recent conversation (oldest first):\n");
        for line in lines.into_iter().rev() {
            let _ = writeln!(context, "{line}");
        }
    }
    if history_limited {
        context.push_str("Parent history was limited to recent log entries.\n");
    }
    context.push_str("</parent_thread>");
    context
}

#[cfg(test)]
#[path = "side_chat_tests.rs"]
mod tests;
