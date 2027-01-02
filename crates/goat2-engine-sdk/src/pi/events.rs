//! Pi RPC event projection. Ported from v1 `provider-pi/src/server/adapter.ts`
//! (916b5ccc1b2), `extensionDialog.ts`, `piContentText.ts`, and `piToolOutput.ts`.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::event_redaction::{EngineEventRedactor, EngineRedaction};
use goat2_contracts::{
    EngineItemLocator, ItemId, MessageId, NativeItemRef, NativeRefStrength, ProviderRetry,
    ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::EngineEvent;
use serde_json::Value;

struct Stream {
    id: String,
    text: String,
    reasoning: bool,
    done: bool,
}

struct Tool {
    name: String,
    args: Value,
    parent: Option<String>,
    active: bool,
    /// The place in its turn and the start time its running item was shown with.
    shown: Option<(u32, String)>,
}

pub(super) struct Translator {
    thread_id: ThreadId,
    engine_ref: String,
    driver: &'static str,
    provider_instance_id: String,
    /// The session's secrets and the shared rules, for what no later pass redacts: a running item
    /// and a subagent's steps.
    redaction: Arc<EngineRedaction>,
    /// The same for every event that leaves, with the text it still holds back.
    redactor: EngineEventRedactor,
    /// The session's folder and the home folder, for the paths of the engine's file tools.
    folders: Option<(PathBuf, Option<PathBuf>)>,
    ordinal: u32,
    message: u64,
    streams: BTreeMap<u64, Stream>,
    tools: HashMap<String, Tool>,
    command_output_bytes: HashMap<String, u64>,
    pending: HashSet<String>,
    session_pending: HashSet<String>,
    compaction: Option<String>,
    interrupted: bool,
    /// The turn already showed text or finished a tool.
    progress: bool,
    failure: Option<String>,
    thinking: goat2_engine_api::EmptyThinkingGuard,
    /// The model sent nothing but empty thinking: the turn fails however the engine ends it.
    looping: bool,
    /// The engine has yet to be told to stop for that.
    thinking_stop: bool,
    echo_loop: goat2_engine_api::EchoLoopBreaker,
    /// The response entered a streaming echo loop and is stopped without ending the session.
    echo_looping: bool,
    /// The engine has yet to be told to abort the echoing response.
    echo_loop_stop: bool,
    /// Session-scoped flag recording whether any response triggered an echo loop before compaction.
    session_echo_loop_seen: bool,
    /// Opt-in staged recovery coordinator for mid-session `policy_refusal` failures.
    refusal_recovery: goat2_engine_api::PolicyRefusalRecoverySession,
    /// Session context entries tracked for opt-in staged refusal recovery.
    recovery_context: Vec<goat2_engine_api::ContextEntry>,
    /// Monotonic counter for synthetic recovery context entry ids.
    recovery_seq: u64,
    finished: bool,
    retry: Option<(ProviderRetry, String)>,
    /// Runs that go on after the call that started them, with that call and its turn.
    async_tools: HashMap<String, (String, String)>,
    /// Runs a status snapshot has listed, whether or not their call has ended yet.
    async_listed: HashSet<String>,
    /// The latest snapshot named every run there is.
    async_whole: bool,
    details: subagent_detail::SubagentDetails,
    async_latest: Vec<Value>,
    async_emitted: HashMap<(String, String), (String, String, String)>,
    context_window: Option<u64>,
    max_output_tokens: Option<u64>,
    last_live: Option<u64>,
    /// Session-scoped most recent observed token usage (persists across turns for pre-compaction).
    latest_used_tokens: Option<u64>,
    /// Monotonic counter incremented when compaction updates `latest_used_tokens`.
    compaction_generation: u64,
    message_usage: Option<Value>,
    compact_after: Option<u64>,
    omo: omo_work::OmoWork,
}

fn number(v: &Value, key: &str) -> Option<u64> {
    let n = v.get(key)?.as_f64()?.trunc().max(0.0);
    (n <= 9_007_199_254_740_991.0).then_some(n as u64)
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

const PI_FILE_CHANGE_PATCH_MAX_BYTES: usize = 64 * 1024;

fn build_pi_new_file_patch(
    file_path: &str,
    content: &str,
) -> (Option<u32>, Option<u32>, Option<String>, Option<bool>) {
    let clean = file_path.trim_start_matches('/');
    let clean = if clean.is_empty() { "file" } else { clean };
    let trailing_nl = content.ends_with('\n');
    let body = content.strip_suffix('\n').unwrap_or(content);
    let lines: Vec<&str> = if content.is_empty() {
        Vec::new()
    } else {
        body.split('\n').collect()
    };
    let additions = u32::try_from(lines.len()).ok();
    if content.len() > PI_FILE_CHANGE_PATCH_MAX_BYTES * 2 {
        return (additions, Some(0), None, Some(true));
    }
    let mut out = vec![
        format!("diff --git a/{clean} b/{clean}"),
        "new file mode 100644".to_owned(),
        "--- /dev/null".to_owned(),
        format!("+++ b/{clean}"),
    ];
    if !lines.is_empty() {
        out.push(format!("@@ -0,0 +1,{} @@", lines.len()));
        for line in &lines {
            out.push(format!("+{line}"));
        }
        if !trailing_nl {
            out.push("\\ No newline at end of file".to_owned());
        }
    }
    let patch = out.join("\n");
    if patch.len() > PI_FILE_CHANGE_PATCH_MAX_BYTES {
        (additions, Some(0), None, Some(true))
    } else {
        (additions, Some(0), Some(patch), None)
    }
}

fn content(v: &Value) -> String {
    if let Some(text) = v.as_str() {
        return text.to_owned();
    }
    v.as_array()
        .map(|a| {
            a.iter()
                .filter(|x| s(x, "type") == Some("text"))
                .filter_map(|x| s(x, "text"))
                .collect::<String>()
        })
        .unwrap_or_default()
}

// Match v1's structured-output budget before persisting extension-controlled data.
fn bounded(value: &Value) -> bool {
    fn visit(v: &Value, depth: usize, nodes: &mut usize, bytes: &mut usize) -> bool {
        if depth > 32 || *nodes == 0 {
            return false;
        }
        *nodes -= 1;
        let cost = match v {
            Value::Array(a) => {
                let Some(n) = 2usize.checked_add(a.len()) else {
                    return false;
                };
                if n > *bytes {
                    return false;
                }
                *bytes -= n;
                return a.iter().all(|x| visit(x, depth + 1, nodes, bytes));
            }
            Value::Object(o) => {
                if *bytes < 2 {
                    return false;
                }
                *bytes -= 2;
                for (key, val) in o {
                    let n = serde_json::to_string(key).unwrap_or_default().len() + 2;
                    if n > *bytes {
                        return false;
                    }
                    *bytes -= n;
                    if !visit(val, depth + 1, nodes, bytes) {
                        return false;
                    }
                }
                return true;
            }
            _ => serde_json::to_string(v).unwrap_or_default().len(),
        };
        if cost > *bytes {
            return false;
        }
        *bytes -= cost;
        true
    }
    visit(value, 0, &mut 4096, &mut (64 * 1024))
}
fn tool_output(result: &Value, name: &str) -> Option<Value> {
    let mut blocks = match result.get("content") {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(t)) => vec![serde_json::json!({"type":"text","text":t})],
        _ => vec![],
    };
    let mut structured = result.get("structuredContent");
    let details = &result["details"];
    let mcp = name.starts_with("mcp__")
        && s(details, "server").is_some()
        && s(details, "tool").is_some()
        && structured
            .and_then(|x| x.get("content"))
            .is_some_and(Value::is_array);
    if mcp {
        structured = structured.and_then(|x| x.get("structuredContent"));
    }
    let text = content(&Value::Array(blocks.clone()));
    if structured.and_then(Value::as_str) == Some(text.as_str()) {
        structured = None;
    }
    if name == "read"
        && let Some(Value::Object(obj)) = structured
    {
        let image = s(&Value::Object(obj.clone()), "type") == Some("image");
        let note = blocks
            .iter()
            .find(|b| s(b, "type") == Some("text"))
            .and_then(|b| s(b, "text"))
            .unwrap_or("");
        if image
            && obj
                .keys()
                .all(|k| matches!(k.as_str(), "type" | "data" | "mimeType" | "note"))
            && obj.get("note").and_then(Value::as_str) == Some(note)
            && blocks.iter().any(|b| {
                s(b, "type") == Some("image")
                    && b.get("data").and_then(Value::as_str).is_some()
                    && b.get("data") == obj.get("data")
                    && b.get("mimeType").and_then(Value::as_str).is_some()
                    && b.get("mimeType") == obj.get("mimeType")
            })
        {
            structured = None;
        }
    }
    if structured.is_some_and(|v| !bounded(v)) {
        blocks.push(serde_json::json!({"type":"text","text":"Structured output omitted because it exceeds the stored result limit."}));
        return Some(serde_json::json!({"content":blocks}));
    }
    if !mcp && structured.is_none() && blocks.iter().all(|b| s(b, "type") == Some("text")) {
        return (!text.is_empty()).then_some(Value::String(text));
    }
    let mut output = serde_json::json!({"content":blocks});
    if let Some(value) = structured {
        output["structuredContent"] = value.clone();
    }
    Some(output)
}

// UTC RFC3339 without an extra dependency. Based on the civil-from-days conversion.
pub(super) fn now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let z = seconds / 86400 + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + i64::from(m <= 2);
    let day = seconds % 86400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        day / 3600,
        day % 3600 / 60,
        day % 60
    )
}
impl Translator {
    pub(super) fn new(
        thread_id: ThreadId,
        engine_ref: String,
        driver: &'static str,
        provider_instance_id: String,
    ) -> Self {
        Self {
            thread_id,
            engine_ref,
            driver,
            provider_instance_id,
            redaction: Arc::default(),
            redactor: EngineEventRedactor::new(Arc::default()),
            folders: None,
            ordinal: 0,
            message: 0,
            streams: BTreeMap::new(),
            tools: HashMap::new(),
            command_output_bytes: HashMap::new(),
            pending: HashSet::new(),
            session_pending: HashSet::new(),
            compaction: None,
            interrupted: false,
            progress: false,
            failure: None,
            thinking: Default::default(),
            looping: false,
            thinking_stop: false,
            echo_loop: Default::default(),
            echo_looping: false,
            echo_loop_stop: false,
            session_echo_loop_seen: false,
            refusal_recovery: Default::default(),
            recovery_context: Vec::new(),
            recovery_seq: 0,
            finished: false,
            retry: None,
            async_tools: HashMap::new(),
            async_listed: HashSet::new(),
            async_whole: false,
            details: Default::default(),
            async_latest: Vec::new(),
            async_emitted: HashMap::new(),
            context_window: None,
            max_output_tokens: None,
            last_live: None,
            latest_used_tokens: None,
            compaction_generation: 0,
            message_usage: None,
            compact_after: None,
            omo: Default::default(),
        }
    }
    /// Attach the secrets to scrub, with the shared rules, from every event and streaming delta.
    pub(super) fn with_secrets(self, secrets: impl IntoIterator<Item = String>) -> Self {
        let secrets: Vec<String> = secrets
            .into_iter()
            .filter(|secret| !secret.trim().is_empty())
            .collect();
        self.with_redaction(
            EngineRedaction::default().with_extra_secrets(secrets.iter().map(String::as_str)),
        )
    }
    /// The session's whole redaction, where [Self::with_secrets] knows only the secrets.
    pub(super) fn with_redaction(mut self, redaction: EngineRedaction) -> Self {
        self.redaction = Arc::new(redaction);
        self.redactor = EngineEventRedactor::new(Arc::clone(&self.redaction));
        self
    }
    pub(super) fn with_folders(mut self, cwd: PathBuf, home: Option<PathBuf>) -> Self {
        self.folders = Some((cwd, home));
        self
    }
    /// An asynchronous subagent run of this session has not ended.
    pub(super) fn has_async_runs(&self) -> bool {
        !self.async_tools.is_empty()
    }
    pub(super) fn start_turn(&mut self) {
        self.ordinal = 0;
        self.message = 0;
        self.streams.clear();
        // Text an earlier turn held back goes with it.
        self.redactor = EngineEventRedactor::new(Arc::clone(&self.redaction));
        self.tools.clear();
        self.command_output_bytes.clear();
        self.compaction = None;
        self.interrupted = false;
        self.progress = false;
        self.failure = None;
        self.thinking = Default::default();
        self.looping = false;
        self.thinking_stop = false;
        self.echo_loop.reset();
        self.echo_looping = false;
        self.echo_loop_stop = false;
        self.finished = false;
        self.retry = None;
        self.last_live = None;
        self.message_usage = None;
        self.compact_after = None;
    }
    pub(super) fn set_model(&mut self, model: &Value) {
        self.set_omo_provider(model);
        self.context_window = number(model, "contextWindow").filter(|n| *n > 0);
        self.max_output_tokens = number(model, "maxTokens").filter(|n| *n > 0);
    }
    /// What a turn that sends `pending_tokens` needs of the context window.
    pub(super) fn turn_budget(
        &self,
        pending_tokens: u64,
    ) -> Option<super::pre_compaction::TurnBudget> {
        Some(super::pre_compaction::TurnBudget {
            usage: super::pre_compaction::ContextUsageSnapshot {
                used_tokens: self.latest_used_tokens?,
                context_window: self.context_window?,
            },
            max_output_tokens: self.max_output_tokens,
            pending_tokens,
        })
    }
    pub(super) fn compaction_generation(&self) -> u64 {
        self.compaction_generation
    }
    pub(super) fn record_pre_compaction_after(&mut self, tokens_after: Option<u64>) {
        self.latest_used_tokens = tokens_after;
        self.compaction_generation = self.compaction_generation.saturating_add(1);
    }
    fn usage_event(&self, turn: &str, used: u64, max: u64) -> Option<EngineEvent> {
        let mut usage = serde_json::json!({"usedTokens":used,"maxTokens":max});
        if let Some(Value::Object(fields)) = &self.message_usage {
            usage.as_object_mut()?.extend(fields.clone());
        }
        Some(EngineEvent::TokenUsage {
            turn_id: Some(turn.to_owned()),
            usage: serde_json::from_value(usage).ok()?,
        })
    }
    pub(super) fn stats_usage(&mut self, stats: &Value, turn: &str) -> Option<EngineEvent> {
        let context = &stats["contextUsage"];
        let max = number(context, "contextWindow").filter(|n| *n > 0)?;
        let used = number(context, "tokens").or(self.compact_after)?;
        self.context_window = Some(max);
        self.latest_used_tokens = Some(used);
        self.usage_event(turn, used, max)
    }
    /// The engine's name as a person sees it.
    pub(super) fn name(&self) -> &'static str {
        match self.driver {
            "omo" => "OmO",
            "mhc" => "mhc",
            _ => "Pi",
        }
    }
    /// Ends the turn as failed with a reason GOAT wrote (fixed text, never Pi's).
    pub(super) fn fail(&mut self, reason: &str) {
        self.failure = Some(reason.to_owned());
    }
    pub(super) fn interrupt(&mut self) {
        self.interrupted = true;
    }
    /// The turn ends for its loop of empty thinking, whatever the engine still does in it.
    pub(super) fn is_looping(&self) -> bool {
        self.looping
    }
    /// True once when the engine has to be told to stop its loop of empty thinking.
    pub(super) fn take_thinking_stop(&mut self) -> bool {
        std::mem::take(&mut self.thinking_stop)
    }
    /// True once when the engine has to be told to abort an echoing response.
    pub(super) fn take_echo_loop_stop(&mut self) -> bool {
        std::mem::take(&mut self.echo_loop_stop)
    }
    /// Whether this session previously triggered an echo loop (used to sanitize compaction input).
    pub(super) fn had_echo_loop_in_session(&self) -> bool {
        self.session_echo_loop_seen
    }
    /// Enables or configures opt-in staged recovery for mid-session `policy_refusal` failures.
    #[cfg(test)]
    pub(super) fn with_policy_refusal_recovery(
        mut self,
        config: goat2_engine_api::PolicyRefusalRecoveryConfig,
    ) -> Self {
        self.refusal_recovery = goat2_engine_api::PolicyRefusalRecoverySession::new(config);
        self
    }
    pub(super) fn record_context_entry(
        &mut self,
        turn_id: &str,
        kind: goat2_engine_api::ContextEntryKind,
    ) {
        self.recovery_seq = self.recovery_seq.saturating_add(1);
        self.recovery_context.push(goat2_engine_api::ContextEntry {
            entry_id: format!("ctx:{turn_id}:{}", self.recovery_seq),
            turn_id: turn_id.to_owned(),
            kind,
        });
    }
    pub(super) fn record_user_prompt(&mut self, turn_id: &str, input_id: &str, text: &str) {
        self.record_context_entry(
            turn_id,
            goat2_engine_api::ContextEntryKind::UserPrompt {
                input_id: input_id.to_owned(),
                text: text.to_owned(),
            },
        );
    }
    #[cfg(test)]
    pub(super) fn stage_policy_refusal_recovery(
        &mut self,
        refused_turn_id: &str,
    ) -> Result<&goat2_engine_api::StagedRefusalPlan, goat2_engine_api::RefusalRecoveryError> {
        let failure = goat2_engine_api::policy_refusal_failure(
            goat2_engine_api::policy_refusal_message(self.name()),
        );
        self.refusal_recovery
            .stage_recovery(&self.recovery_context, refused_turn_id, &failure)
    }
    #[cfg(test)]
    pub(super) fn commit_policy_refusal_recovery(
        &mut self,
    ) -> Result<goat2_engine_api::CommittedRefusalRecovery, goat2_engine_api::RefusalRecoveryError>
    {
        let committed = self.refusal_recovery.commit()?;
        self.recovery_context = committed.recovered_entries.clone();
        let refusal = goat2_engine_api::policy_refusal_message(self.name());
        if self.failure.as_ref() == Some(&refusal) {
            self.failure = None;
        }
        Ok(committed)
    }
    pub(super) fn may_execute_tool_call(&self, call_id: &str) -> bool {
        self.refusal_recovery.may_execute_tool_call(call_id)
    }
    pub(super) fn cancel_interrupt(&mut self) {
        self.interrupted = false;
    }
    /// Call after a request has been resolved or expires. The driver owns RPC replies and timeouts.
    pub(super) fn close_request(&mut self, key: &str) -> Option<EngineEvent> {
        (self.pending.remove(key) || self.session_pending.remove(key)).then(|| {
            EngineEvent::RequestClosed {
                key: key.to_owned(),
            }
        })
    }
    pub(super) fn session_request(&mut self, record: &Value) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        self.request(&mut events, record, "session");
        if let Some(key) = s(record, "id")
            && self.pending.remove(key)
        {
            self.session_pending.insert(key.to_owned());
        }
        self.apply_redaction(events)
    }
    fn item_id(turn: &str, native: &str) -> ItemId {
        ItemId::new(format!("pi:{}:{}:{}", turn.len(), turn, native))
    }
    fn item(
        &mut self,
        turn: &str,
        native: &str,
        status: TurnItemStatus,
        title: Option<String>,
        body: TurnItemBody,
        parent: Option<&str>,
    ) -> TurnItem {
        let at = now();
        let ordinal = self.ordinal;
        self.ordinal = self.ordinal.saturating_add(1);
        TurnItem {
            id: Self::item_id(turn, native),
            thread_id: self.thread_id.clone(),
            run_id: None,
            provider_thread_id: Some(self.engine_ref.clone()),
            provider_turn_id: Some(turn.to_owned()),
            native_item_ref: Some(NativeItemRef {
                driver: self.driver.into(),
                native_id: Some(native.to_owned()),
                strength: NativeRefStrength::Strong,
                fingerprint: None,
                ordinal: None,
                auto_review: None,
            }),
            parent_item_id: parent.map(|p| Self::item_id(turn, p)),
            ordinal,
            status: status.clone(),
            title,
            started_at: Some(at.clone()),
            completed_at: (status != TurnItemStatus::Waiting && status != TurnItemStatus::Running)
                .then(|| at.clone()),
            updated_at: at,
            body,
        }
    }
    fn emit(
        &mut self,
        turn: &str,
        native: &str,
        status: TurnItemStatus,
        title: Option<String>,
        body: TurnItemBody,
        parent: Option<&str>,
    ) -> EngineEvent {
        let item = self.item(turn, native, status, title, body, parent);
        EngineEvent::ItemCompleted {
            turn_id: turn.into(),
            item: Box::new(item),
            locator: Some(EngineItemLocator {
                turn_id: turn.into(),
                item_id: native.into(),
            }),
        }
    }
    fn finish_stream(
        &mut self,
        turn: &str,
        index: u64,
        replacement: Option<&str>,
    ) -> Option<EngineEvent> {
        let stream = self.streams.get_mut(&index)?;
        if stream.done {
            return None;
        }
        stream.done = true;
        if let Some(text) = replacement.filter(|t| !t.is_empty()) {
            stream.text = text.into();
        }
        if !stream.reasoning && self.echo_looping {
            let cleaned = self.echo_loop.sanitize_for_compaction(&stream.text);
            stream.text = cleaned.text;
            if stream.text.trim().is_empty() {
                return None;
            }
        }
        if stream.text.is_empty() {
            return None;
        }
        let (id, text, reasoning) = (stream.id.clone(), stream.text.clone(), stream.reasoning);
        let body = if reasoning {
            TurnItemBody::Reasoning {
                text,
                streaming: false,
            }
        } else {
            TurnItemBody::AssistantMessage {
                phase: None,
                delivery: None,
                message_id: MessageId::new(Self::item_id(turn, &id).0),
                text,
                attachments: None,
                streaming: false,
            }
        };
        Some(self.emit(turn, &id, TurnItemStatus::Completed, None, body, None))
    }
    fn finish_streams(&mut self, turn: &str) -> Vec<EngineEvent> {
        let indices: Vec<_> = self.streams.keys().copied().collect();
        indices
            .into_iter()
            .filter_map(|i| self.finish_stream(turn, i, None))
            .collect()
    }
    pub(super) fn translate(&mut self, record: &Value, turn_id: &str) -> Vec<EngineEvent> {
        let out = self.translate_raw(record, turn_id);
        self.apply_redaction(out)
    }
}

mod dialogs;
#[cfg(test)]
mod mhc_permission_tests;
#[cfg(test)]
mod no_raw_text_tests;
mod omo_work;
#[cfg(test)]
mod provider_stop_tests;
mod redact;
mod requests;
#[cfg(test)]
mod retry_tests;
#[cfg(test)]
mod schema_failure_tests;
mod subagent_detail;
mod tool_items;
pub(super) use dialogs::{
    PermissionPrompt, Unattended, asked_questions, gate_signal, question_reply, take_call_id,
    unattended,
};
mod translate;
