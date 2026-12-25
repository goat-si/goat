//! GOAT 1 rows to GOAT 2 thread events (#5518). No files, stores or databases here: the caller
//! hands in the rows and a way to look up conversation messages.
//!
//! A GOAT 1 run becomes the lines GOAT 2 writes for one: its message as `input.accepted`, then
//! `run.started`, `run.accepted` and `input.delivered`, its finished items as `item.completed`, and
//! `run.finished`. The runs are engine-less: no engine session or turn is named, so the next
//! message in GOAT 2 starts a fresh engine session. Item shapes follow GOAT 1's
//! `OrchestrationV2TurnItem` (`packages/contracts/src/orchestrationV2.ts:1455-1697` @ 916b5ccc1b2), which
//! GOAT 2's `TurnItem` ports; fields GOAT 2 has no place for are left out.
//!
//! Rows GOAT 1 never shows stay out, as in its timeline (`isOrchestrationV2TurnItemVisible`,
//! `packages/shared/src/orchestrationV2Timeline.ts`, and `isShownUserMessageItem`,
//! `apps/server/src/orchestration-v2/modelSwitch.ts` @ 916b5ccc1b2): runs undone by a rollback,
//! queued messages that never ran, answers folded into their question, and `/compact` commands.

use std::collections::HashMap;
use std::path::Path;

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::{
    ChatAttachment, EngineConfig, FollowUpMode, InputAccepted, InputId, InputMode, InputSource,
    ModelSelection, ParentRef, ProjectId, ProviderInstanceId, RunId, RunOutcome, RuntimeMode,
    ThreadCreated, ThreadId, ThreadKind, TurnItem, TurnItemBody,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::source::{V1Item, V1Run, V1Thread};

/// Bytes of a message kept on `input.accepted` (a non-item line must stay under the store's
/// blob threshold). A longer message keeps its whole text on its `user_message` item, which the
/// store moves to a blob.
const INPUT_TEXT_MAX_BYTES: usize = 48 * 1024;
/// Optional detail fields dropped when an item does not convert with them.
const OPTIONAL_DETAIL: [&str; 12] = [
    "commandActions",
    "changes",
    "results",
    "options",
    "fromModelSelections",
    "phase",
    "delivery",
    "severity",
    "retry",
    "patch",
    "patchOmitted",
    "outputIndicatesFailure",
];

/// Conversation messages by id, and a run's assistant messages (the GOAT 1 messages table).
pub(super) trait Messages {
    fn message(&self, id: &str) -> Option<Value>;
    fn assistant_messages(&self, run: &str) -> Vec<Value>;
}

/// The GOAT 2 id of a GOAT 1 thread: the same id when GOAT 2 accepts it as a thread folder name,
/// else a stable one derived from it, so every import of a thread lands on the same id.
pub(super) fn goat2_thread_id(v1: &str) -> ThreadId {
    let usable = !v1.is_empty()
        && v1.len() <= 128
        && !v1.starts_with('.')
        && v1
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !goat2_thread_store::is_windows_reserved_device_name(v1);
    if usable {
        return ThreadId::new(v1);
    }
    let digest = Sha256::digest(v1.as_bytes());
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    ThreadId::new(format!("goat1-{hex}"))
}

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Line times of one thread: GOAT 1's own times, never before the previous line.
pub(super) struct Clock {
    last: DateTime<Utc>,
}

impl Clock {
    pub(super) fn new() -> Self {
        Self {
            last: DateTime::UNIX_EPOCH,
        }
    }

    /// The first of `candidates` that is a time, moved up to the previous line's time.
    pub(super) fn at(&mut self, candidates: &[Option<&str>]) -> String {
        if let Some(t) = candidates.iter().flatten().find_map(|c| parse_time(c))
            && t > self.last
        {
            self.last = t;
        }
        self.last.to_rfc3339_opts(SecondsFormat::Millis, true)
    }
}

/// What the converter needs from the rest of the import.
pub(super) struct Context<'a> {
    /// GOAT 1 thread id -> GOAT 2 thread id, for every thread in the source.
    pub ids: &'a HashMap<String, ThreadId>,
    /// Provider instances this GOAT 2 has; a thread on another one moves to `fallback_model`.
    pub known_instances: &'a [ProviderInstanceId],
    /// This host's model for new threads; absent: a thread keeps its GOAT 1 model.
    pub fallback_model: Option<&'a ModelSelection>,
    /// Working folder of a thread whose GOAT 1 folders are unknown.
    pub default_cwd: &'a str,
}

/// Where a thread goes in GOAT 2.
pub(super) struct Placement {
    pub project_id: Option<ProjectId>,
    pub project_root: Option<String>,
    pub parent: Option<ParentRef>,
}

pub(super) struct RunPlan {
    pub run_id: RunId,
    pub start_at: String,
    pub input: Option<InputAccepted>,
    pub items: Vec<(String, TurnItem)>,
    pub finish_at: String,
    pub outcome: RunOutcome,
    pub reason: Option<String>,
}

pub(super) struct ThreadPlan {
    pub id: ThreadId,
    pub created_at: String,
    pub created: ThreadCreated,
    pub runs: Vec<RunPlan>,
    /// GOAT 1 archived the thread at this time.
    pub archive_at: Option<String>,
    pub items_skipped: u32,
    /// What the import could not carry over, without message text.
    pub notes: Vec<String>,
}

impl ThreadPlan {
    pub(super) fn item_count(&self) -> usize {
        self.runs.iter().map(|r| r.items.len()).sum()
    }

    /// Every attachment the thread's lines name.
    pub(super) fn attachment_ids(&self) -> Vec<&str> {
        let mut ids = Vec::new();
        for run in &self.runs {
            if let Some(input) = &run.input {
                ids.extend(input.attachments.iter().map(|a| a.id.as_str()));
            }
            for (_, item) in &run.items {
                if let Some(list) = item_attachments(&item.body) {
                    ids.extend(list.iter().map(|a| a.id.as_str()));
                }
            }
        }
        ids
    }
}

/// The attachments an item carries.
pub(super) fn item_attachments(body: &TurnItemBody) -> Option<&Vec<ChatAttachment>> {
    match body {
        TurnItemBody::UserMessage { attachments, .. } => Some(attachments),
        TurnItemBody::AssistantMessage { attachments, .. } => attachments.as_ref(),
        _ => None,
    }
}

pub(super) fn item_attachments_mut(body: &mut TurnItemBody) -> Option<&mut Vec<ChatAttachment>> {
    match body {
        TurnItemBody::UserMessage { attachments, .. } => Some(attachments),
        TurnItemBody::AssistantMessage { attachments, .. } => attachments.as_mut(),
        _ => None,
    }
}

fn str_of<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    value.get(key).and_then(Value::as_str)
}

/// A GOAT 1 thread as GOAT 2 lines.
pub(super) fn thread(
    source: &V1Thread,
    runs: &[V1Run],
    items: &[V1Item],
    placement: Placement,
    ctx: &Context<'_>,
    messages: &dyn Messages,
) -> ThreadPlan {
    let id = ctx
        .ids
        .get(&source.id)
        .cloned()
        .unwrap_or_else(|| goat2_thread_id(&source.id));
    let kind = if placement.parent.is_some() {
        ThreadKind::Worker
    } else {
        ThreadKind::User
    };
    let title = if source.title.trim().is_empty() {
        "Imported GOAT 1 thread".to_owned()
    } else {
        source.title.clone()
    };
    let created = ThreadCreated {
        capability_ceiling: None,
        kind,
        title,
        project_id: placement.project_id,
        bot_id: None,
        // A GOAT 1 side chat stays beside its main thread (v1 `sideChatOf`).
        side_chat_of: str_of(&source.payload, "sideChatOf")
            .and_then(|main| ctx.ids.get(main))
            .filter(|main| **main != id)
            .cloned(),
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        parent: placement.parent,
        launched_by: None,
        bot_work_kind: None,
        engine: engine(&source.payload, placement.project_root.as_deref(), ctx),
        follow_up_mode: FollowUpMode::Steer,
        google_workspace_connectors: None,
    };
    let mut clock = Clock::new();
    let created_at = clock.at(&[
        Some(&source.created_at),
        str_of(&source.payload, "createdAt"),
    ]);
    let mut plan = ThreadPlan {
        id,
        created_at,
        created,
        runs: Vec::new(),
        archive_at: None,
        items_skipped: 0,
        notes: Vec::new(),
    };

    let mut by_run: HashMap<&str, Vec<&V1Item>> = HashMap::new();
    for item in items {
        match item.run_id.as_deref() {
            Some(run) if runs.iter().any(|r| r.id == run) => {
                by_run.entry(run).or_default().push(item)
            }
            _ => plan.items_skipped += 1,
        }
    }
    let history_archived = source
        .payload
        .get("historyArchive")
        .is_some_and(|v| !v.is_null());
    if history_archived {
        plan.notes.push(
            "GOAT 1 moved this thread's tool history to a cold archive; only its messages were \
             imported (open the thread in GOAT 1 to restore it, delete it here and import again)"
                .into(),
        );
    }

    let mut failed_items = 0u32;
    for run in runs {
        let mut run_items = by_run.remove(run.id.as_str()).unwrap_or_default();
        // A run a rollback undid is gone from GOAT 1's timeline, with all its rows.
        if run.status == "rolled_back" {
            plan.items_skipped = plan.items_skipped.saturating_add(count(run_items.len()));
            continue;
        }
        let shown = run_items.len();
        run_items.retain(|item| !hidden_row(item, &run.status));
        plan.items_skipped = plan
            .items_skipped
            .saturating_add(count(shown - run_items.len()));
        // A run GOAT 1 never started, or a queued one it dropped, has nothing to show.
        if run_items.is_empty()
            && matches!(
                run.status.as_str(),
                "preparing" | "queued" | "starting" | "cancelled"
            )
        {
            continue;
        }
        let run_id = RunId::new(run.id.clone());
        let start_at = clock.at(&[str_of(&run.payload, "startedAt"), Some(&run.requested_at)]);
        let first_user = run_items.iter().position(|i| i.kind == "user_message");
        let (input, input_clamped) = match first_user {
            Some(index) => {
                input_from_message(&run_items[index].payload, &run_items[index].id, messages)
            }
            None => str_of(&run.payload, "userMessageId")
                .and_then(|message_id| {
                    messages
                        .message(message_id)
                        .filter(|m| {
                            str_of(m, "role") == Some("user")
                                && !hidden_message(
                                    message_id,
                                    str_of(m, "text"),
                                    m.get("attachments"),
                                )
                        })
                        .map(|m| input_from_message(&m, message_id, messages))
                })
                .unwrap_or((None, false)),
        };
        let mut converted = Vec::new();
        for (index, item) in run_items.iter().enumerate() {
            // The run's own message is its input.accepted line, unless that line had to be cut.
            if Some(index) == first_user && input.is_some() && !input_clamped {
                continue;
            }
            match item_from_v1(item, &plan.id, &run_id, ctx, messages, &start_at) {
                Some(turn_item) => {
                    let at = clock.at(&[
                        turn_item.completed_at.as_deref(),
                        Some(&turn_item.updated_at),
                    ]);
                    converted.push((at, turn_item));
                }
                None => {
                    plan.items_skipped += 1;
                    if !is_left_out_kind(&item.kind) {
                        failed_items += 1;
                    }
                }
            }
        }
        if run_items.is_empty() {
            for (ordinal, message) in messages.assistant_messages(&run.id).iter().enumerate() {
                if let Some(turn_item) = assistant_from_message(message, &plan.id, &run_id, ordinal)
                {
                    let at = clock.at(&[Some(&turn_item.updated_at)]);
                    converted.push((at, turn_item));
                }
            }
        }
        let finish_at = clock.at(&[
            run.completed_at.as_deref(),
            str_of(&run.payload, "completedAt"),
        ]);
        let (outcome, reason) = outcome(&run.status);
        plan.runs.push(RunPlan {
            run_id,
            start_at,
            input,
            items: converted,
            finish_at,
            outcome,
            reason,
        });
    }
    if failed_items > 0 {
        plan.notes.push(format!(
            "{failed_items} items did not convert and were left out"
        ));
    }
    plan.archive_at = source
        .archived_at
        .as_deref()
        .map(|at| clock.at(&[Some(at)]));
    plan
}

/// Item kinds GOAT 2 has no item for; left out on purpose.
fn is_left_out_kind(kind: &str) -> bool {
    matches!(
        kind,
        "checkpoint" | "human_handoff" | "notification" | "fork" | "secret_request"
    )
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// A user message GOAT 1 never shows as one: an answer it folds into its question, or a
/// `/compact` command it shows as the compaction (`isShownUserMessageItem`,
/// `isCompactionCommandMessage` @ 916b5ccc1b2).
fn hidden_message(message_id: &str, text: Option<&str>, attachments: Option<&Value>) -> bool {
    message_id.starts_with("async-answer:")
        || (text.is_some_and(|t| t.trim().eq_ignore_ascii_case("/compact"))
            && attachments
                .and_then(Value::as_array)
                .is_none_or(|list| list.is_empty()))
}

/// A row of a run whose status is `run_status` that GOAT 1's timeline hides: a queued message
/// that is still pending or whose run was dropped, or a [hidden_message].
fn hidden_row(item: &V1Item, run_status: &str) -> bool {
    if item.kind != "user_message" {
        return false;
    }
    let row = &item.payload;
    let never_ran = str_of(row, "inputIntent") == Some("queued_turn")
        && (str_of(row, "status") == Some("pending")
            || matches!(run_status, "queued" | "cancelled"));
    never_ran
        || hidden_message(
            str_of(row, "messageId").unwrap_or(&item.id),
            str_of(row, "text"),
            row.get("attachments"),
        )
}

fn engine(payload: &Value, project_root: Option<&str>, ctx: &Context<'_>) -> EngineConfig {
    let selection = payload.get("modelSelection");
    let instance = str_of(payload, "providerInstanceId")
        .or_else(|| selection.and_then(|s| str_of(s, "instanceId")))
        .or_else(|| selection.and_then(|s| str_of(s, "provider")));
    let model = selection.and_then(|s| str_of(s, "model"));
    // Model options are left behind: their shape is the provider's and may not match GOAT 2's.
    let own = instance
        .zip(model)
        .filter(|(_, model)| !model.trim().is_empty())
        .map(|(instance, model)| ModelSelection {
            instance_id: ProviderInstanceId::new(instance),
            model: model.to_owned(),
            options: None,
        });
    let model_selection = match own {
        Some(own) if ctx.known_instances.contains(&own.instance_id) => own,
        own => ctx
            .fallback_model
            .cloned()
            .or(own)
            .unwrap_or_else(|| ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "default".into(),
                options: None,
            }),
    };
    let runtime_mode = match str_of(payload, "runtimeMode") {
        Some("approval-required") => RuntimeMode::ApprovalRequired,
        Some("auto-accept-edits") => RuntimeMode::AutoAcceptEdits,
        Some("auto") => RuntimeMode::Auto,
        _ => RuntimeMode::FullAccess,
    };
    let worktree = str_of(payload, "worktreePath").filter(|p| Path::new(p).is_dir());
    // A folder that is gone is no working folder.
    let project_root = project_root.filter(|p| Path::new(p).is_dir());
    let cwd = worktree
        .or(project_root)
        .unwrap_or(ctx.default_cwd)
        .to_owned();
    EngineConfig {
        additional_workspace_roots: None,
        provider_instance_id: model_selection.instance_id.clone(),
        model_selection,
        runtime_mode,
        interaction_mode: None,
        cwd,
    }
}

fn outcome(status: &str) -> (RunOutcome, Option<String>) {
    match status {
        "completed" => (RunOutcome::Completed, None),
        "failed" => (RunOutcome::Failed, None),
        "interrupted" | "cancelled" | "rolled_back" => (RunOutcome::Interrupted, None),
        _ => (
            RunOutcome::Interrupted,
            Some("GOAT 1 stopped before this run finished.".into()),
        ),
    }
}

fn known<T: serde::de::DeserializeOwned>(value: Option<&str>, allowed: &[&str]) -> Option<T> {
    value
        .filter(|v| allowed.contains(v))
        .and_then(|v| serde_json::from_value(json!(v)).ok())
}

/// GOAT 1's text of a message: on the row, or (when a row only points at it) on the message.
fn message_text(row: &Value, message_id: &str, messages: &dyn Messages) -> String {
    let text = str_of(row, "text").unwrap_or_default();
    let omitted = row.get("textOmitted").and_then(Value::as_bool) == Some(true);
    if !text.is_empty() && !omitted {
        return text.to_owned();
    }
    messages
        .message(message_id)
        .and_then(|m| str_of(&m, "text").map(str::to_owned))
        .unwrap_or_else(|| text.to_owned())
}

/// A run's message as `input.accepted`, and whether its text had to be cut to fit the line.
fn input_from_message(
    row: &Value,
    fallback_id: &str,
    messages: &dyn Messages,
) -> (Option<InputAccepted>, bool) {
    let message_id = str_of(row, "messageId")
        .or_else(|| str_of(row, "id"))
        .unwrap_or(fallback_id);
    let text = message_text(row, message_id, messages);
    let (text, clamped) = clamp_bytes(&text, INPUT_TEXT_MAX_BYTES);
    let attachments = attachments(row.get("attachments"));
    let input = InputAccepted {
        input_id: InputId::new(message_id),
        from: InputSource::User,
        mode: InputMode::Followup,
        text,
        attachments,
        context_records: Vec::new(),
        client_request_id: clamp_bytes(&format!("goat1:{message_id}"), 200).0,
        created_by: known(str_of(row, "createdBy"), &["user", "agent", "system"]),
        sender_thread_id: None,
        creation_source: known(
            str_of(row, "creationSource"),
            &["web", "mobile", "mcp", "provider", "server"],
        ),
        kind: None,
        source: None,
        request_hash: None,
        starts_run: false,
        model_override: None,
        quoted_message: None,
    };
    (Some(input), clamped)
}

fn clamp_bytes(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_owned(), false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (format!("{}\u{2026}", &text[..end]), true)
}

/// GOAT 1 image and file attachments without their bytes (the stager copies those). Other kinds
/// have no GOAT 2 form and are left out.
fn attachments(list: Option<&Value>) -> Vec<ChatAttachment> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let kind = str_of(a, "type").filter(|k| matches!(*k, "image" | "file"))?;
            serde_json::from_value(json!({
                "type": kind,
                "id": a.get("id")?,
                "name": a.get("name")?,
                "mimeType": a.get("mimeType")?,
                "sizeBytes": a.get("sizeBytes")?,
            }))
            .ok()
        })
        .collect()
}

fn item_status(status: Option<&str>) -> &'static str {
    match status {
        Some("completed") => "completed",
        Some("failed") => "failed",
        Some("cancelled") => "cancelled",
        // Idle, pending, running or waiting when GOAT 1 stopped: it never finished.
        _ => "interrupted",
    }
}

/// A GOAT 1 turn item as a finished GOAT 2 item, or `None` when GOAT 2 has no such item or it
/// does not convert.
pub(super) fn item_from_v1(
    item: &V1Item,
    thread: &ThreadId,
    run: &RunId,
    ctx: &Context<'_>,
    messages: &dyn Messages,
    fallback_at: &str,
) -> Option<TurnItem> {
    let src = item.payload.as_object()?;
    let get = |key: &str| src.get(key).filter(|v| !v.is_null());
    let mut out = Map::new();
    out.insert("id".into(), json!(item.id));
    out.insert("threadId".into(), json!(thread.as_str()));
    out.insert("runId".into(), json!(run.as_str()));
    // Engine-less history: no GOAT 1 engine ids.
    out.insert("providerThreadId".into(), Value::Null);
    out.insert("providerTurnId".into(), Value::Null);
    out.insert("nativeItemRef".into(), Value::Null);
    out.insert(
        "parentItemId".into(),
        get("parentItemId")
            .filter(|v| v.is_string())
            .cloned()
            .unwrap_or(Value::Null),
    );
    let ordinal = get("ordinal")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX));
    out.insert("ordinal".into(), json!(ordinal));
    out.insert(
        "status".into(),
        json!(item_status(get("status").and_then(Value::as_str))),
    );
    for key in ["title", "startedAt", "completedAt"] {
        out.insert(
            key.into(),
            get(key)
                .filter(|v| v.is_string())
                .cloned()
                .unwrap_or(Value::Null),
        );
    }
    let updated = get("updatedAt")
        .or_else(|| get("completedAt"))
        .and_then(Value::as_str)
        .unwrap_or(fallback_at);
    out.insert("updatedAt".into(), json!(updated));
    let copy = |out: &mut Map<String, Value>, keys: &[&str]| {
        for key in keys {
            if let Some(value) = get(key) {
                out.insert((*key).into(), value.clone());
            }
        }
    };
    let mapped_thread = |key: &str| {
        get(key)
            .and_then(Value::as_str)
            .and_then(|v1| ctx.ids.get(v1))
            .map_or(Value::Null, |id| json!(id.as_str()))
    };
    let kind = match item.kind.as_str() {
        "user_message" => {
            copy(
                &mut out,
                &["createdBy", "creationSource", "messageId", "inputIntent"],
            );
            let message_id = str_of(&item.payload, "messageId").unwrap_or(&item.id);
            out.insert(
                "text".into(),
                json!(message_text(&item.payload, message_id, messages)),
            );
            out.insert("attachments".into(), json!(attachments(get("attachments"))));
            "user_message"
        }
        "assistant_message" => {
            copy(&mut out, &["phase", "delivery", "messageId"]);
            let message_id = str_of(&item.payload, "messageId").unwrap_or(&item.id);
            out.insert(
                "text".into(),
                json!(message_text(&item.payload, message_id, messages)),
            );
            if get("attachments").is_some() {
                out.insert("attachments".into(), json!(attachments(get("attachments"))));
            }
            out.insert("streaming".into(), json!(false));
            "assistant_message"
        }
        "reasoning" => {
            copy(&mut out, &["text"]);
            out.insert("streaming".into(), json!(false));
            "reasoning"
        }
        "proposed_plan" => {
            copy(&mut out, &["planId", "markdown"]);
            out.insert("streaming".into(), json!(false));
            "proposed_plan"
        }
        "todo_list" => {
            copy(&mut out, &["planId", "explanation"]);
            let steps: Vec<Value> = get("steps")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|s| json!({"id": s.get("id"), "text": s.get("text"), "status": s.get("status")}))
                .collect();
            out.insert("steps".into(), json!(steps));
            "todo_list"
        }
        "user_input_request" => {
            copy(&mut out, &["requestId", "questions"]);
            "user_input_request"
        }
        "approval_request" => {
            copy(
                &mut out,
                &["requestId", "requestKind", "prompt", "reason", "options"],
            );
            "approval_request"
        }
        "file_change" => {
            copy(
                &mut out,
                &[
                    "fileName",
                    "additions",
                    "deletions",
                    "diffStr",
                    "patch",
                    "patchOmitted",
                    "changes",
                ],
            );
            "file_change"
        }
        "command_execution" => {
            copy(
                &mut out,
                &[
                    "input",
                    "commandActions",
                    "output",
                    "outputOmitted",
                    "outputIndicatesFailure",
                    "exitCode",
                ],
            );
            "command_execution"
        }
        "file_search" => {
            copy(&mut out, &["pattern", "results"]);
            "file_search"
        }
        "web_search" => {
            copy(&mut out, &["patterns", "results"]);
            "web_search"
        }
        "thread_created" => {
            copy(&mut out, &["targetProviderInstanceId", "targetModel"]);
            out.insert("targetThreadId".into(), {
                let mapped = mapped_thread("targetThreadId");
                if mapped.is_null() {
                    get("targetThreadId")?.clone()
                } else {
                    mapped
                }
            });
            out.insert("targetRunId".into(), Value::Null);
            "thread_created"
        }
        "dynamic_tool" => {
            copy(&mut out, &["output", "outputOmitted", "toolSummary"]);
            out.insert(
                "toolName".into(),
                get("toolName").cloned().unwrap_or(Value::Null),
            );
            out.insert("input".into(), get("input").cloned().unwrap_or(Value::Null));
            "dynamic_tool"
        }
        "compaction" => {
            copy(
                &mut out,
                &["summary", "beforeTokenCount", "afterTokenCount"],
            );
            out.insert(
                "driver".into(),
                get("driver").cloned().unwrap_or(Value::Null),
            );
            "compaction"
        }
        "handoff" => {
            copy(
                &mut out,
                &[
                    "contextHandoffId",
                    "fromProviderInstanceIds",
                    "toProviderInstanceId",
                    "fromModelSelections",
                    "toModel",
                    "strategy",
                    "summary",
                ],
            );
            out.insert("handoffStatus".into(), json!("ready"));
            "handoff"
        }
        "system_notice" => {
            copy(&mut out, &["message", "severity"]);
            "system_notice"
        }
        "error" => {
            copy(&mut out, &["failure", "retry"]);
            "error"
        }
        "subagent" => {
            copy(
                &mut out,
                &[
                    "subagentId",
                    "origin",
                    "driver",
                    "providerInstanceId",
                    "prompt",
                    "progress",
                ],
            );
            out.insert(
                "result".into(),
                get("result").cloned().unwrap_or(Value::Null),
            );
            out.insert("childThreadId".into(), mapped_thread("childThreadId"));
            "subagent"
        }
        // GOAT 2 has no stop-request rows: the stop and its answer read as notices.
        "run_interrupt_request" | "run_interrupt_result" => {
            copy(&mut out, &["message"]);
            "system_notice"
        }
        _ => return None,
    };
    out.insert("type".into(), json!(kind));
    let decode = |out: &Map<String, Value>| {
        serde_json::from_value::<TurnItem>(Value::Object(out.clone()))
            .ok()
            .filter(|i| !matches!(i.body, TurnItemBody::Unknown(_)))
    };
    decode(&out).or_else(|| {
        for key in OPTIONAL_DETAIL {
            out.remove(key);
        }
        decode(&out)
    })
}

/// An assistant message of a run whose items GOAT 1 archived, as an item.
fn assistant_from_message(
    message: &Value,
    thread: &ThreadId,
    run: &RunId,
    ordinal: usize,
) -> Option<TurnItem> {
    let id = str_of(message, "id")?;
    let at = str_of(message, "updatedAt").or_else(|| str_of(message, "createdAt"))?;
    serde_json::from_value(json!({
        "id": id, "threadId": thread.as_str(), "runId": run.as_str(),
        "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
        "parentItemId": null, "ordinal": ordinal, "status": "completed", "title": null,
        "startedAt": null, "completedAt": at, "updatedAt": at,
        "type": "assistant_message", "messageId": id,
        "text": str_of(message, "text").unwrap_or_default(), "streaming": false,
    }))
    .ok()
}
