//! One isolated screen/code-cell process. The caller owns its thread and turn lifecycle.
use serde_json::{Value, json};
#[cfg(not(windows))]
use std::process::Stdio;
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[cfg(not(windows))]
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{Semaphore, watch},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

const FRAME_LIMIT: u64 = 1024 * 1024;
const RESULT_WRAPPER_BYTES: usize = r#"{"v":}"#.len();
const CODE_TRUNCATED_PREVIEW_MAX_BYTES: usize = 4096;
const CODE_CURSOR_KEYS: &[&str] = &[
    "nextCursor",
    "nextTextOffset",
    "nextOffset",
    "nextBefore",
    "afterSequence",
    "cursor",
];
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const BACKSTOP: Duration = Duration::from_secs(2);
const NEEDS_HUMAN_ABORT_WAIT: Duration = Duration::from_millis(500);
const MAX_WINDOWS_OPENED: usize = 64;

#[derive(Default)]
struct OpenedWindowsTracker {
    entries: Vec<Value>,
    seen: std::collections::BTreeSet<String>,
    truncated: bool,
    unverified: bool,
}

impl OpenedWindowsTracker {
    fn collect(&mut self, value: &Value) {
        if value.get("windowsOpenedTruncated") == Some(&Value::Bool(true)) {
            self.truncated = true;
        }
        if value.get("windowsOpenedUnverified") == Some(&Value::Bool(true)) {
            self.unverified = true;
        }
        if let Some(items) = value.get("windowsOpened").and_then(Value::as_array) {
            for item in items {
                let key = item
                    .get("window_id")
                    .or_else(|| item.get("windowId"))
                    .and_then(|v| {
                        v.as_u64()
                            .map(|n| n.to_string())
                            .or_else(|| v.as_str().map(str::to_owned))
                    })
                    .or_else(|| item.as_u64().map(|n| n.to_string()))
                    .or_else(|| item.as_str().map(str::to_owned))
                    .unwrap_or_else(|| item.to_string());
                self.push(key, item.clone());
            }
        }
        for field in ["_observed", "e"] {
            if let Some(lines) = value.get(field).and_then(Value::as_array) {
                for line in lines.iter().filter_map(Value::as_str) {
                    if let Some(id_str) = line.strip_prefix("observed:window_opened:")
                        && !id_str.is_empty()
                        && id_str.len() <= 16
                        && id_str.bytes().all(|b| b.is_ascii_digit())
                    {
                        let entry = match id_str.parse::<u64>() {
                            Ok(wid) => json!({"window_id": wid}),
                            Err(_) => json!({"window_id": id_str}),
                        };
                        self.push(id_str.to_owned(), entry);
                    }
                }
            }
        }
    }

    fn push(&mut self, key: String, item: Value) {
        if self.seen.contains(&key) {
            return;
        }
        if self.entries.len() >= MAX_WINDOWS_OPENED {
            self.truncated = true;
            return;
        }
        self.seen.insert(key);
        self.entries.push(item);
    }

    fn apply_to_frame(&self, frame: &mut Value) {
        if let Some(obj) = frame.as_object_mut() {
            if !self.entries.is_empty() {
                obj.insert("windowsOpened".into(), json!(self.entries));
            }
            if self.truncated {
                obj.insert("windowsOpenedTruncated".into(), json!(true));
            }
            if self.unverified {
                obj.insert("windowsOpenedUnverified".into(), json!(true));
            }
        }
    }
}

fn record_screen_call(
    actions: &std::sync::Mutex<super::supervisor::CellActions>,
    frame: &Value,
    response: &Value,
    started: std::time::Instant,
) {
    let method = frame["method"].as_str().unwrap_or_default();
    let Some(verb) = goat2_contracts::screen_call_verb(method) else {
        return;
    };
    let error = response.get("error");
    let hoisted_category = response
        .get("result")
        .and_then(|r| r.get("c"))
        .and_then(Value::as_str);
    let outcome = if let Some(error) = error {
        if error.get("effectStarted").and_then(Value::as_bool) == Some(false) {
            "refused"
        } else {
            "unknown_outcome"
        }
    } else {
        let v = &response["result"]["v"];
        match hoisted_category.or_else(|| {
            v.get("category")
                .or_else(|| v.get("verdict"))
                .and_then(Value::as_str)
        }) {
            Some("confirmed") => "confirmed",
            Some("suspected_noop") => "suspected_noop",
            Some("refused") => "refused",
            Some("partial") => "partial",
            Some("unverifiable") => "unverifiable",
            _ => {
                if matches!(verb, "observe") {
                    "confirmed"
                } else {
                    "unverifiable"
                }
            }
        }
    };
    let mut actions = actions.lock().unwrap();
    if actions.calls.len() >= 32 {
        return;
    }
    let shortcut = if method == "press_key" {
        let args = frame["args"].as_array().and_then(|a| a.first());
        args.and_then(|a| {
            let key = a.get("key")?.as_str()?;
            let key = match key.to_ascii_lowercase().as_str() {
                "esc" | "escape" => "Escape".to_owned(),
                "enter" => "Enter".to_owned(),
                "return" => "Return".to_owned(),
                "tab" => "Tab".to_owned(),
                " " | "space" => "Space".to_owned(),
                "backspace" => "Backspace".to_owned(),
                "delete" => "Delete".to_owned(),
                "home" => "Home".to_owned(),
                "end" => "End".to_owned(),
                "pageup" => "PageUp".to_owned(),
                "pagedown" => "PageDown".to_owned(),
                "arrowup" | "up" => "Up".to_owned(),
                "arrowdown" | "down" => "Down".to_owned(),
                "arrowleft" | "left" => "Left".to_owned(),
                "arrowright" | "right" => "Right".to_owned(),
                k if k.starts_with('f') && k[1..].parse::<u8>().is_ok() => k.to_ascii_uppercase(),
                _ => key.to_ascii_lowercase(),
            };
            let mut mods = Vec::new();
            for m in a
                .get("modifiers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let m = match m.as_str()?.to_ascii_lowercase().as_str() {
                    "meta" | "command" | "cmd" => "cmd",
                    "control" | "ctrl" => "ctrl",
                    "alt" | "option" => "alt",
                    "shift" => "shift",
                    _ => return None,
                };
                if !mods.contains(&m) {
                    mods.push(m);
                }
            }
            mods.sort_by_key(|m| match *m {
                "cmd" => 0,
                "ctrl" => 1,
                "alt" => 2,
                _ => 3,
            });
            let label = mods
                .into_iter()
                .chain(std::iter::once(key.as_str()))
                .collect::<Vec<_>>()
                .join("+");
            goat2_contracts::safe_screen_shortcut(&label)
        })
    } else {
        None
    };
    // The aggregate target list is not keyed by target ref; avoid misattributing a call.
    let subject = None;
    actions.calls.push(goat2_contracts::ScreenCallMeta {
        method: method.to_owned(),
        verb: verb.to_owned(),
        subject,
        shortcut,
        outcome: outcome.to_owned(),
        error_code: error
            .and_then(|e| e.get("code"))
            .and_then(Value::as_str)
            .or_else(|| {
                (outcome == "refused")
                    .then(|| {
                        response
                            .get("result")
                            .and_then(|r| r.get("r"))
                            .and_then(|r| r.get("refusalCode").or_else(|| r.get("code")))
                            .and_then(Value::as_str)
                    })
                    .flatten()
            })
            .map(str::to_owned),
        duration_ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
    });
}

/// Classifies uncaught guest JS exceptions (e.g. `TypeError`, `ReferenceError`) as
/// `"script_error"` instead of letting callers default them to `"downstream_failure"` (`DF-801`).
fn classify_script_error_frame(frame: &mut Value) {
    if frame.get("status").and_then(Value::as_str) != Some("failed") {
        return;
    }
    let Some(error) = frame.get_mut("error").and_then(Value::as_object_mut) else {
        return;
    };
    if error.get("code").and_then(Value::as_str).is_some() {
        return;
    }
    let msg = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if matches!(
        msg,
        "Host calls remain unawaited."
            | "A promise remains suspended; reset is required."
            | "Promise tracking limit reached; reset is required."
    ) {
        return;
    }
    error.insert("code".into(), json!("script_error"));
}

/// Serializes an [super::app_port::AppError] into a JSON-RPC error frame, preserving PII-safe
/// structured metadata (`refused`, `detail`, `rawCode`, `recoveryAction`, `retryAfterMs`).
fn serialize_app_error(error: &super::app_port::AppError) -> Value {
    let landed = error.effect().may_have_landed();
    let mut err = serde_json::Map::new();
    err.insert("code".into(), json!(error.code()));
    err.insert("message".into(), json!(error.message()));
    if let Some(next_step) = error.next_step() {
        err.insert("nextStep".into(), json!(next_step));
    }
    err.insert("effectStarted".into(), json!(landed));
    err.insert("safety".into(), json!({"possibleCommit": landed}));
    if let Some(refused) = error.refused() {
        err.insert("refused".into(), json!(refused));
    }
    if let Some(detail) = error.detail() {
        err.insert("detail".into(), json!(detail.as_str()));
    }
    if let Some(raw_code) = error.raw_code() {
        err.insert("rawCode".into(), json!(raw_code.as_str()));
    }
    if let Some(action) = error.recovery_action() {
        err.insert("recoveryAction".into(), json!(action));
    }
    if let Some(ms) = error.retry_after_ms() {
        err.insert("retryAfterMs".into(), json!(ms));
    }
    json!({"error": Value::Object(err)})
}

/// Serializes a [super::phone_port::PhoneError] into a JSON-RPC error frame, preserving PII-safe
/// structured metadata (`detail`, `rawCode`, `recoveryAction`) and conservative effect flags.
fn serialize_phone_error(error: &super::phone_port::PhoneError) -> Value {
    let landed = error.effect().may_have_landed();
    let mut err = serde_json::Map::new();
    err.insert("code".into(), json!(error.code()));
    err.insert("message".into(), json!(error.message()));
    if let Some(next_step) = error.next_step() {
        err.insert("nextStep".into(), json!(next_step));
    }
    err.insert("effectStarted".into(), json!(landed));
    err.insert("nothingSent".into(), json!(!landed));
    err.insert("safety".into(), json!({"possibleCommit": landed}));
    if let Some(detail) = error.detail() {
        err.insert("detail".into(), json!(detail.as_str()));
    }
    if let Some(raw_code) = error.raw_code() {
        err.insert("rawCode".into(), json!(raw_code.as_str()));
    }
    if let Some(action) = error.recovery_action() {
        err.insert("recoveryAction".into(), json!(action));
    }
    json!({"error": Value::Object(err)})
}

/// Outcome of hoisting an [super::app_port::AppReply] into the cell wire envelope (`c`/`w`/`e`/`r`).
struct FormattedAppReply {
    response: Value,
    /// True if this reply must halt remaining calls in the active batch.
    halts_batch: bool,
    /// True if this reply must halt subsequent effecting calls in the entire cell.
    halts_cell: bool,
}

/// Hoists `AppReply` verdict metadata (`c`, `w`, `e`, `r`) to the top-level `result` object
/// (matching `tabs.rs`), strips `waitFor` metadata leakage (`DF-607`), promotes `partial` /
/// non-recoverable `refused` (`FAILED_CATEGORIES`, `DF-401`/`DF-406`), and passes Tier 2
/// `recoverable: true` refusals through without halting (`DF-806`).
fn format_app_reply_response(
    method: super::app_port::AppMethod,
    reply: &mut super::app_port::AppReply,
) -> FormattedAppReply {
    let is_input_envelope = reply.value.as_object().is_some_and(|m| {
        m.get("category").and_then(Value::as_str).is_some() && m.contains_key("result")
    });
    if is_input_envelope {
        let mut map = reply.value.take().as_object().cloned().unwrap_or_default();
        let category = map
            .remove("category")
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "unverifiable".to_owned());
        let mut inner_value = map.remove("result").unwrap_or(Value::Null);
        if let Some(settle) = map.remove("settle")
            && let Some(obj) = inner_value.as_object_mut()
        {
            obj.insert("settle".into(), settle);
        }
        let warnings: Vec<Value> = map
            .remove("warnings")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let evidence: Vec<Value> = map
            .remove("evidence")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let refusal = map.remove("refusal");

        if category == "partial" {
            let not_sent_focus = warnings.iter().any(|w| {
                w.as_str()
                    .is_some_and(|s| s.contains("no text or keys were sent"))
            });
            let message = if not_sent_focus {
                "Target focus was not confirmed; a focus action may have been sent, but no text or keys were sent."
            } else {
                "The action only partially completed; its effect is uncertain."
            };
            return FormattedAppReply {
                response: json!({
                    "error": {
                        "code": "unknown_outcome",
                        "message": message,
                        "nextStep": "Observe the window before acting again; do not blindly resend.",
                        "effectStarted": true,
                        "safety": {"possibleCommit": true},
                        "recoveryAction": "use_different_tool",
                        "evidence": evidence,
                    }
                }),
                halts_batch: true,
                halts_cell: true,
            };
        }

        if category == "refused" {
            let is_recoverable = refusal
                .as_ref()
                .and_then(|r| r.get("recoverable"))
                .and_then(Value::as_bool)
                == Some(true);
            if is_recoverable {
                let mut result = serde_json::Map::new();
                result.insert("v".into(), inner_value);
                result.insert("c".into(), json!("refused"));
                result.insert("e".into(), Value::Array(evidence));
                if !warnings.is_empty() {
                    result.insert("w".into(), Value::Array(warnings));
                }
                if let Some(r) = refusal {
                    result.insert("r".into(), r);
                }
                return FormattedAppReply {
                    response: json!({"result": Value::Object(result)}),
                    halts_batch: true,
                    halts_cell: false,
                };
            }
            return FormattedAppReply {
                response: json!({
                    "error": {
                        "code": "downstream_failure",
                        "message": "The driver refused the input before it reached the app.",
                        "nextStep": "Observe the window and try an alternative approach.",
                        "effectStarted": false,
                        "safety": {"possibleCommit": false},
                        "evidence": evidence,
                    }
                }),
                halts_batch: true,
                halts_cell: false,
            };
        }

        let mut result = serde_json::Map::new();
        result.insert("v".into(), inner_value);
        result.insert("c".into(), json!(category));
        result.insert("e".into(), Value::Array(evidence));
        if !warnings.is_empty() {
            result.insert("w".into(), Value::Array(warnings));
        }
        return FormattedAppReply {
            response: json!({"result": Value::Object(result)}),
            halts_batch: category == "suspected_noop",
            halts_cell: false,
        };
    }

    if matches!(
        method,
        super::app_port::AppMethod::WaitFor | super::app_port::AppMethod::VerifyState
    ) && let Some(map) = reply.value.as_object_mut()
        && map.contains_key("category")
    {
        let category = map.remove("category");
        let evidence = map.remove("evidence");
        let mut result = serde_json::Map::new();
        result.insert("v".into(), reply.value.clone());
        if let Some(c) = category {
            result.insert("c".into(), c);
        }
        if let Some(e) = evidence {
            result.insert("e".into(), e);
        }
        return FormattedAppReply {
            response: json!({"result": Value::Object(result)}),
            halts_batch: false,
            halts_cell: false,
        };
    }

    FormattedAppReply {
        response: json!({"result": {"v": reply.value}}),
        halts_batch: false,
        halts_cell: false,
    }
}

fn extract_batch_meta(frame: &Value) -> Option<(usize, usize)> {
    let batch = frame
        .get("args")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|a| a.get("batch"))
        .and_then(Value::as_object)?;
    let index = batch.get("index")?.as_u64()? as usize;
    let size = batch.get("size")?.as_u64()? as usize;
    ((2..=16).contains(&size) && index < size).then_some((index, size))
}

fn not_run_response(halted_by: u64) -> Value {
    json!({
        "error": {
            "code": "not_run",
            "message": format!("Call {halted_by} in this cell failed, so this call did not run."),
            "nextStep": "Observe in a new cell before acting again.",
            "effectStarted": false,
            "safety": {"possibleCommit": false}
        }
    })
}

/// Maximum screen calls admitted per screen cell while keeping atomic batch caps (16) and cell
/// wall-clock deadlines intact so multi-step browser E2E flows complete in one cell.
const SCREEN_CALLS_PER_CELL_MAX: u32 = 64;

struct CallBudget {
    used: u32,
    max: u32,
}

impl Default for CallBudget {
    fn default() -> Self {
        Self::new(SCREEN_CALLS_PER_CELL_MAX)
    }
}

impl CallBudget {
    fn new(max: u32) -> Self {
        Self { used: 0, max }
    }

    fn admit(&mut self) -> bool {
        if self.used >= self.max {
            return false;
        }
        self.used += 1;
        true
    }
}

#[derive(Default)]
pub(super) struct Bindings {
    pub(super) turn: String,
    refs: std::collections::HashMap<String, StoredRef>,
    /// Phone targetRefs minted this turn ([super::phone_port]).
    phones: std::collections::HashMap<String, StoredPhoneRef>,
    /// Tab targetRefs minted this turn ([super::tabs]).
    pub(super) tabs: std::collections::HashMap<String, super::tabs::StoredTab>,
    /// Maps minted tab targetRef id -> desktop tabId for `ScreenTargetLabel.tab_id` attribution.
    tab_ids: std::collections::HashMap<String, String>,
    /// Cursor targets touched in the active turn for cell settlement and run cancellation cleanup.
    pub(super) cursor_targets: Vec<crate::cursor::ScreenTargetRef>,
}

/// A host-minted phone targetRef. Kept separate from app and tab bindings so all three surfaces
/// coexist cleanly inside one cell without target-id collisions.
struct StoredPhoneRef {
    minted: Value,
    binding: super::phone_port::PhoneBinding,
    highest_generation: u64,
}

/// A host-minted app targetRef. The host is the only validator: a cell ref is accepted when
/// every field except generation equals the minted ref and its generation lies between the
/// minted one and the highest generation an engine reply carried for this id (owner ruling;
/// whether an older generation is still valid is the engine's call).
struct StoredRef {
    minted: Value,
    binding: super::app_port::AppBinding,
    highest_generation: u64,
}

fn generation(reference: &Value) -> Option<u64> {
    reference.get("generation")?.as_u64()
}

fn without_generation(reference: &Value) -> Option<serde_json::Map<String, Value>> {
    let mut object = reference.as_object()?.clone();
    object.remove("generation");
    Some(object)
}

impl Bindings {
    pub(super) fn record_cursor_target(&mut self, target: crate::cursor::ScreenTargetRef) {
        if let Some(existing) = self.cursor_targets.iter_mut().find(|entry| {
            entry.thread_id == target.thread_id
                && entry.environment_id == target.environment_id
                && entry.run_id == target.run_id
                && entry.turn_id == target.turn_id
                && entry.id == target.id
                && entry.kind == target.kind
        }) {
            if target.generation > existing.generation {
                existing.generation = target.generation;
            }
            return;
        }
        self.cursor_targets.push(target);
    }

    fn mint(&mut self, id: String, minted: Value, binding: super::app_port::AppBinding) {
        let highest_generation = generation(&minted).unwrap_or(1);
        self.refs.insert(
            id,
            StoredRef {
                minted,
                binding,
                highest_generation,
            },
        );
    }

    fn resolve(
        &self,
        turn: &str,
        target: Option<&Value>,
        argument: Option<&Value>,
    ) -> Option<super::app_port::AppBinding> {
        let reference = target?;
        if self.turn != turn || argument != Some(reference) {
            return None;
        }
        let id = reference.get("id")?.as_str()?;
        let stored = self.refs.get(id)?;
        let wanted = generation(reference)?;
        let minted = generation(&stored.minted)?;
        (without_generation(reference)? == without_generation(&stored.minted)?
            && (minted..=stored.highest_generation).contains(&wanted))
        .then_some(stored.binding)
    }

    /// Record a higher generation an engine reply carried for the ref the host accepted for
    /// that same call (v1 bumps it when observe follows a sheet). Only that ref can be raised:
    /// a reply to a call on target A never raises target B, and a targetless call raises
    /// nothing. Looks at a targetRef at the top level of the reply value and under
    /// value.observation.
    fn learn(&mut self, accepted: Option<&Value>, value: &Value) {
        let Some(accepted_id) = accepted
            .and_then(|reference| reference.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        for reference in [
            value.get("targetRef"),
            value.get("observation").and_then(|o| o.get("targetRef")),
        ]
        .into_iter()
        .flatten()
        {
            let (Some(id), Some(seen), Some(shape)) = (
                reference.get("id").and_then(Value::as_str),
                generation(reference),
                without_generation(reference),
            ) else {
                continue;
            };
            if id != accepted_id {
                continue;
            }
            if let Some(stored) = self.refs.get_mut(id)
                && without_generation(&stored.minted).as_ref() == Some(&shape)
                && seen > stored.highest_generation
            {
                stored.highest_generation = seen;
            }
        }
    }

    fn mint_phone(&mut self, id: String, minted: Value, binding: super::phone_port::PhoneBinding) {
        let highest_generation = generation(&minted).unwrap_or(1);
        self.phones.insert(
            id,
            StoredPhoneRef {
                minted,
                binding,
                highest_generation,
            },
        );
    }

    fn resolve_phone(
        &self,
        turn: &str,
        target: Option<&Value>,
        argument: Option<&Value>,
    ) -> Option<super::phone_port::PhoneBinding> {
        let reference = target?;
        if self.turn != turn || argument != Some(reference) {
            return None;
        }
        let id = reference.get("id")?.as_str()?;
        let stored = self.phones.get(id)?;
        let wanted = generation(reference)?;
        let minted = generation(&stored.minted)?;
        (without_generation(reference)? == without_generation(&stored.minted)?
            && (minted..=stored.highest_generation).contains(&wanted))
        .then(|| stored.binding.clone())
    }

    fn update_phone_epoch(&mut self, accepted: Option<&Value>, control_epoch: Option<u64>) {
        let Some(accepted_id) = accepted
            .and_then(|reference| reference.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        if let Some(stored) = self.phones.get_mut(accepted_id) {
            stored.binding.control_epoch = control_epoch;
        }
    }

    fn learn_phone(&mut self, accepted: Option<&Value>, value: &Value) {
        let Some(accepted_id) = accepted
            .and_then(|reference| reference.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        let Some(reference) = value.get("targetRef") else {
            return;
        };
        let (Some(id), Some(seen), Some(shape)) = (
            reference.get("id").and_then(Value::as_str),
            generation(reference),
            without_generation(reference),
        ) else {
            return;
        };
        if id != accepted_id {
            return;
        }
        if let Some(stored) = self.phones.get_mut(id)
            && without_generation(&stored.minted).as_ref() == Some(&shape)
            && seen > stored.highest_generation
        {
            stored.highest_generation = seen;
        }
    }
}

#[cfg(unix)]
pub(super) async fn spawn_retry<T>(mut spawn: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut attempts = 0u64;
    loop {
        match spawn() {
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(20 * attempts)).await;
            }
            result => return result,
        }
    }
}

/// The app engine's refusal while computer-use permission waits for the person (P3-U G36).
pub const PERMISSION_PENDING: &str = "computer_use_permission_pending";

#[derive(Debug, thiserror::Error)]
pub enum ChildError {
    #[error("screen child I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("screen child sent an invalid frame")]
    Protocol,
    #[error("screen child deadline expired")]
    Deadline,
    #[error("screen child startup stopped")]
    StartupStopped,
}

/// Output of running a single cell on a `ScreenChild`.
#[derive(Debug)]
pub struct ChildRunOutput {
    pub frame: Value,
    pub needs_human: Option<Box<super::goat_port::CellNeedsHumanAbort>>,
    pub unknown_outcome: Option<(u32, String)>,
    pub poisoned: bool,
}

/// A booted child, killed when dropped. Only one cell may run at a time.
pub struct ScreenChild {
    #[cfg(not(windows))]
    child: Child,
    #[cfg(not(windows))]
    input: ChildStdin,
    #[cfg(not(windows))]
    output: BufReader<ChildStdout>,
    #[cfg(windows)]
    process: super::win_sandbox::platform::OwnedHandle,
    #[cfg(windows)]
    job: super::win_sandbox::platform::WinJobGuard,
    #[cfg(windows)]
    input: tokio::fs::File,
    #[cfg(windows)]
    output: BufReader<tokio::fs::File>,
    site_notes: Option<Arc<super::site_notes::SiteNotesStore>>,
    phone_engine: Option<Arc<dyn super::phone_port::PhoneEngine>>,
}

/// Per-run secret-vault policy enforced structurally at the host screen-cell dispatch boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SecretVaultPolicy {
    /// Normal authenticated agent turns: allow host-managed secret requests when configured.
    #[default]
    Allowed,
    /// Direct CLI REPL sessions: refuse all secret-vault autofill calls regardless of global
    /// `SecretRequests` state or guest property obfuscation.
    Disabled {
        /// Hands-free delegation guidance returned in `error.nextStep`.
        next_step: &'static str,
    },
}

pub struct CellRequest<'a> {
    pub run_id: &'a str,
    pub turn_id: &'a str,
    pub cell_id: &'a str,
    pub code: &'a str,
    pub reset: bool,
    pub limits: Value,
    pub wall_ms: u64,
    pub mode: super::goat_port::CellMode,
    pub code_ctx: Option<super::goat_port::CodeCellRunContext>,
    pub binding_hints: &'a super::ScreenBindingHints,
    pub upload_roots: &'a [PathBuf],
    /// The end of the Pool brain permit the cell runs under (GOAT2_POOL=1, the Pool's main bot), on
    /// the monotonic clock and as wall-clock milliseconds: the cell's own deadline is no later,
    /// counted from when it really starts (after any wait for a slot or a child), and every call
    /// after it is refused unsent. None when not gated.
    pub brain_deadline: Option<(std::time::Instant, u64)>,
}

/// The packaged helper sits next to the host executable.
pub fn helper_path() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .with_file_name(format!("goat2-screen-cell{}", std::env::consts::EXE_SUFFIX)))
}

async fn send_frame<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    frame: &Value,
) -> Result<(), ChildError> {
    let mut bytes = serde_json::to_vec(frame).map_err(|_| ChildError::Protocol)?;
    if bytes.len() as u64 > FRAME_LIMIT {
        return Err(ChildError::Protocol);
    }
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Cancel-safe frame reader for `tokio::select!`. Partial bytes stay in `buf` if the future is
/// dropped before a newline arrives.
async fn read_frame_cancel_safe<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> Result<Value, ChildError> {
    loop {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            if pos as u64 > FRAME_LIMIT {
                buf.clear();
                return Err(ChildError::Protocol);
            }
            let line: Vec<u8> = buf.drain(..=pos).collect();
            return serde_json::from_slice(&line).map_err(|_| ChildError::Protocol);
        }
        if buf.len() as u64 > FRAME_LIMIT {
            buf.clear();
            return Err(ChildError::Protocol);
        }
        let remaining = (FRAME_LIMIT as usize + 2).saturating_sub(buf.len());
        let n = reader.take(remaining as u64).read_until(b'\n', buf).await?;
        if n == 0 {
            return Err(ChildError::Protocol);
        }
    }
}

struct ParsedGoatCall {
    path: String,
    args: Value,
    is_describe: bool,
    is_task: bool,
    parallel: bool,
    line: Option<u32>,
}

fn parse_goat_call(method_name: &str, frame: &Value) -> Option<ParsedGoatCall> {
    let parallel = frame
        .get("parallel")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let line = frame
        .get("callLine")
        .or_else(|| frame.get("line"))
        .or_else(|| frame.get("callerLine"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let arr = frame.get("args").and_then(Value::as_array);
    match method_name {
        "goat.call" | "goat_call" => {
            // Check top-level `frame["path"]` FIRST (the wire format emitted by goat2-screen-cell)
            // so a tool argument named `path` (e.g. `workspace.read({ path: "README.md" })`) is
            // never confused with the tool path.
            let (path, args) = if let Some(p) = frame.get("path").and_then(Value::as_str) {
                (
                    p.to_owned(),
                    arr.and_then(|a| a.first())
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                )
            } else if let Some(p) = arr.and_then(|a| a.first()).and_then(Value::as_str) {
                (
                    p.to_owned(),
                    arr.and_then(|a| a.get(1))
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                )
            } else if let Some(obj) = arr.and_then(|a| a.first()).and_then(Value::as_object)
                && let Some(p) = obj.get("path").and_then(Value::as_str)
            {
                (
                    p.to_owned(),
                    obj.get("args").cloned().unwrap_or_else(|| json!({})),
                )
            } else {
                return Some(ParsedGoatCall {
                    path: String::new(),
                    args: json!({}),
                    is_describe: false,
                    is_task: false,
                    parallel,
                    line,
                });
            };
            let is_task = path == "task.create";
            Some(ParsedGoatCall {
                path,
                args,
                is_describe: false,
                is_task,
                parallel,
                line,
            })
        }
        "goat.describe" | "goat_describe" => {
            let first = arr.and_then(|a| a.first());
            let args = match first {
                Some(Value::String(query)) => json!({"query": query}),
                Some(other) => other.clone(),
                None => json!({}),
            };
            Some(ParsedGoatCall {
                path: "goat.describe".to_owned(),
                args,
                is_describe: true,
                is_task: false,
                parallel,
                line,
            })
        }
        "goat.task" | "goat_task" => {
            let args = arr
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or_else(|| json!({}));
            Some(ParsedGoatCall {
                path: "task.create".to_owned(),
                args,
                is_describe: false,
                is_task: true,
                parallel,
                line,
            })
        }
        _ => None,
    }
}

enum PreparedCodeReply {
    Value(Value),
    Error { error: Value, original: Value },
}

fn utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn build_code_reply_too_large_error(
    original_bytes: usize,
    max_bytes: usize,
    effect_started: bool,
) -> Value {
    let full = json!({
        "code": "reply_too_large",
        "message": "The tool reply exceeded the code cell's returnBytes limit.",
        "effectStarted": effect_started,
        "safety": { "possibleCommit": effect_started },
        "detail": {
            "originalBytes": original_bytes,
            "maxBytes": max_bytes,
            "hint": format!(
                "Tool reply ({original_bytes} bytes) exceeded the code cell returnBytes limit ({max_bytes} bytes). Narrow the query or request fewer fields."
            ),
        },
        "limit": {
            "originalBytes": original_bytes,
            "maxBytes": max_bytes,
        },
    });
    if serde_json::to_vec(&full).is_ok_and(|bytes| bytes.len() <= max_bytes) {
        return full;
    }
    let without_detail = json!({
        "code": "reply_too_large",
        "message": "The tool reply exceeded the code cell's returnBytes limit.",
        "effectStarted": effect_started,
        "safety": { "possibleCommit": effect_started },
        "limit": {
            "originalBytes": original_bytes,
            "maxBytes": max_bytes,
        },
    });
    if serde_json::to_vec(&without_detail).is_ok_and(|bytes| bytes.len() <= max_bytes) {
        return without_detail;
    }
    json!({
        "code": "reply_too_large",
        "message": "The tool reply exceeded the code cell's returnBytes limit.",
        "effectStarted": effect_started,
        "safety": { "possibleCommit": effect_started },
    })
}

fn fits_code_result_budget(candidate: &Value, max_return_bytes: usize) -> bool {
    serde_json::to_vec(&json!({"v": candidate})).is_ok_and(|bytes| bytes.len() <= max_return_bytes)
}

fn truncate_code_read_reply(
    value: &Value,
    serialized: &str,
    max_return_bytes: usize,
) -> Option<Value> {
    let original_bytes = serialized.len();
    let value_budget = max_return_bytes.saturating_sub(RESULT_WRAPPER_BYTES);
    if value_budget == 0 {
        return None;
    }

    let paging = crate::api::envelope::extract_paging_metadata(value).map(Value::Object);
    let cursor_entries: Vec<(&str, Value)> = value
        .as_object()
        .map(|obj| {
            CODE_CURSOR_KEYS
                .iter()
                .filter_map(|&k| obj.get(k).filter(|v| !v.is_null()).map(|v| (k, v.clone())))
                .collect()
        })
        .unwrap_or_default();
    let hint = format!(
        "Tool reply ({original_bytes} bytes) exceeded the code cell returnBytes limit ({max_return_bytes} bytes). Narrow the query, request fewer items/fields, or paginate."
    );

    let build_candidate =
        |preview: Option<&str>, include_hint: bool, include_paging: bool, include_cursors: bool| {
            let mut map = serde_json::Map::new();
            map.insert("truncated".to_owned(), json!(true));
            map.insert("originalBytes".to_owned(), json!(original_bytes));
            map.insert("maxBytes".to_owned(), json!(max_return_bytes));
            if let Some(p) = preview {
                map.insert("preview".to_owned(), json!(p));
            }
            if include_hint {
                map.insert("hint".to_owned(), json!(hint));
            }
            if include_paging && let Some(ref p) = paging {
                map.insert("paging".to_owned(), p.clone());
            }
            if include_cursors {
                for (k, v) in &cursor_entries {
                    map.insert((*k).to_owned(), v.clone());
                }
            }
            Value::Object(map)
        };

    let mut preview_limit = CODE_TRUNCATED_PREVIEW_MAX_BYTES.min(value_budget / 2);
    while preview_limit > 0 {
        let preview = utf8_prefix(serialized, preview_limit);
        let candidate = build_candidate(Some(preview), true, true, true);
        if fits_code_result_budget(&candidate, max_return_bytes) {
            return Some(candidate);
        }
        preview_limit /= 2;
    }

    // Fallback 1: drop preview, keep hint + paging + cursor keys.
    let no_preview = build_candidate(None, true, true, true);
    if fits_code_result_budget(&no_preview, max_return_bytes) {
        return Some(no_preview);
    }

    // Fallback 2: drop paging, keep hint + cursor keys.
    let no_paging = build_candidate(None, true, false, true);
    if fits_code_result_budget(&no_paging, max_return_bytes) {
        return Some(no_paging);
    }

    // Fallback 3: bare envelope (+ cursor keys if they fit).
    if !cursor_entries.is_empty() {
        let bare_with_cursors = build_candidate(None, false, false, true);
        if fits_code_result_budget(&bare_with_cursors, max_return_bytes) {
            return Some(bare_with_cursors);
        }
    }

    let bare = build_candidate(None, false, false, false);
    if fits_code_result_budget(&bare, max_return_bytes) {
        return Some(bare);
    }

    None
}

fn prepare_code_tool_reply(
    value: Value,
    is_read: bool,
    max_return_bytes: u32,
) -> PreparedCodeReply {
    let limit = max_return_bytes as usize;
    let Ok(raw) = serde_json::to_string(&value) else {
        let error = build_code_reply_too_large_error(usize::MAX, limit, !is_read);
        return PreparedCodeReply::Error {
            error,
            original: value,
        };
    };
    if raw.len().saturating_add(RESULT_WRAPPER_BYTES) <= limit {
        return PreparedCodeReply::Value(value);
    }
    if is_read && let Some(envelope) = truncate_code_read_reply(&value, &raw, limit) {
        return PreparedCodeReply::Value(envelope);
    }
    let error = build_code_reply_too_large_error(raw.len(), limit, !is_read);
    PreparedCodeReply::Error {
        error,
        original: value,
    }
}

struct PendingWrite {
    call_id: u64,
    step_index: u32,
    path: String,
    args: Value,
    key: String,
    fingerprint: String,
    line: Option<u32>,
    parallel: bool,
}

struct GoatDone {
    call_id: u64,
    step_index: Option<u32>,
    path: String,
    args: Value,
    key: Option<String>,
    fingerprint: Option<String>,
    line: Option<u32>,
    is_read: bool,
    outcome: super::goat_port::GoatCallOutcome,
}

struct InFlightWrite {
    call_id: u64,
    step_index: u32,
    path: String,
    key: String,
    fingerprint: String,
    thread_id: String,
    lineage_id: String,
    journal: Arc<super::journal::CellJournalStore>,
    landed: Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
    settled: bool,
    handle: JoinHandle<GoatDone>,
}

impl InFlightWrite {
    fn mark_settled(&mut self) {
        self.settled = true;
    }
}

impl Drop for InFlightWrite {
    fn drop(&mut self) {
        if !self.settled {
            self.handle.abort();
            self.landed.lock().unwrap().insert(self.call_id);
            let _ = self.journal.record_unknown_outcome(
                &self.thread_id,
                &self.lineage_id,
                self.step_index,
                &self.path,
                self.fingerprint.clone(),
                self.key.clone(),
            );
        }
    }
}

fn spawn_write_task(
    write: PendingWrite,
    thread_id: &str,
    lineage_id: &str,
    journal: Arc<super::journal::CellJournalStore>,
    port: Arc<dyn super::goat_port::GoatCallPort>,
    landed: Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
) -> InFlightWrite {
    let call_id = write.call_id;
    let step_index = write.step_index;
    let path = write.path.clone();
    let key = write.key.clone();
    let fingerprint = write.fingerprint.clone();
    landed.lock().unwrap().insert(call_id);
    let task_landed = landed.clone();
    let handle = tokio::spawn(async move {
        let meta = super::goat_port::CodeCellCallMeta {
            step_index: Some(write.step_index),
            fingerprint: Some(write.fingerprint.clone()),
            call_line: write.line,
            parallel: write.parallel,
        };
        let outcome = port
            .call(
                &write.path,
                write.args.clone(),
                Some(write.key.clone()),
                meta,
            )
            .await;
        match &outcome {
            super::goat_port::GoatCallOutcome::Error {
                effect_started: false,
                ..
            }
            | super::goat_port::GoatCallOutcome::NeedsHuman { .. } => {
                task_landed.lock().unwrap().remove(&write.call_id);
            }
            _ => {}
        }
        GoatDone {
            call_id: write.call_id,
            step_index: Some(write.step_index),
            path: write.path,
            args: write.args,
            key: Some(write.key),
            fingerprint: Some(write.fingerprint),
            line: write.line,
            is_read: false,
            outcome,
        }
    });
    InFlightWrite {
        call_id,
        step_index,
        path,
        key,
        fingerprint,
        thread_id: thread_id.to_owned(),
        lineage_id: lineage_id.to_owned(),
        journal,
        landed,
        settled: false,
        handle,
    }
}

struct DeliveryGuard<'a> {
    store: Option<&'a super::site_notes::SiteNotesStore>,
    thread: &'a str,
    origin: Option<String>,
}

impl DeliveryGuard<'_> {
    fn commit(&mut self) {
        self.origin = None;
    }
}

impl Drop for DeliveryGuard<'_> {
    fn drop(&mut self) {
        if let (Some(store), Some(origin)) = (self.store, self.origin.take()) {
            store.release_delivery(self.thread, &origin);
        }
    }
}

impl ScreenChild {
    pub async fn spawn(path: &Path) -> Result<Self, ChildError> {
        Self::spawn_inner(path, None).await
    }

    pub async fn spawn_cancellable(
        path: &Path,
        cancel: watch::Receiver<bool>,
    ) -> Result<Self, ChildError> {
        Self::spawn_inner(path, Some(cancel)).await
    }

    async fn spawn_inner(
        path: &Path,
        mut cancel: Option<watch::Receiver<bool>>,
    ) -> Result<Self, ChildError> {
        #[cfg(not(windows))]
        let mut session = {
            let mut command = Command::new(path);
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            #[cfg(unix)]
            command.process_group(0);
            // A freshly installed executable can briefly be held open by another fork. Match the
            // host's Git spawn retry; every error other than ETXTBSY is returned immediately.
            let mut child = tokio::select! {
                biased;
                _ = async {
                    match cancel.as_mut() {
                        Some(cancel) => { if !*cancel.borrow() { let _ = cancel.changed().await; } },
                        None => std::future::pending::<()>().await,
                    }
                } => return Err(ChildError::StartupStopped),
                // Each attempt spawns under the host's spawn lock (goat2_engine_api::spawn_guard);
                // spawn_retry's waits run outside it.
                result = spawn_retry(|| goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())) => result?,
            };
            // Lowered from the host after the spawn, never in a pre_exec hook (it would make std fork
            // on macOS); the window before this call is described at lower_spawned_priority.
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                goat2_engine_api::process::lower_spawned_priority(pid, 10)?;
            }
            let input = child.stdin.take().ok_or(ChildError::Protocol)?;
            let output = BufReader::new(child.stdout.take().ok_or(ChildError::Protocol)?);
            Self {
                child,
                input,
                output,
                site_notes: None,
                phone_engine: None,
            }
        };
        #[cfg(windows)]
        let mut session = {
            if cancel.as_ref().is_some_and(|c| *c.borrow()) {
                return Err(ChildError::StartupStopped);
            }
            let spawned = super::win_sandbox::platform::spawn_sandboxed(path)?;
            Self {
                process: spawned.process,
                job: spawned.job,
                input: spawned.stdin,
                output: BufReader::new(spawned.stdout),
                site_notes: None,
                phone_engine: None,
            }
        };
        let handshake = async {
            let hello = session.read_frame().await?;
            if hello["t"] != "hello" || hello["version"] != 1 {
                return Err(ChildError::Protocol);
            }
            session.send(&json!({"t":"boot", "version":1})).await?;
            let ready = session.read_frame().await?;
            if ready["t"] != "ready" || ready["version"] != 1 {
                return Err(ChildError::Protocol);
            }
            Ok(())
        };
        let stopped = async {
            match cancel.as_mut() {
                Some(cancel) => {
                    if !*cancel.borrow() {
                        let _ = cancel.changed().await;
                    }
                }
                None => std::future::pending::<()>().await,
            }
        };
        let boot = async {
            tokio::select! { biased; _ = stopped => Err(ChildError::StartupStopped), result = handshake => result }
        };
        match timeout(STARTUP_TIMEOUT, boot).await {
            Ok(Ok(())) => Ok(session),
            Ok(Err(e)) => {
                session.kill().await;
                Err(e)
            }
            Err(_) => {
                session.kill().await;
                Err(ChildError::Deadline)
            }
        }
    }

    pub async fn kill(&mut self) {
        self.kill_group();
        #[cfg(not(windows))]
        {
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
        }
    }

    fn kill_group(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            // SAFETY: the child is the leader of its own process group.
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
        #[cfg(windows)]
        {
            self.job.terminate();
            // SAFETY: valid owned process handle.
            unsafe {
                windows_sys::Win32::System::Threading::TerminateProcess(self.process.raw(), 1);
            }
        }
    }

    pub fn is_alive(&mut self) -> io::Result<bool> {
        #[cfg(not(windows))]
        {
            Ok(self.child.try_wait()?.is_none())
        }
        #[cfg(windows)]
        {
            // SAFETY: valid owned process handle.
            let wait = unsafe {
                windows_sys::Win32::System::Threading::WaitForSingleObject(self.process.raw(), 0)
            };
            Ok(wait == windows_sys::Win32::Foundation::WAIT_TIMEOUT)
        }
    }

    async fn send(&mut self, frame: &Value) -> Result<(), ChildError> {
        send_frame(&mut self.input, frame).await
    }

    async fn read_frame(&mut self) -> Result<Value, ChildError> {
        let mut buf = Vec::new();
        read_frame_cancel_safe(&mut self.output, &mut buf).await
    }

    pub(super) fn set_site_notes(
        &mut self,
        site_notes: Option<Arc<super::site_notes::SiteNotesStore>>,
    ) {
        self.site_notes = site_notes;
    }

    pub(super) fn set_phone_engine(
        &mut self,
        phone_engine: Option<Arc<dyn super::phone_port::PhoneEngine>>,
    ) {
        self.phone_engine = phone_engine;
    }

    /// Start the wall budget only after the child has completed its handshake.
    pub async fn run(&mut self, request: CellRequest<'_>) -> Result<Value, ChildError> {
        self.run_with_engine(
            request,
            "",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .map(|out| out.frame)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_with_engine(
        &mut self,
        request: CellRequest<'_>,
        thread: &str,
        engine: Option<std::sync::Arc<dyn super::app_port::AppEngine>>,
        tab_port: Option<std::sync::Arc<dyn super::relay::TabPort>>,
        cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
        bindings: std::sync::Arc<std::sync::Mutex<Bindings>>,
        landed: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
        images: std::sync::Arc<std::sync::Mutex<Vec<super::app_port::AppImage>>>,
        actions: std::sync::Arc<std::sync::Mutex<super::supervisor::CellActions>>,
    ) -> Result<ChildRunOutput, ChildError> {
        self.run_with_engine_and_secrets(
            request,
            thread,
            engine,
            tab_port,
            cursor_phases,
            None,
            None,
            bindings,
            landed,
            images,
            actions,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_with_engine_and_secrets(
        &mut self,
        request: CellRequest<'_>,
        thread: &str,
        engine: Option<std::sync::Arc<dyn super::app_port::AppEngine>>,
        tab_port: Option<std::sync::Arc<dyn super::relay::TabPort>>,
        cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
        secret_requests: Option<std::sync::Arc<crate::secrets::SecretRequests>>,
        vault_policy: Option<super::supervisor::VaultPolicy>,
        bindings: std::sync::Arc<std::sync::Mutex<Bindings>>,
        landed: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
        images: std::sync::Arc<std::sync::Mutex<Vec<super::app_port::AppImage>>>,
        actions: std::sync::Arc<std::sync::Mutex<super::supervisor::CellActions>>,
    ) -> Result<ChildRunOutput, ChildError> {
        self.run_with_engine_and_secret_policy(
            request,
            thread,
            engine,
            tab_port,
            cursor_phases,
            secret_requests,
            SecretVaultPolicy::Allowed,
            vault_policy,
            bindings,
            landed,
            images,
            actions,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_with_engine_and_secret_policy(
        &mut self,
        request: CellRequest<'_>,
        thread: &str,
        engine: Option<std::sync::Arc<dyn super::app_port::AppEngine>>,
        tab_port: Option<std::sync::Arc<dyn super::relay::TabPort>>,
        cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
        secret_requests: Option<std::sync::Arc<crate::secrets::SecretRequests>>,
        secret_policy: SecretVaultPolicy,
        vault_policy: Option<super::supervisor::VaultPolicy>,
        bindings: std::sync::Arc<std::sync::Mutex<Bindings>>,
        landed: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
        images: std::sync::Arc<std::sync::Mutex<Vec<super::app_port::AppImage>>>,
        actions: std::sync::Arc<std::sync::Mutex<super::supervisor::CellActions>>,
    ) -> Result<ChildRunOutput, ChildError> {
        let CellRequest {
            run_id,
            turn_id,
            cell_id,
            code,
            reset,
            limits,
            wall_ms,
            mode,
            code_ctx,
            binding_hints,
            upload_roots,
            brain_deadline,
        } = request;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ChildError::Protocol)?
            .as_millis();
        let mut deadline_ms = (now.min(u64::MAX as u128) as u64).saturating_add(wall_ms);
        let remaining = Duration::from_millis(wall_ms).saturating_add(BACKSTOP);
        let mut deadline = tokio::time::Instant::now() + Duration::from_millis(wall_ms);
        if let Some((until, until_wall_ms)) = brain_deadline {
            deadline = deadline.min(tokio::time::Instant::from_std(until));
            deadline_ms = deadline_ms.min(until_wall_ms);
        }
        let brain_passed = || {
            brain_deadline.is_some_and(|(until, until_wall_ms)| {
                std::time::Instant::now() >= until
                    || SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(u64::MAX, |d| d.as_millis().min(u64::MAX as u128) as u64)
                        >= until_wall_ms
            })
        };
        let mut readiness: Option<super::app_port::AppReadiness> = None;
        let mut phone_readiness: Option<super::phone_port::PhoneReadiness> = None;

        let code_limits = super::goat_port::CodeCellLimits::from_limits_json(&limits);

        // Host-authoritative call budget: up to 128 in Code mode, up to 64 in Screen mode.
        let effective_calls_max = match mode {
            super::goat_port::CellMode::Code => code_limits.calls_per_cell,
            super::goat_port::CellMode::Screen => limits
                .get("callsPerCell")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v >= 1)
                .map_or(SCREEN_CALLS_PER_CELL_MAX, |v| {
                    v.min(SCREEN_CALLS_PER_CELL_MAX)
                }),
        };
        let mut call_budget = CallBudget::new(effective_calls_max);

        // Read-lane concurrency semaphore (up to 32 in Code mode; wait time counts against wall_ms).
        let read_concurrency = code_limits.pending_calls as usize;
        let read_sem = Arc::new(Semaphore::new(read_concurrency));

        let mut per_tool_counts: HashMap<String, u32> = HashMap::new();
        let mut cell_task_count: u32 = 0;
        let mut next_step_index: u32 = 0;
        let mut notify_count = 0u32;
        let mut notify_bytes = 0usize;
        let mut notifications_truncated = false;

        // The cell's effective reply limits: its own lowering-only request, else the contract
        // defaults (the request was validated against the ceilings on the way in).
        let app_limits = {
            let defaults = super::app_port::AppLimits::default();
            let read = |key: &str, default: u32| {
                limits
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .map_or(default, |v| v.min(default))
            };
            super::app_port::AppLimits {
                tree_bytes: read("treeBytes", defaults.tree_bytes),
                return_bytes: read("returnBytes", defaults.return_bytes),
                image_bytes: read("imageBytes", defaults.image_bytes),
            }
        };
        // Call ids must strictly increase within a cell. The possibly-landed set is keyed by
        // id, so a reused id could otherwise let a later NotSent result erase an earlier call
        // that may have landed; a reused id is a protocol violation and ends the cell before
        // it is counted or reaches the engine.
        let mut last_call_id = 0u64;
        {
            let stale_targets = {
                let mut table = bindings.lock().unwrap();
                if table.turn != turn_id {
                    table.turn = turn_id.into();
                    table.refs.clear();
                    table.phones.clear();
                    table.tabs.clear();
                    table.tab_ids.clear();
                    std::mem::take(&mut table.cursor_targets)
                } else {
                    Vec::new()
                }
            };
            if let Some(phases) = &cursor_phases {
                for stale in &stale_targets {
                    phases.ended(stale, crate::cursor::CursorHideReason::Ended);
                }
            }
        }
        struct CellCursorCleanup {
            phases: Option<crate::cursor::ScreenCursorPhases>,
            bindings: std::sync::Arc<std::sync::Mutex<Bindings>>,
            cell_id: String,
        }
        impl Drop for CellCursorCleanup {
            fn drop(&mut self) {
                let Some(phases) = &self.phases else {
                    return;
                };
                let targets = self
                    .bindings
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .cursor_targets
                    .clone();
                for target in &targets {
                    phases.end_cell(target, &self.cell_id);
                }
            }
        }
        let _cell_cursor_cleanup = CellCursorCleanup {
            phases: cursor_phases.clone(),
            bindings: bindings.clone(),
            cell_id: cell_id.to_owned(),
        };

        let input = &mut self.input;
        let output = &mut self.output;
        let site_notes = self.site_notes.as_deref();
        let phone_engine = self.phone_engine.clone();
        let work = async {
            let mut cell_frame = json!({
                "t": "cell",
                "runId": run_id,
                "turnId": turn_id,
                "cellId": cell_id,
                "code": code,
                "reset": reset,
                "limits": limits,
                "deadlineMs": deadline_ms,
            });
            if mode == super::goat_port::CellMode::Code {
                cell_frame["mode"] = json!("code");
            }
            send_frame(input, &cell_frame).await?;

            let mut read_buf = Vec::new();
            let mut read_set: JoinSet<GoatDone> = JoinSet::new();
            let mut write_queue: VecDeque<PendingWrite> = VecDeque::new();
            let mut write_inflight: Option<InFlightWrite> = None;
            let mut windows_opened = OpenedWindowsTracker::default();
            struct PendingBatchCall {
                frame: Value,
                method: super::app_port::AppMethod,
                started: std::time::Instant,
            }
            let mut pending_batch: Vec<PendingBatchCall> = Vec::new();
            let mut pending_batch_size: usize = 0;
            let mut cell_halted_by: Option<u64> = None;

            loop {
                enum Event {
                    Frame(Result<Value, ChildError>),
                    ReadDone(Result<GoatDone, tokio::task::JoinError>),
                    WriteDone(Result<GoatDone, tokio::task::JoinError>),
                }

                let event = tokio::select! {
                    frame = read_frame_cancel_safe(output, &mut read_buf) => Event::Frame(frame),
                    Some(res) = read_set.join_next(), if !read_set.is_empty() => Event::ReadDone(res),
                    res = async { (&mut write_inflight.as_mut().unwrap().handle).await }, if write_inflight.is_some() => {
                        if let Some(mut w) = write_inflight.take()
                            && res.is_ok()
                        {
                            w.mark_settled();
                        }
                        Event::WriteDone(res)
                    }
                };

                let completed_goat = match event {
                    Event::ReadDone(res) => match res {
                        Ok(done) => Some(done),
                        Err(_) => return Err(ChildError::Protocol),
                    },
                    Event::WriteDone(res) => match res {
                        Ok(done) => Some(done),
                        Err(_) => return Err(ChildError::Protocol),
                    },
                    Event::Frame(frame_res) => {
                        let mut frame = frame_res?;
                        if frame["cellId"] != cell_id {
                            read_set.abort_all();
                            if let Some(w) = write_inflight.take() {
                                w.handle.abort();
                            }
                            return Err(ChildError::Protocol);
                        }
                        match frame["t"].as_str() {
                            Some("result") => {
                                if notifications_truncated {
                                    frame["notificationsTruncated"] = json!(true);
                                }
                                read_set.abort_all();
                                if let Some(w) = write_inflight.take() {
                                    w.handle.abort();
                                }
                                let mut frame = frame;
                                windows_opened.apply_to_frame(&mut frame);
                                classify_script_error_frame(&mut frame);
                                let poisoned = frame
                                    .get("poisoned")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false)
                                    || matches!(
                                        frame["status"].as_str(),
                                        Some("deadline" | "stopped" | "aborted")
                                    );
                                return Ok(ChildRunOutput {
                                    frame,
                                    needs_human: None,
                                    unknown_outcome: None,
                                    poisoned,
                                });
                            }
                            Some("notify")
                                if frame["runId"] == run_id && frame["turnId"] == turn_id =>
                            {
                                if mode == super::goat_port::CellMode::Code
                                    && let Some(ctx) = code_ctx.as_ref()
                                {
                                    let seq = frame["seq"].as_u64().ok_or(ChildError::Protocol)?;
                                    if seq != u64::from(notify_count) + 1 {
                                        return Err(ChildError::Protocol);
                                    }
                                    notify_count += 1;
                                    let raw =
                                        frame["message"].as_str().ok_or(ChildError::Protocol)?;
                                    let redacted = ctx.port.redact_text(raw);
                                    let message =
                                        super::journal::truncate_utf8_bytes(&redacted, 1024);
                                    if redacted.len() > message.len() {
                                        notifications_truncated = true;
                                    }
                                    if notify_count > 32
                                        || message.len() > 16 * 1024usize - notify_bytes
                                    {
                                        notifications_truncated = true;
                                    } else if !message.is_empty() {
                                        notify_bytes += message.len();
                                        ctx.port.notify(notify_count, message).await;
                                    }
                                }
                                continue;
                            }
                            Some("call")
                                if frame["callId"].as_u64().is_some()
                                    && frame["runId"] == run_id
                                    && frame["turnId"] == turn_id =>
                            {
                                let id = frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
                                if id <= last_call_id {
                                    read_set.abort_all();
                                    if let Some(w) = write_inflight.take() {
                                        w.handle.abort();
                                    }
                                    return Err(ChildError::Protocol);
                                }
                                last_call_id = id;
                                if !call_budget.admit() {
                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"call_limit","message":"The screen cell call limit was reached.","effectStarted":false}})).await?;
                                    continue;
                                }
                                // Past the brain permit (this machine paused or slept, or the cell
                                // started late): another machine may answer for the main bot now.
                                if brain_passed() {
                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"brain_fenced","message":"Not sent: this machine's Pool brain permit ran out.","effectStarted":false}})).await?;
                                    continue;
                                }

                                let method_name = frame["method"].as_str().unwrap_or_default();
                                let call_started = std::time::Instant::now();

                                if matches!(method_name, "goat.store" | "goat.load" | "goat.delete")
                                {
                                    let Some(ctx) = code_ctx
                                        .as_ref()
                                        .filter(|_| mode == super::goat_port::CellMode::Code)
                                    else {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"unavailable","message":"Code Mode host bridge is not attached.","effectStarted":false}})).await?;
                                        continue;
                                    };
                                    if frame["parallel"] == true && method_name != "goat.load" {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"parallel_read_only","message":"goat.parallel only allows read-only tools.","effectStarted":false}})).await?;
                                        continue;
                                    }
                                    let args = frame["args"]
                                        .as_array()
                                        .and_then(|a| a.first())
                                        .cloned()
                                        .unwrap_or(Value::Null);
                                    let step = next_step_index;
                                    next_step_index = next_step_index.saturating_add(1);
                                    let mut decision = ctx.journal.kv_execute_step(
                                        thread,
                                        &ctx.lineage_id,
                                        step,
                                        method_name,
                                        &args,
                                    );
                                    if decision.as_ref().is_err_and(|err| err.effect_started) {
                                        landed.lock().unwrap().insert(id);
                                        ctx.journal
                                            .record_unknown_outcome(
                                                thread,
                                                &ctx.lineage_id,
                                                step,
                                                method_name,
                                                super::journal::step_fingerprint(
                                                    method_name,
                                                    &args,
                                                ),
                                                super::journal::step_key(&ctx.lineage_id, step),
                                            )
                                            .map_err(|_| ChildError::Protocol)?;
                                        decision =
                                            Ok(super::journal::ReplayDecision::UnknownOutcome {
                                                step_index: step,
                                                path: method_name.to_owned(),
                                            });
                                    }
                                    if let Ok(super::journal::ReplayDecision::UnknownOutcome {
                                        step_index,
                                        path,
                                    }) = &decision
                                    {
                                        read_set.abort_all();
                                        write_queue.clear();
                                        if let Some(w) = write_inflight.take() {
                                            w.handle.abort();
                                        }
                                        let _ = send_frame(input, &json!({"t":"abort","cellId":cell_id,"callId":id,"reason":"unknown_outcome"})).await;
                                        let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                            loop {
                                                let f = read_frame_cancel_safe(output, &mut read_buf).await?;
                                                if f["cellId"] == cell_id && f["t"] == "result" { return Ok::<Value, ChildError>(f); }
                                            }
                                        }).await.ok().and_then(Result::ok).unwrap_or_else(|| json!({"t":"result","cellId":cell_id,"status":"aborted","console":[]}));
                                        if notifications_truncated {
                                            abort_frame["notificationsTruncated"] = json!(true);
                                        }
                                        return Ok(ChildRunOutput {
                                            frame: abort_frame,
                                            needs_human: None,
                                            unknown_outcome: Some((*step_index, path.clone())),
                                            poisoned: true,
                                        });
                                    }
                                    let reply = match decision {
                                        Ok(super::journal::ReplayDecision::ReplayHit {
                                            result,
                                            ..
                                        }) => {
                                            if serde_json::to_vec(&result).map_or(true, |v| {
                                                v.len().saturating_add(RESULT_WRAPPER_BYTES)
                                                    > code_limits.return_bytes as usize
                                            }) {
                                                json!({"error":{"code":"reply_too_large","reason":"reply_too_large","message":"The KV reply exceeded the cell return limit.","retryable":false,"effectStarted":false}})
                                            } else {
                                                json!({"result":{"v":result}})
                                            }
                                        }
                                        Ok(
                                            super::journal::ReplayDecision::IdempotencyConflict {
                                                ..
                                            },
                                        ) => {
                                            json!({"error":{"code":"idempotency_conflict","message":"KV step conflicts with the recorded journal.","effectStarted":false}})
                                        }
                                        Ok(super::journal::ReplayDecision::UnknownOutcome {
                                            ..
                                        }) => {
                                            json!({"error":{"code":"unknown_outcome","message":"KV step has an unknown outcome.","effectStarted":true}})
                                        }
                                        Ok(super::journal::ReplayDecision::Execute { .. }) => {
                                            return Err(ChildError::Protocol);
                                        }
                                        Err(err) => {
                                            json!({"error":{"code":err.code,"reason":err.reason,"message":err.message,"retryable":false,"effectStarted":err.effect_started}})
                                        }
                                    };
                                    let mut reply = reply;
                                    reply["t"] = json!("reply");
                                    reply["cellId"] = json!(cell_id);
                                    reply["callId"] = json!(id);
                                    send_frame(input, &reply).await?;
                                    continue;
                                }

                                // Universal Code Mode (`goat.call`, `goat.describe`, `goat.task`).
                                if let Some(mut parsed) = parse_goat_call(method_name, &frame) {
                                    let Some(ctx) = code_ctx.as_ref() else {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"unavailable","message":"Code Mode host bridge is not attached.","effectStarted":false}})).await?;
                                        continue;
                                    };
                                    if parsed.path.is_empty() {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":"goat.call requires a non-empty tool path.","effectStarted":false}})).await?;
                                        continue;
                                    }
                                    // Canonicalize aliases (e.g. `goat_thread_wait`, `goat_task_create`,
                                    // `goat_thread_read`) BEFORE all guards, counters, and journal fingerprints.
                                    let raw_path = parsed.path;
                                    let canonical_path = ctx
                                        .port
                                        .canonical_path(&raw_path)
                                        .unwrap_or_else(|| raw_path.clone());
                                    parsed.path = canonical_path;
                                    if parsed.path == "goat.describe" {
                                        parsed.is_describe = true;
                                    }

                                    // Defense-in-depth host block on blocking `*.wait` / `*_wait` / `mode: "wait"`.
                                    if parsed.path.ends_with(".wait")
                                        || raw_path.ends_with("_wait")
                                        || matches!(
                                            parsed.path.as_str(),
                                            "thread.wait" | "operation.wait"
                                        )
                                        || parsed.args.get("mode").and_then(Value::as_str)
                                            == Some("wait")
                                    {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":"Blocking wait calls are not permitted inside a code cell; use async delegation or return to the turn.","effectStarted":false}})).await?;
                                        continue;
                                    }

                                    // Recursion guard on canonical path (`code.run`, `screen.run`, `surface.call`).
                                    if matches!(
                                        parsed.path.as_str(),
                                        "code.run" | "screen.run" | "surface.call"
                                    ) {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":format!("Tool '{}' cannot be called recursively inside a goat_run cell.", parsed.path),"effectStarted":false}})).await?;
                                        continue;
                                    }

                                    // Treat BOTH `task.create` and `thread.start` (plus `goat.task`) as task calls.
                                    if matches!(
                                        parsed.path.as_str(),
                                        "task.create" | "thread.start"
                                    ) {
                                        parsed.is_task = true;
                                    }
                                    if parsed.is_task {
                                        if let Some(obj) = parsed.args.as_object_mut() {
                                            obj.insert("mode".to_owned(), json!("async"));
                                        } else {
                                            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":"goat.task requires an object argument.","effectStarted":false}})).await?;
                                            continue;
                                        }
                                    }

                                    let is_read = parsed.is_describe
                                        || ctx.port.is_read_only(&parsed.path) == Some(true);

                                    // `goat.parallel` strictly allows read-only tools.
                                    if parsed.parallel && !is_read {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"parallel_read_only","message":"goat.parallel only allows read-only tools.","effectStarted":false}})).await?;
                                        continue;
                                    }

                                    // Per-tool cap (16 calls per distinct canonical tool per cell).
                                    let count =
                                        per_tool_counts.entry(parsed.path.clone()).or_insert(0);
                                    if *count >= goat2_contracts::CODE_PER_TOOL_CALLS_MAX {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"tool_call_limit","message":"Per-tool call limit reached in this code cell.","effectStarted":false}})).await?;
                                        continue;
                                    }
                                    *count += 1;

                                    if parsed.is_describe {
                                        let sem = read_sem.clone();
                                        let port = ctx.port.clone();
                                        let path = parsed.path;
                                        let args = parsed.args;
                                        let line = parsed.line;
                                        let parallel = parsed.parallel;
                                        read_set.spawn(async move {
                                            let _permit = sem.acquire_owned().await;
                                            let meta = super::goat_port::CodeCellCallMeta {
                                                step_index: None,
                                                fingerprint: None,
                                                call_line: line,
                                                parallel,
                                            };
                                            let outcome =
                                                port.call(&path, args.clone(), None, meta).await;
                                            GoatDone {
                                                call_id: id,
                                                step_index: None,
                                                path,
                                                args,
                                                key: None,
                                                fingerprint: None,
                                                line,
                                                is_read: true,
                                                outcome,
                                            }
                                        });
                                        continue;
                                    }

                                    let step_index = next_step_index;
                                    next_step_index = next_step_index.saturating_add(1);
                                    match ctx.journal.replay_or_admit(
                                        thread,
                                        &ctx.lineage_id,
                                        step_index,
                                        &parsed.path,
                                        &parsed.args,
                                    ) {
                                        super::journal::ReplayDecision::ReplayHit {
                                            result,
                                            ..
                                        } => {
                                            match prepare_code_tool_reply(
                                                result,
                                                is_read,
                                                code_limits.return_bytes,
                                            ) {
                                                PreparedCodeReply::Value(bounded) => {
                                                    send_frame(
                                                        input,
                                                        &json!({
                                                            "t": "reply",
                                                            "cellId": cell_id,
                                                            "callId": id,
                                                            "result": {"v": bounded}
                                                        }),
                                                    )
                                                    .await?;
                                                }
                                                PreparedCodeReply::Error { error, .. } => {
                                                    send_frame(
                                                        input,
                                                        &json!({
                                                            "t": "reply",
                                                            "cellId": cell_id,
                                                            "callId": id,
                                                            "error": error
                                                        }),
                                                    )
                                                    .await?;
                                                }
                                            }
                                            continue;
                                        }
                                        super::journal::ReplayDecision::IdempotencyConflict {
                                            step_index,
                                            expected_path,
                                            actual_path,
                                        } => {
                                            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"idempotency_conflict","message":format!("Step {step_index} conflicts with recorded journal call (expected {expected_path}, got {actual_path})."),"effectStarted":false}})).await?;
                                            continue;
                                        }
                                        super::journal::ReplayDecision::UnknownOutcome {
                                            step_index,
                                            path,
                                        } => {
                                            read_set.abort_all();
                                            write_queue.clear();
                                            if let Some(w) = write_inflight.take() {
                                                w.handle.abort();
                                            }
                                            let _ = send_frame(
                                                input,
                                                &json!({
                                                    "t": "abort",
                                                    "cellId": cell_id,
                                                    "callId": id,
                                                    "reason": "unknown_outcome"
                                                }),
                                            )
                                            .await;
                                            let mut abort_frame =
                                                timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                                    loop {
                                                        let f = read_frame_cancel_safe(
                                                            output,
                                                            &mut read_buf,
                                                        )
                                                        .await?;
                                                        if f["cellId"] == cell_id
                                                            && f["t"] == "result"
                                                        {
                                                            return Ok::<Value, ChildError>(f);
                                                        }
                                                    }
                                                })
                                                .await
                                                .ok()
                                                .and_then(Result::ok)
                                                .unwrap_or_else(|| {
                                                    json!({
                                                        "t": "result",
                                                        "cellId": cell_id,
                                                        "status": "aborted",
                                                        "console": []
                                                    })
                                                });
                                            if notifications_truncated {
                                                abort_frame["notificationsTruncated"] = json!(true);
                                            }
                                            return Ok(ChildRunOutput {
                                                frame: abort_frame,
                                                needs_human: None,
                                                unknown_outcome: Some((step_index, path)),
                                                poisoned: true,
                                            });
                                        }
                                        super::journal::ReplayDecision::Execute {
                                            key,
                                            fingerprint,
                                        } => {
                                            if parsed.is_task {
                                                if cell_task_count
                                                    >= goat2_contracts::CODE_TASKS_PER_CELL_MAX
                                                {
                                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"task_limit","message":"Per-cell goat.task limit (4) reached.","effectStarted":false}})).await?;
                                                    continue;
                                                }
                                                let turn_ok = ctx
                                                    .turn_task_count
                                                    .fetch_update(
                                                        Ordering::AcqRel,
                                                        Ordering::Acquire,
                                                        |cur| {
                                                            (cur < goat2_contracts::CODE_TASKS_PER_TURN_MAX)
                                                                .then_some(cur + 1)
                                                        },
                                                    )
                                                    .is_ok();
                                                if !turn_ok {
                                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"task_limit","message":"Per-turn goat.task limit (8) reached.","effectStarted":false}})).await?;
                                                    continue;
                                                }
                                                cell_task_count += 1;
                                            }
                                            if is_read {
                                                let sem = read_sem.clone();
                                                let port = ctx.port.clone();
                                                let path = parsed.path;
                                                let args = parsed.args;
                                                let line = parsed.line;
                                                let parallel = parsed.parallel;
                                                let fp_for_meta = fingerprint.clone();
                                                read_set.spawn(async move {
                                                    let _permit = sem.acquire_owned().await;
                                                    let meta = super::goat_port::CodeCellCallMeta {
                                                        step_index: Some(step_index),
                                                        fingerprint: Some(fp_for_meta),
                                                        call_line: line,
                                                        parallel,
                                                    };
                                                    let outcome = port
                                                        .call(
                                                            &path,
                                                            args.clone(),
                                                            Some(key.clone()),
                                                            meta,
                                                        )
                                                        .await;
                                                    GoatDone {
                                                        call_id: id,
                                                        step_index: Some(step_index),
                                                        path,
                                                        args,
                                                        key: Some(key),
                                                        fingerprint: Some(fingerprint),
                                                        line,
                                                        is_read: true,
                                                        outcome,
                                                    }
                                                });
                                            } else {
                                                let pending = PendingWrite {
                                                    call_id: id,
                                                    step_index,
                                                    path: parsed.path,
                                                    args: parsed.args,
                                                    key,
                                                    fingerprint,
                                                    line: parsed.line,
                                                    parallel: parsed.parallel,
                                                };
                                                if write_inflight.is_none() {
                                                    write_inflight = Some(spawn_write_task(
                                                        pending,
                                                        thread,
                                                        &ctx.lineage_id,
                                                        ctx.journal.clone(),
                                                        ctx.port.clone(),
                                                        landed.clone(),
                                                    ));
                                                } else {
                                                    write_queue.push_back(pending);
                                                }
                                            }
                                        }
                                    }
                                    continue;
                                }

                                // Plan mode is strictly read-only: refuse all browser tab, cursor,
                                // and desktop app calls from inside `code.run` (`goat_run`) or
                                // `screen.run` before touching `tab_port`, `landed`, or `engine`.
                                if cell_in_plan_mode(code_ctx.as_ref(), engine.as_deref(), thread)
                                    .await
                                {
                                    record_screen_call(
                                        &actions,
                                        &frame,
                                        &json!({"error":{"code":"plan_mode_read_only","effectStarted":false}}),
                                        call_started,
                                    );
                                    send_frame(
                                        input,
                                        &json!({
                                            "t": "reply",
                                            "cellId": cell_id,
                                            "callId": frame["callId"],
                                            "error": {
                                                "code": "plan_mode_read_only",
                                                "message": format!(
                                                    "{method_name} is refused while this thread is in Plan mode (read-only)."
                                                ),
                                                "effectStarted": false,
                                                "nothingSent": true
                                            }
                                        }),
                                    )
                                    .await?;
                                    continue;
                                }

                                // Structural zero-vault enforcement for direct CLI REPL runs:
                                // refuse every secret-vault/credential-autofill method at dispatch
                                // regardless of global `secret_requests` state or JS obfuscation.
                                if let SecretVaultPolicy::Disabled { next_step } = secret_policy
                                    && matches!(
                                        method_name,
                                        "tab_fill_secret"
                                            | "tab_fill_login"
                                            | "tab_fill_card"
                                            | "tab_fill_one_time_code"
                                            | "phone_fill_secret"
                                    )
                                {
                                    let err_obj = json!({
                                        "code": "secret_vault_unavailable",
                                        "message": "Secret-vault and credential-autofill APIs are unavailable in direct CLI REPL sessions.",
                                        "effectStarted": false,
                                        "nothingSent": true,
                                        "nextStep": next_step,
                                    });
                                    record_screen_call(
                                        &actions,
                                        &frame,
                                        &json!({"error": err_obj}),
                                        call_started,
                                    );
                                    send_frame(
                                        input,
                                        &json!({
                                            "t": "reply",
                                            "cellId": cell_id,
                                            "callId": frame["callId"],
                                            "error": err_obj,
                                        }),
                                    )
                                    .await?;
                                    continue;
                                }

                                // Host-owned cursor state / native overlay toggle (`screen.cursor.*`).
                                if matches!(method_name, "cursor_state" | "cursor_set_enabled") {
                                    let response = handle_cursor_call(
                                        method_name,
                                        &frame,
                                        run_id,
                                        engine.as_deref(),
                                        cursor_phases.as_ref(),
                                    )
                                    .await;
                                    let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                    reply
                                        .as_object_mut()
                                        .unwrap()
                                        .extend(response.as_object().cloned().unwrap_or_default());
                                    send_frame(input, &reply).await?;
                                    continue;
                                }

                                // Tab calls go through the desktop relay; any other method on a tab
                                // target is not connected yet (never the app engine's).
                                let tab_target = super::tabs::is_tab_target(&frame);
                                if let Some(method) =
                                    super::tabs::TabMethod::route(method_name, tab_target)
                                {
                                    let vault_permit = if matches!(
                                        method,
                                        super::tabs::TabMethod::FillSecret
                                            | super::tabs::TabMethod::FillLogin
                                            | super::tabs::TabMethod::FillCard
                                            | super::tabs::TabMethod::FillOneTimeCode
                                    ) {
                                        if let Some(policy) = vault_policy.as_ref() {
                                            match policy(thread) {
                                                super::supervisor::VaultAccess::Granted(permit) => {
                                                    Some(permit)
                                                }
                                                super::supervisor::VaultAccess::Denied => {
                                                    send_frame(input, &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":{"code":"capability_denied", "message":"This thread cannot access personal vaults.", "effectStarted":false, "nothingSent":true}})).await?;
                                                    continue;
                                                }
                                                super::supervisor::VaultAccess::Busy => {
                                                    send_frame(input, &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":{"code":"policy_busy", "message":"A capability update is in progress; retry after it finishes.", "effectStarted":false, "nothingSent":true, "retryable":true}})).await?;
                                                    continue;
                                                }
                                            }
                                        } else {
                                            None
                                        }
                                    } else {
                                        None
                                    };
                                    let call_id =
                                        frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
                                    // Only a call that can change the tab can have landed; a read that is
                                    // stopped mid-wait is never counted.
                                    if method.effecting() {
                                        landed.lock().unwrap().insert(call_id);
                                    }
                                    actions.lock().unwrap().note_tab(method);
                                    let ctx = super::tabs::TabCallCtx {
                                        thread,
                                        run_id,
                                        turn_id,
                                        cell_id,
                                        call_id,
                                        deadline,
                                        return_bytes: app_limits.return_bytes as usize,
                                        image_bytes: app_limits.image_bytes as usize,
                                        cursor_phases: cursor_phases.as_ref(),
                                        secret_requests: secret_requests.as_deref(),
                                        binding_hints,
                                        upload_roots,
                                        site_notes,
                                    };
                                    let reply_outcome = super::tabs::call_with_delivery(
                                        tab_port.as_deref(),
                                        &ctx,
                                        method,
                                        &frame,
                                        &bindings,
                                        &images,
                                    )
                                    .await;
                                    drop(vault_permit);
                                    let body = reply_outcome.body;
                                    let may_have_landed = reply_outcome.may_have_landed;
                                    let mut delivery_guard = DeliveryGuard {
                                        store: site_notes,
                                        thread,
                                        origin: reply_outcome.delivered_site_note_origin,
                                    };
                                    if !may_have_landed {
                                        landed.lock().unwrap().remove(&call_id);
                                    }
                                    let tab_url = body
                                        .get("result")
                                        .and_then(|r| r.get("v"))
                                        .and_then(|v| {
                                            v.get("url")
                                                .or_else(|| v.get("tab").and_then(|t| t.get("url")))
                                        })
                                        .and_then(Value::as_str)
                                        .or_else(|| body.get("url").and_then(Value::as_str))
                                        .or_else(|| {
                                            frame
                                                .get("args")
                                                .and_then(Value::as_array)
                                                .and_then(|a| a.first())
                                                .and_then(|a| a.get("url"))
                                                .and_then(Value::as_str)
                                        });
                                    let reply_tab_id = body
                                        .get("result")
                                        .and_then(|r| r.get("v"))
                                        .and_then(|v| {
                                            v.get("tab")
                                                .and_then(|t| t.get("tabId"))
                                                .or_else(|| v.get("tabId"))
                                        })
                                        .and_then(Value::as_str)
                                        .map(str::to_owned);
                                    if body.get("error").is_none()
                                        && let (Some(minted_id), Some(tid)) = (
                                            body.get("result")
                                                .and_then(|r| r.get("v"))
                                                .and_then(|v| v.get("targetRef"))
                                                .and_then(|t| t.get("id"))
                                                .and_then(Value::as_str),
                                            reply_tab_id.as_deref(),
                                        )
                                    {
                                        bindings
                                            .lock()
                                            .unwrap()
                                            .tab_ids
                                            .insert(minted_id.to_owned(), tid.to_owned());
                                    }
                                    let tab_id = reply_tab_id.or_else(|| {
                                        let target_id = frame
                                            .get("targetRef")
                                            .and_then(|t| t.get("id"))
                                            .and_then(Value::as_str)?;
                                        bindings.lock().unwrap().tab_ids.get(target_id).cloned()
                                    });
                                    if body.get("error").is_none()
                                        && let Some(url) = tab_url
                                    {
                                        actions
                                            .lock()
                                            .unwrap()
                                            .note_tab_url(url, tab_id.as_deref());
                                    }
                                    let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                    reply
                                        .as_object_mut()
                                        .unwrap()
                                        .extend(body.as_object().cloned().unwrap_or_default());
                                    send_frame(input, &reply).await?;
                                    delivery_guard.commit();
                                    record_screen_call(&actions, &frame, &body, call_started);
                                    continue;
                                }
                                if tab_target {
                                    record_screen_call(
                                        &actions,
                                        &frame,
                                        &json!({"error":{"code":"unsupported","effectStarted":false}}),
                                        call_started,
                                    );
                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"unsupported","message":"This tab method is not connected yet; nothing was sent.","nextStep":"Use goto, back, forward, observe, logs or close on a tab for now.","effectStarted":false}})).await?;
                                    continue;
                                }
                                let phone = frame["method"]
                                    .as_str()
                                    .and_then(super::phone_port::PhoneMethod::from_wire);
                                if let Some(method) = phone {
                                    let Some(phone_engine) = phone_engine.as_ref() else {
                                        let error = json!({
                                            "code": "phone_unavailable",
                                            "message": "Phone automation engine is not configured on this host.",
                                            "nextStep": "Attach a phone automation engine on this host.",
                                            "effectStarted": false,
                                            "nothingSent": true,
                                            "safety": {"possibleCommit": false}
                                        });
                                        let resp = json!({"error": error});
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":error})).await?;
                                        record_screen_call(&actions, &frame, &resp, call_started);
                                        continue;
                                    };
                                    actions.lock().unwrap().note_phone(method);
                                    if method.is_effecting()
                                        && method
                                            != super::phone_port::PhoneMethod::PhoneEmergencyStop
                                        && let Some(halted_id) = cell_halted_by
                                    {
                                        let response = not_run_response(halted_id);
                                        let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                        reply
                                            .as_object_mut()
                                            .unwrap()
                                            .extend(response.as_object().unwrap().clone());
                                        send_frame(input, &reply).await?;
                                        record_screen_call(
                                            &actions,
                                            &frame,
                                            &response,
                                            call_started,
                                        );
                                        continue;
                                    }
                                    use super::phone_port::{
                                        Effect as PhoneEffect, PhoneBinding, PhoneCallCtx,
                                        PhoneMethod, PhoneReadiness,
                                    };
                                    let thread_id = goat2_contracts::ThreadId::new(thread);
                                    let ready = match &phone_readiness {
                                        Some(value) => value.clone(),
                                        None => {
                                            let value = phone_engine.readiness(&thread_id).await;
                                            phone_readiness = Some(value.clone());
                                            value
                                        }
                                    };
                                    let response = match ready {
                                        PhoneReadiness::NotReady { code, next_step } => {
                                            json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false,"nothingSent":true,"safety":{"possibleCommit":false}}})
                                        }
                                        PhoneReadiness::Ready => {
                                            let mut args = frame["args"]
                                                .as_array()
                                                .and_then(|a| a.first())
                                                .cloned()
                                                .unwrap_or_else(|| json!({}));
                                            let target = frame.get("targetRef");
                                            let argument_target = args.get("targetRef");
                                            let binding = bindings.lock().unwrap().resolve_phone(
                                                turn_id,
                                                target,
                                                argument_target,
                                            );
                                            let targetless = matches!(
                                                method,
                                                PhoneMethod::PhoneBind
                                                    | PhoneMethod::PhoneEmergencyStop
                                            );
                                            if ((target.is_some() || argument_target.is_some())
                                                && binding.is_none())
                                                || (target.is_none() && !targetless)
                                            {
                                                let resp = json!({"error":{"code":"stale_reference","message":"The phone target is no longer valid.","effectStarted":false,"nothingSent":true,"safety":{"possibleCommit":false}}});
                                                record_screen_call(
                                                    &actions,
                                                    &frame,
                                                    &resp,
                                                    call_started,
                                                );
                                                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":resp["error"]})).await?;
                                                continue;
                                            }
                                            if let Some(args) = args.as_object_mut() {
                                                args.remove("targetRef");
                                                args.remove("debug");
                                            }
                                            let accepted = binding.as_ref().and(target.cloned());
                                            let call_id = frame["callId"]
                                                .as_u64()
                                                .ok_or(ChildError::Protocol)?;
                                            let ctx = PhoneCallCtx {
                                                thread: thread_id,
                                                run_id: goat2_contracts::RunId::new(run_id),
                                                turn_id: turn_id.into(),
                                                cell_id: cell_id.into(),
                                                call_id,
                                                binding,
                                                target_ref: accepted.clone(),
                                                limits: app_limits,
                                                deadline,
                                            };
                                            if method.is_effecting() {
                                                landed.lock().unwrap().insert(call_id);
                                            }
                                            let result = phone_engine.call(ctx, method, args).await;
                                            let effect = match &result {
                                                Ok(reply) => reply.effect,
                                                Err(error) => error.effect(),
                                            };
                                            if effect.may_have_landed() {
                                                landed.lock().unwrap().insert(call_id);
                                            } else {
                                                landed.lock().unwrap().remove(&call_id);
                                            }
                                            match result {
                                                Ok(mut reply) => {
                                                    if reply.effect == PhoneEffect::Unknown {
                                                        let err_obj = json!({
                                                            "code": "unknown_outcome",
                                                            "message": "Phone action outcome is unverifiable; physical input may have committed.",
                                                            "nextStep": "Observe the phone in a new cell and clear taint before retrying.",
                                                            "effectStarted": true,
                                                            "nothingSent": false,
                                                            "safety": {"possibleCommit": true}
                                                        });
                                                        record_screen_call(
                                                            &actions,
                                                            &frame,
                                                            &json!({"error": err_obj}),
                                                            call_started,
                                                        );
                                                        read_set.abort_all();
                                                        write_queue.clear();
                                                        if let Some(w) = write_inflight.take() {
                                                            w.handle.abort();
                                                        }
                                                        let _ = send_frame(input, &json!({"t":"abort","cellId":cell_id,"callId":call_id,"reason":"taint_abort","error":err_obj})).await;
                                                        let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                                            loop {
                                                                let f = read_frame_cancel_safe(output, &mut read_buf).await?;
                                                                if f["cellId"] == cell_id && f["t"] == "result" {
                                                                    return Ok::<Value, ChildError>(f);
                                                                }
                                                            }
                                                        })
                                                        .await
                                                        .ok()
                                                        .and_then(Result::ok)
                                                        .unwrap_or_else(|| json!({"t":"result","cellId":cell_id,"status":"aborted","abortReason":"taint_abort","abortCallId":call_id,"poisoned":true,"error":err_obj,"console":[]}));
                                                        if notifications_truncated {
                                                            abort_frame["notificationsTruncated"] =
                                                                json!(true);
                                                        }
                                                        return Ok(ChildRunOutput {
                                                            frame: abort_frame,
                                                            needs_human: None,
                                                            unknown_outcome: Some((
                                                                next_step_index,
                                                                method.wire_name().to_owned(),
                                                            )),
                                                            poisoned: true,
                                                        });
                                                    }
                                                    if method == PhoneMethod::PhoneBind {
                                                        let parsed =
                                                            serde_json::from_value::<PhoneBinding>(
                                                                reply
                                                                    .value
                                                                    .get("binding")
                                                                    .unwrap_or(&reply.value)
                                                                    .clone(),
                                                            );
                                                        match parsed {
                                                            Ok(phone_binding) => {
                                                                let id =
                                                                    crate::util::new_id("phone");
                                                                let reference = json!({"kind":"phone","environmentId":thread,"runId":run_id,"turnId":turn_id,"id":id,"generation":1});
                                                                bindings
                                                                    .lock()
                                                                    .unwrap()
                                                                    .mint_phone(
                                                                        id,
                                                                        reference.clone(),
                                                                        phone_binding,
                                                                    );
                                                                if let Some(object) =
                                                                    reply.value.as_object_mut()
                                                                {
                                                                    object.insert(
                                                                        "targetRef".into(),
                                                                        reference,
                                                                    );
                                                                }
                                                            }
                                                            Err(_) => {
                                                                let resp = json!({"error":{"code":"invalid_binding","message":"The phone engine returned an invalid binding.","effectStarted":reply.effect.may_have_landed(),"nothingSent":!reply.effect.may_have_landed(),"safety":{"possibleCommit":reply.effect.may_have_landed()}}});
                                                                record_screen_call(
                                                                    &actions,
                                                                    &frame,
                                                                    &resp,
                                                                    call_started,
                                                                );
                                                                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":resp["error"]})).await?;
                                                                continue;
                                                            }
                                                        }
                                                    } else {
                                                        let mut table = bindings.lock().unwrap();
                                                        table.learn_phone(
                                                            accepted.as_ref(),
                                                            &reply.value,
                                                        );
                                                        if method == PhoneMethod::PhoneClaimControl
                                                        {
                                                            if let Some(epoch) = reply
                                                                .value
                                                                .get("controlEpoch")
                                                                .and_then(Value::as_u64)
                                                            {
                                                                table.update_phone_epoch(
                                                                    accepted.as_ref(),
                                                                    Some(epoch),
                                                                );
                                                            }
                                                        } else if method
                                                            == PhoneMethod::PhoneReleaseControl
                                                        {
                                                            table.update_phone_epoch(
                                                                accepted.as_ref(),
                                                                None,
                                                            );
                                                        }
                                                    }
                                                    let wire_resp =
                                                        json!({"result": {"v": reply.value}});
                                                    let size = serde_json::to_vec(&wire_resp)
                                                        .map_or(usize::MAX, |bytes| bytes.len());
                                                    if size > app_limits.return_bytes as usize {
                                                        let landed_flag =
                                                            reply.effect.may_have_landed();
                                                        json!({"error":{"code":"reply_too_large","message":"The phone engine reply exceeded the cell's return limit.","effectStarted":landed_flag,"nothingSent":!landed_flag,"safety":{"possibleCommit":landed_flag}}})
                                                    } else if let Some(image) = reply.image.take() {
                                                        let landed_flag =
                                                            reply.effect.may_have_landed();
                                                        let mut held = images.lock().unwrap();
                                                        let total: usize = held
                                                            .iter()
                                                            .map(|i| i.bytes.len())
                                                            .sum();
                                                        let named = reply
                                                            .value
                                                            .get("imageRef")
                                                            .and_then(Value::as_str)
                                                            == Some(image.image_ref.as_str());
                                                        let repeated = held.iter().any(|i| {
                                                            i.image_ref == image.image_ref
                                                        });
                                                        if !image.well_formed()
                                                            || !named
                                                            || repeated
                                                        {
                                                            json!({"error":{"code":"invalid_image","message":"The phone engine returned an image that does not match its reply.","effectStarted":landed_flag,"nothingSent":!landed_flag,"safety":{"possibleCommit":landed_flag}}})
                                                        } else if total
                                                            .saturating_add(image.bytes.len())
                                                            > app_limits.image_bytes as usize
                                                        {
                                                            json!({"error":{"code":"image_too_large","message":"The phone screenshot exceeded the cell's image limit.","effectStarted":landed_flag,"nothingSent":!landed_flag,"safety":{"possibleCommit":landed_flag}}})
                                                        } else {
                                                            held.push(image);
                                                            wire_resp
                                                        }
                                                    } else {
                                                        wire_resp
                                                    }
                                                }
                                                Err(error) => {
                                                    let err_resp = serialize_phone_error(&error);
                                                    if error.effect() == PhoneEffect::Unknown {
                                                        record_screen_call(
                                                            &actions,
                                                            &frame,
                                                            &err_resp,
                                                            call_started,
                                                        );
                                                        read_set.abort_all();
                                                        write_queue.clear();
                                                        if let Some(w) = write_inflight.take() {
                                                            w.handle.abort();
                                                        }
                                                        let _ = send_frame(input, &json!({"t":"abort","cellId":cell_id,"callId":call_id,"reason":"taint_abort","error":err_resp["error"]})).await;
                                                        let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                                            loop {
                                                                let f = read_frame_cancel_safe(output, &mut read_buf).await?;
                                                                if f["cellId"] == cell_id && f["t"] == "result" {
                                                                    return Ok::<Value, ChildError>(f);
                                                                }
                                                            }
                                                        })
                                                        .await
                                                        .ok()
                                                        .and_then(Result::ok)
                                                        .unwrap_or_else(|| json!({"t":"result","cellId":cell_id,"status":"aborted","abortReason":"taint_abort","abortCallId":call_id,"poisoned":true,"error":err_resp["error"],"console":[]}));
                                                        if notifications_truncated {
                                                            abort_frame["notificationsTruncated"] =
                                                                json!(true);
                                                        }
                                                        return Ok(ChildRunOutput {
                                                            frame: abort_frame,
                                                            needs_human: None,
                                                            unknown_outcome: Some((
                                                                next_step_index,
                                                                method.wire_name().to_owned(),
                                                            )),
                                                            poisoned: true,
                                                        });
                                                    }
                                                    if method.is_effecting()
                                                        && error.effect().may_have_landed()
                                                    {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    err_resp
                                                }
                                            }
                                        }
                                    };
                                    let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                    reply
                                        .as_object_mut()
                                        .unwrap()
                                        .extend(response.as_object().unwrap().clone());
                                    send_frame(input, &reply).await?;
                                    record_screen_call(&actions, &frame, &response, call_started);
                                    continue;
                                }
                                let app = frame["method"]
                                    .as_str()
                                    .and_then(super::app_port::AppMethod::from_wire);
                                if let (Some(method), Some(engine)) = (app, engine.as_ref()) {
                                    // Collect grouped `Promise.all` desktop batch calls until the
                                    // whole group arrives so `engine.preflight_batch(...)` runs
                                    // atomically BEFORE any member reaches the driver (`DF-604`).
                                    let batch_meta = extract_batch_meta(&frame);
                                    if let Some((index, size)) = batch_meta {
                                        if index == 0 && !pending_batch.is_empty() {
                                            pending_batch.clear();
                                            pending_batch_size = 0;
                                        }
                                        if pending_batch.is_empty() {
                                            pending_batch_size = size;
                                        }
                                        pending_batch.push(PendingBatchCall {
                                            frame,
                                            method,
                                            started: call_started,
                                        });
                                        if pending_batch.len() < pending_batch_size {
                                            continue;
                                        }
                                        let batch_calls = std::mem::take(&mut pending_batch);
                                        pending_batch_size = 0;
                                        use super::app_port::{AppCallCtx, AppReadiness};
                                        let thread_id = goat2_contracts::ThreadId::new(thread);
                                        let ready = match &readiness {
                                            Some(value) => value.clone(),
                                            None => {
                                                let value = engine.readiness(&thread_id).await;
                                                readiness = Some(value.clone());
                                                value
                                            }
                                        };
                                        if let AppReadiness::NotReady { code, next_step } = ready {
                                            for item in batch_calls {
                                                actions.lock().unwrap().note_app(item.method);
                                                let resp = json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false}});
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    item.started,
                                                );
                                            }
                                            continue;
                                        }
                                        if let Some(halted_id) = cell_halted_by {
                                            for item in batch_calls {
                                                actions.lock().unwrap().note_app(item.method);
                                                let resp = not_run_response(halted_id);
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    item.started,
                                                );
                                            }
                                            continue;
                                        }
                                        struct ResolvedBatchItem {
                                            frame: Value,
                                            method: super::app_port::AppMethod,
                                            started: std::time::Instant,
                                            ctx: AppCallCtx,
                                            args: Value,
                                            accepted: Option<Value>,
                                        }
                                        let mut resolved = Vec::with_capacity(batch_calls.len());
                                        let mut stale_error_at: Option<(usize, u64)> = None;
                                        for (idx, item) in batch_calls.iter().enumerate() {
                                            actions.lock().unwrap().note_app(item.method);
                                            let mut args = item.frame["args"]
                                                .as_array()
                                                .and_then(|a| a.first())
                                                .cloned()
                                                .unwrap_or_else(|| json!({}));
                                            let target = item.frame.get("targetRef");
                                            let argument_target = args.get("targetRef");
                                            let binding = bindings.lock().unwrap().resolve(
                                                turn_id,
                                                target,
                                                argument_target,
                                            );
                                            let call_id = item.frame["callId"]
                                                .as_u64()
                                                .ok_or(ChildError::Protocol)?;
                                            if binding.is_none() {
                                                if stale_error_at.is_none() {
                                                    stale_error_at = Some((idx, call_id));
                                                }
                                                continue;
                                            }
                                            if let Some(map) = args.as_object_mut() {
                                                map.remove("targetRef");
                                                map.remove("debug");
                                            }
                                            let accepted = binding.and(target.cloned());
                                            let ctx = AppCallCtx {
                                                thread: thread_id.clone(),
                                                run_id: goat2_contracts::RunId::new(run_id),
                                                turn_id: turn_id.into(),
                                                cell_id: cell_id.into(),
                                                call_id,
                                                binding,
                                                deadline,
                                                target_ref: accepted.clone(),
                                                limits: app_limits,
                                                binding_hints: binding_hints.clone(),
                                            };
                                            resolved.push(ResolvedBatchItem {
                                                frame: item.frame.clone(),
                                                method: item.method,
                                                started: item.started,
                                                ctx,
                                                args,
                                                accepted,
                                            });
                                        }
                                        if let Some((bad_idx, bad_call_id)) = stale_error_at {
                                            for (idx, item) in batch_calls.into_iter().enumerate() {
                                                let resp = if idx == bad_idx {
                                                    json!({"error":{"code":"stale_reference","message":"The app target is no longer valid.","effectStarted":false}})
                                                } else {
                                                    not_run_response(bad_call_id)
                                                };
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    item.started,
                                                );
                                            }
                                            continue;
                                        }
                                        let preflight_inputs: Vec<(
                                            AppCallCtx,
                                            super::app_port::AppMethod,
                                            Value,
                                        )> = resolved
                                            .iter()
                                            .map(|item| {
                                                (item.ctx.clone(), item.method, item.args.clone())
                                            })
                                            .collect();
                                        if let Some(refusals) =
                                            engine.preflight_batch(&preflight_inputs).await
                                        {
                                            for item in resolved {
                                                let resp = refusals
                                                    .iter()
                                                    .find(|(id, _)| *id == item.ctx.call_id)
                                                    .map(|(_, err)| serialize_app_error(err))
                                                    .unwrap_or_else(|| {
                                                        not_run_response(item.ctx.call_id)
                                                    });
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    item.started,
                                                );
                                            }
                                            continue;
                                        }
                                        let mut batch_halted_by: Option<u64> = cell_halted_by;
                                        // C3 fast-path: a preflighted same-target `Promise.all`
                                        // group of >= 2 `press_key` calls dispatches as a single
                                        // `run_steps` driver RPC when the engine supports it.
                                        let press_key_batch_target = if batch_halted_by.is_none()
                                            && resolved.len() >= 2
                                            && resolved.iter().all(|item| {
                                                item.method == super::app_port::AppMethod::PressKey
                                            }) {
                                            let first = resolved[0].ctx.binding;
                                            first.filter(|b| {
                                                b.pid > 0
                                                    && b.window_id > 0
                                                    && resolved
                                                        .iter()
                                                        .all(|item| item.ctx.binding == first)
                                            })
                                        } else {
                                            None
                                        };
                                        let batched_outcomes = if press_key_batch_target.is_some() {
                                            for item in &resolved {
                                                landed.lock().unwrap().insert(item.ctx.call_id);
                                            }
                                            let batch_inputs: Vec<(AppCallCtx, Value)> = resolved
                                                .iter()
                                                .map(|item| (item.ctx.clone(), item.args.clone()))
                                                .collect();
                                            let batch_started = std::time::Instant::now();
                                            match engine.call_press_key_batch(&batch_inputs).await {
                                                Some(outcomes)
                                                    if outcomes.len() == resolved.len() =>
                                                {
                                                    Some((outcomes, batch_started))
                                                }
                                                _ => {
                                                    // Engine fell back to sequential dispatch:
                                                    // unmark speculative landed flags before running
                                                    // steps individually.
                                                    let mut landed_guard = landed.lock().unwrap();
                                                    for item in &resolved {
                                                        landed_guard.remove(&item.ctx.call_id);
                                                    }
                                                    None
                                                }
                                            }
                                        } else {
                                            None
                                        };
                                        if let Some((outcomes, batch_started)) = batched_outcomes {
                                            for (item, result) in resolved.into_iter().zip(outcomes)
                                            {
                                                let step_started = batch_started;
                                                let call_id = item.ctx.call_id;
                                                let effect = match &result {
                                                    Ok(reply) => reply.effect,
                                                    Err(error) => error.effect(),
                                                };
                                                if effect.may_have_landed() {
                                                    landed.lock().unwrap().insert(call_id);
                                                } else {
                                                    landed.lock().unwrap().remove(&call_id);
                                                }
                                                let response = match result {
                                                    Ok(mut reply) => {
                                                        windows_opened.collect(&reply.value);
                                                        bindings.lock().unwrap().learn(
                                                            item.accepted.as_ref(),
                                                            &reply.value,
                                                        );
                                                        let formatted = format_app_reply_response(
                                                            item.method,
                                                            &mut reply,
                                                        );
                                                        if formatted.halts_batch {
                                                            batch_halted_by = Some(call_id);
                                                        }
                                                        if formatted.halts_cell {
                                                            cell_halted_by = Some(call_id);
                                                        }
                                                        let size =
                                                            serde_json::to_vec(&formatted.response)
                                                                .map_or(usize::MAX, |bytes| {
                                                                    bytes.len()
                                                                });
                                                        if size > app_limits.return_bytes as usize {
                                                            let landed =
                                                                reply.effect.may_have_landed();
                                                            json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                        } else {
                                                            formatted.response
                                                        }
                                                    }
                                                    Err(error) => {
                                                        if error.code() == PERMISSION_PENDING {
                                                            actions
                                                                .lock()
                                                                .unwrap()
                                                                .permission_pending = true;
                                                        }
                                                        if batch_halted_by.is_none() {
                                                            batch_halted_by = Some(call_id);
                                                        }
                                                        if error.effect().may_have_landed() {
                                                            cell_halted_by = Some(call_id);
                                                        }
                                                        serialize_app_error(&error)
                                                    }
                                                };
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(response.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &response,
                                                    step_started,
                                                );
                                            }
                                            continue;
                                        }
                                        for item in resolved {
                                            if let Some(halted_id) = batch_halted_by {
                                                let resp = not_run_response(halted_id);
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    std::time::Instant::now(),
                                                );
                                                continue;
                                            }
                                            let step_started = std::time::Instant::now();
                                            let call_id = item.ctx.call_id;
                                            if item.method.is_effecting() {
                                                landed.lock().unwrap().insert(call_id);
                                            }
                                            let result =
                                                engine.call(item.ctx, item.method, item.args).await;
                                            let effect = match &result {
                                                Ok(reply) => reply.effect,
                                                Err(error) => error.effect(),
                                            };
                                            if effect.may_have_landed() {
                                                landed.lock().unwrap().insert(call_id);
                                            } else {
                                                landed.lock().unwrap().remove(&call_id);
                                            }
                                            let response = match result {
                                                Ok(mut reply) => {
                                                    windows_opened.collect(&reply.value);
                                                    bindings.lock().unwrap().learn(
                                                        item.accepted.as_ref(),
                                                        &reply.value,
                                                    );
                                                    let formatted = format_app_reply_response(
                                                        item.method,
                                                        &mut reply,
                                                    );
                                                    if formatted.halts_batch {
                                                        batch_halted_by = Some(call_id);
                                                    }
                                                    if formatted.halts_cell {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    let size =
                                                        serde_json::to_vec(&formatted.response)
                                                            .map_or(usize::MAX, |bytes| {
                                                                bytes.len()
                                                            });
                                                    if size > app_limits.return_bytes as usize {
                                                        let landed = reply.effect.may_have_landed();
                                                        json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                    } else {
                                                        formatted.response
                                                    }
                                                }
                                                Err(error) => {
                                                    if error.code() == PERMISSION_PENDING {
                                                        actions
                                                            .lock()
                                                            .unwrap()
                                                            .permission_pending = true;
                                                    }
                                                    batch_halted_by = Some(call_id);
                                                    if error.effect().may_have_landed() {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    serialize_app_error(&error)
                                                }
                                            };
                                            let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                            reply
                                                .as_object_mut()
                                                .unwrap()
                                                .extend(response.as_object().unwrap().clone());
                                            send_frame(input, &reply).await?;
                                            record_screen_call(
                                                &actions,
                                                &item.frame,
                                                &response,
                                                step_started,
                                            );
                                        }
                                        continue;
                                    }

                                    actions.lock().unwrap().note_app(method);
                                    if method.is_effecting()
                                        && let Some(halted_id) = cell_halted_by
                                    {
                                        let response = not_run_response(halted_id);
                                        let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                        reply
                                            .as_object_mut()
                                            .unwrap()
                                            .extend(response.as_object().unwrap().clone());
                                        send_frame(input, &reply).await?;
                                        record_screen_call(
                                            &actions,
                                            &frame,
                                            &response,
                                            call_started,
                                        );
                                        continue;
                                    }
                                    use super::app_port::{AppCallCtx, AppReadiness};
                                    let thread_id = goat2_contracts::ThreadId::new(thread);
                                    let ready = match &readiness {
                                        Some(value) => value.clone(),
                                        None => {
                                            let value = engine.readiness(&thread_id).await;
                                            readiness = Some(value.clone());
                                            value
                                        }
                                    };
                                    let response = match ready {
                                        AppReadiness::NotReady { code, next_step } => {
                                            json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false}})
                                        }
                                        AppReadiness::Ready => {
                                            let mut args = frame["args"]
                                                .as_array()
                                                .and_then(|a| a.first())
                                                .cloned()
                                                .unwrap_or_else(|| json!({}));
                                            let target = frame.get("targetRef");
                                            let argument_target = args.get("targetRef");
                                            let binding = bindings.lock().unwrap().resolve(
                                                turn_id,
                                                target,
                                                argument_target,
                                            );
                                            let targetless = matches!(
                                                method,
                                                super::app_port::AppMethod::ListApps
                                                    | super::app_port::AppMethod::ListWindows
                                                    | super::app_port::AppMethod::ListMenuBarExtras
                                                    | super::app_port::AppMethod::BindApp
                                                    | super::app_port::AppMethod::LaunchApp
                                            );
                                            if ((target.is_some() || argument_target.is_some())
                                                && binding.is_none())
                                                || (target.is_none() && !targetless)
                                            {
                                                record_screen_call(
                                                    &actions,
                                                    &frame,
                                                    &json!({"error":{"code":"stale_reference","effectStarted":false}}),
                                                    call_started,
                                                );
                                                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"stale_reference","message":"The app target is no longer valid.","effectStarted":false}})).await?;
                                                continue;
                                            }
                                            if let Some(args) = args.as_object_mut() {
                                                args.remove("targetRef");
                                                args.remove("debug");
                                            }
                                            let needs_binding = matches!(
                                                method,
                                                super::app_port::AppMethod::BindApp
                                            ) || (matches!(
                                                method,
                                                super::app_port::AppMethod::LaunchApp
                                            ) && args["bind"] == true);
                                            // The ref the host accepted for this call, if any: the
                                            // engine's label and the only ref this reply may raise.
                                            let accepted = binding.and(target.cloned());
                                            if let Some(ref accepted_ref) = accepted
                                                && let Some(target_id) =
                                                    accepted_ref.get("id").and_then(Value::as_str)
                                            {
                                                let target_gen = accepted_ref
                                                    .get("generation")
                                                    .and_then(Value::as_u64)
                                                    .unwrap_or(1)
                                                    .max(1);
                                                let env_id = accepted_ref
                                                    .get("environmentId")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or(thread)
                                                    .to_owned();
                                                bindings.lock().unwrap().record_cursor_target(
                                                    crate::cursor::ScreenTargetRef {
                                                        thread_id: thread_id.clone(),
                                                        id: target_id.to_owned(),
                                                        kind: crate::cursor::ScreenTargetKind::App,
                                                        environment_id: env_id,
                                                        run_id: run_id.to_owned(),
                                                        turn_id: turn_id.to_owned(),
                                                        generation: target_gen,
                                                    },
                                                );
                                            }
                                            let ctx = AppCallCtx {
                                                thread: thread_id,
                                                run_id: goat2_contracts::RunId::new(run_id),
                                                turn_id: turn_id.into(),
                                                cell_id: cell_id.into(),
                                                call_id: frame["callId"]
                                                    .as_u64()
                                                    .ok_or(ChildError::Protocol)?,
                                                binding,
                                                deadline,
                                                target_ref: accepted.clone(),
                                                limits: app_limits,
                                                binding_hints: binding_hints.clone(),
                                            };
                                            let (req_app_name, req_bundle_id) = if matches!(
                                                method,
                                                super::app_port::AppMethod::BindApp
                                                    | super::app_port::AppMethod::LaunchApp
                                            ) {
                                                (
                                                    args.get("name")
                                                        .or_else(|| args.get("appName"))
                                                        .and_then(Value::as_str)
                                                        .map(str::to_owned),
                                                    args.get("bundle_id")
                                                        .or_else(|| args.get("bundleId"))
                                                        .and_then(Value::as_str)
                                                        .map(str::to_owned),
                                                )
                                            } else {
                                                (None, None)
                                            };
                                            let call_id = ctx.call_id;
                                            // Only a call that can change the app can have landed;
                                            // a read-only call (e.g. WaitFor) cancelled mid-await
                                            // must never report possibleCommit.
                                            if method.is_effecting() {
                                                landed.lock().unwrap().insert(call_id);
                                            }
                                            let result = engine.call(ctx, method, args).await;
                                            let effect = match &result {
                                                Ok(reply) => reply.effect,
                                                Err(error) => error.effect(),
                                            };
                                            if effect.may_have_landed() {
                                                landed.lock().unwrap().insert(call_id);
                                            } else {
                                                landed.lock().unwrap().remove(&call_id);
                                            }
                                            match result {
                                                Ok(mut reply) => {
                                                    windows_opened.collect(&reply.value);
                                                    bindings
                                                        .lock()
                                                        .unwrap()
                                                        .learn(accepted.as_ref(), &reply.value);
                                                    // Only record app display labels on successful
                                                    // bind/launch replies (GOAT 1 parity: never
                                                    // read window or element names from other app
                                                    // replies, and never record failed binds).
                                                    if matches!(
                                                        method,
                                                        super::app_port::AppMethod::BindApp
                                                            | super::app_port::AppMethod::LaunchApp
                                                    ) {
                                                        let reply_app_name = reply
                                                            .value
                                                            .get("appName")
                                                            // A bind's reply is the driver's window
                                                            // row, which names its app app_name.
                                                            .or_else(|| reply.value.get("app_name"))
                                                            .or_else(|| reply.value.get("name"))
                                                            .or_else(|| {
                                                                reply
                                                                    .value
                                                                    .get("app")
                                                                    .and_then(|a| a.get("name"))
                                                            })
                                                            .or_else(|| {
                                                                reply
                                                                    .value
                                                                    .get("app")
                                                                    .and_then(|a| a.get("appName"))
                                                            })
                                                            .and_then(Value::as_str);
                                                        let reply_bundle_id = reply
                                                            .value
                                                            .get("bundleId")
                                                            .or_else(|| {
                                                                reply.value.get("bundle_id")
                                                            })
                                                            .or_else(|| {
                                                                reply
                                                                    .value
                                                                    .get("app")
                                                                    .and_then(|a| a.get("bundleId"))
                                                            })
                                                            .or_else(|| {
                                                                reply.value.get("app").and_then(
                                                                    |a| a.get("bundle_id"),
                                                                )
                                                            })
                                                            .and_then(Value::as_str);
                                                        let target_name = reply_app_name
                                                            .or(req_app_name.as_deref());
                                                        let target_bundle = reply_bundle_id
                                                            .or(req_bundle_id.as_deref());
                                                        if target_name.is_some() {
                                                            actions
                                                                .lock()
                                                                .unwrap()
                                                                .note_app_target(
                                                                    target_name,
                                                                    target_bundle,
                                                                );
                                                        }
                                                    }
                                                    if needs_binding {
                                                        let parsed = serde_json::from_value::<
                                                            super::app_port::AppBinding,
                                                        >(
                                                            reply
                                                                .value
                                                                .get("binding")
                                                                .unwrap_or(&reply.value)
                                                                .clone(),
                                                        );
                                                        match parsed {
                                                            Ok(binding) => {
                                                                let id =
                                                                    crate::util::new_id("target");
                                                                let reference = json!({"kind":"app","environmentId":thread,"runId":run_id,"turnId":turn_id,"id":id,"generation":1});
                                                                bindings.lock().unwrap().mint(
                                                                    id,
                                                                    reference.clone(),
                                                                    binding,
                                                                );
                                                                if let Some(object) =
                                                                    reply.value.as_object_mut()
                                                                {
                                                                    object.insert(
                                                                        "targetRef".into(),
                                                                        reference,
                                                                    );
                                                                }
                                                            }
                                                            Err(_) => {
                                                                record_screen_call(
                                                                    &actions,
                                                                    &frame,
                                                                    &json!({"error":{"code":"invalid_binding","effectStarted":reply.effect.may_have_landed()}}),
                                                                    call_started,
                                                                );
                                                                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"invalid_binding","message":"The app engine returned an invalid binding.","effectStarted":reply.effect.may_have_landed()}})).await?;
                                                                continue;
                                                            }
                                                        }
                                                    }
                                                    let formatted = format_app_reply_response(
                                                        method, &mut reply,
                                                    );
                                                    if formatted.halts_cell {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    // Host backstop (owner ruling): a reply larger than
                                                    // the cell's return limit is refused with a typed
                                                    // error, never truncated; the effect still counts.
                                                    let size =
                                                        serde_json::to_vec(&formatted.response)
                                                            .map_or(usize::MAX, |bytes| {
                                                                bytes.len()
                                                            });
                                                    if size > app_limits.return_bytes as usize {
                                                        let landed = reply.effect.may_have_landed();
                                                        json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                    } else if let Some(image) = reply.image.take() {
                                                        // A screenshot travels beside the value (v1
                                                        // reply.image). It must name itself as the
                                                        // value's imageRef, be png/jpeg, be new in this
                                                        // cell and fit the cell's image budget; a refusal
                                                        // keeps the call's effect.
                                                        let landed = reply.effect.may_have_landed();
                                                        let mut held = images.lock().unwrap();
                                                        let total: usize = held
                                                            .iter()
                                                            .map(|i| i.bytes.len())
                                                            .sum();
                                                        let named = reply
                                                            .value
                                                            .get("imageRef")
                                                            .and_then(Value::as_str)
                                                            == Some(image.image_ref.as_str());
                                                        let repeated = held.iter().any(|i| {
                                                            i.image_ref == image.image_ref
                                                        });
                                                        if !image.well_formed()
                                                            || !named
                                                            || repeated
                                                        {
                                                            json!({"error":{"code":"invalid_image","message":"The app engine returned an image that does not match its reply.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                        } else if total
                                                            .saturating_add(image.bytes.len())
                                                            > app_limits.image_bytes as usize
                                                        {
                                                            json!({"error":{"code":"image_too_large","message":"The screenshot exceeded the cell's image limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                        } else {
                                                            held.push(image);
                                                            formatted.response
                                                        }
                                                    } else {
                                                        formatted.response
                                                    }
                                                }
                                                Err(error) => {
                                                    if error.code() == PERMISSION_PENDING {
                                                        actions
                                                            .lock()
                                                            .unwrap()
                                                            .permission_pending = true;
                                                    }
                                                    if method.is_effecting()
                                                        && error.effect().may_have_landed()
                                                    {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    serialize_app_error(&error)
                                                }
                                            }
                                        }
                                    };
                                    let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                    reply
                                        .as_object_mut()
                                        .unwrap()
                                        .extend(response.as_object().unwrap().clone());
                                    send_frame(input, &reply).await?;
                                    record_screen_call(&actions, &frame, &response, call_started);
                                    continue;
                                }
                                let error = if app.is_some() {
                                    json!({"code":"computer_use_unavailable", "message":"Computer use is not available on this device yet", "effectStarted":false, "nextStep":"Computer use is not available on this device yet"})
                                } else {
                                    json!({"code":"unavailable", "message":"screen targets are not connected yet", "effectStarted":false, "nextStep":"Connect a screen target."})
                                };
                                let response = json!({"error":error});
                                send_frame(input, &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":error})).await?;
                                record_screen_call(&actions, &frame, &response, call_started);
                                None
                            }
                            _ => {
                                read_set.abort_all();
                                if let Some(w) = write_inflight.take() {
                                    w.handle.abort();
                                }
                                return Err(ChildError::Protocol);
                            }
                        }
                    }
                };

                if let Some(done) = completed_goat {
                    let ctx = code_ctx
                        .as_ref()
                        .expect("code_ctx present for goat.* completions");
                    match done.outcome {
                        super::goat_port::GoatCallOutcome::Ok { value } => {
                            match prepare_code_tool_reply(
                                value,
                                done.is_read,
                                code_limits.return_bytes,
                            ) {
                                PreparedCodeReply::Value(bounded) => {
                                    if let (Some(step), Some(fp), Some(key)) =
                                        (done.step_index, done.fingerprint, done.key)
                                        && ctx
                                            .journal
                                            .record_completed(
                                                thread,
                                                &ctx.lineage_id,
                                                step,
                                                &done.path,
                                                fp,
                                                key,
                                                bounded.clone(),
                                            )
                                            .is_err()
                                    {
                                        return Err(ChildError::Protocol);
                                    }
                                    send_frame(
                                        input,
                                        &json!({
                                            "t": "reply",
                                            "cellId": cell_id,
                                            "callId": done.call_id,
                                            "result": {"v": bounded}
                                        }),
                                    )
                                    .await?;
                                }
                                PreparedCodeReply::Error { error, original } => {
                                    if let (Some(step), Some(fp), Some(key)) =
                                        (done.step_index, done.fingerprint, done.key)
                                        && ctx
                                            .journal
                                            .record_completed(
                                                thread,
                                                &ctx.lineage_id,
                                                step,
                                                &done.path,
                                                fp,
                                                key,
                                                original,
                                            )
                                            .is_err()
                                    {
                                        return Err(ChildError::Protocol);
                                    }
                                    send_frame(
                                        input,
                                        &json!({
                                            "t": "reply",
                                            "cellId": cell_id,
                                            "callId": done.call_id,
                                            "error": error
                                        }),
                                    )
                                    .await?;
                                }
                            }
                            if !done.is_read
                                && write_inflight.is_none()
                                && let Some(next_write) = write_queue.pop_front()
                            {
                                write_inflight = Some(spawn_write_task(
                                    next_write,
                                    thread,
                                    &ctx.lineage_id,
                                    ctx.journal.clone(),
                                    ctx.port.clone(),
                                    landed.clone(),
                                ));
                            }
                        }
                        super::goat_port::GoatCallOutcome::Error {
                            code,
                            reason,
                            message,
                            retryable,
                            effect_started,
                        } => {
                            if effect_started
                                && let (Some(step), Some(fp), Some(key)) =
                                    (done.step_index, done.fingerprint, done.key)
                                && ctx
                                    .journal
                                    .record_unknown_outcome(
                                        thread,
                                        &ctx.lineage_id,
                                        step,
                                        &done.path,
                                        fp,
                                        key,
                                    )
                                    .is_err()
                            {
                                return Err(ChildError::Protocol);
                            }
                            send_frame(
                                input,
                                &json!({
                                    "t": "reply",
                                    "cellId": cell_id,
                                    "callId": done.call_id,
                                    "error": {
                                        "code": code,
                                        "reason": reason,
                                        "message": message,
                                        "retryable": retryable,
                                        "effectStarted": effect_started,
                                        "safety": {"possibleCommit": effect_started}
                                    }
                                }),
                            )
                            .await?;
                            if !done.is_read
                                && write_inflight.is_none()
                                && let Some(next_write) = write_queue.pop_front()
                            {
                                write_inflight = Some(spawn_write_task(
                                    next_write,
                                    thread,
                                    &ctx.lineage_id,
                                    ctx.journal.clone(),
                                    ctx.port.clone(),
                                    landed.clone(),
                                ));
                            }
                        }
                        super::goat_port::GoatCallOutcome::NeedsHuman { handoff, next } => {
                            // Triple-guard abort:
                            // 1. Immediately cancel all in-flight reads & stop admitting new writes.
                            read_set.abort_all();
                            write_queue.clear();

                            // 2. Immediately send uncatchable `abort` frame to child and wait
                            //    briefly (<= 500ms) for its `result` frame.
                            let _ = send_frame(
                                input,
                                &json!({
                                    "t": "abort",
                                    "cellId": cell_id,
                                    "callId": done.call_id,
                                    "reason": "needs_human"
                                }),
                            )
                            .await;
                            let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                loop {
                                    let f = read_frame_cancel_safe(output, &mut read_buf).await?;
                                    if f["cellId"] == cell_id && f["t"] == "result" {
                                        return Ok::<Value, ChildError>(f);
                                    }
                                }
                            })
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .unwrap_or_else(|| {
                                json!({
                                    "t": "result",
                                    "cellId": cell_id,
                                    "status": "aborted",
                                    "console": []
                                })
                            });
                            if notifications_truncated {
                                abort_frame["notificationsTruncated"] = json!(true);
                            }

                            // 3. If a write was ALREADY in flight when a concurrent read triggered
                            //    `NeedsHuman`, NEVER abort it blindly: await it bounded by the
                            //    remaining cell wall clock so its outcome is journaled accurately
                            //    (completed -> replayable without double execution; effect_started
                            //    error / timeout -> marked `unknown_outcome` so resume fails closed).
                            if let Some(mut inflight) = write_inflight.take() {
                                let wait_left =
                                    deadline.saturating_duration_since(tokio::time::Instant::now());
                                if let Ok(Ok(write_done)) =
                                    timeout(wait_left, &mut inflight.handle).await
                                {
                                    inflight.mark_settled();
                                    match write_done.outcome {
                                        super::goat_port::GoatCallOutcome::Ok { value } => {
                                            if ctx
                                                .journal
                                                .record_completed(
                                                    thread,
                                                    &ctx.lineage_id,
                                                    inflight.step_index,
                                                    &inflight.path,
                                                    inflight.fingerprint.clone(),
                                                    inflight.key.clone(),
                                                    value,
                                                )
                                                .is_err()
                                            {
                                                return Err(ChildError::Protocol);
                                            }
                                        }
                                        super::goat_port::GoatCallOutcome::Error {
                                            effect_started: false,
                                            ..
                                        }
                                        | super::goat_port::GoatCallOutcome::NeedsHuman {
                                            ..
                                        } => {
                                            landed.lock().unwrap().remove(&inflight.call_id);
                                        }
                                        super::goat_port::GoatCallOutcome::Error {
                                            effect_started: true,
                                            ..
                                        } => {
                                            if ctx
                                                .journal
                                                .record_unknown_outcome(
                                                    thread,
                                                    &ctx.lineage_id,
                                                    inflight.step_index,
                                                    &inflight.path,
                                                    inflight.fingerprint.clone(),
                                                    inflight.key.clone(),
                                                )
                                                .is_err()
                                            {
                                                return Err(ChildError::Protocol);
                                            }
                                            landed.lock().unwrap().insert(inflight.call_id);
                                        }
                                    }
                                }
                                // On timeout or JoinError, `inflight` drops with `settled == false`:
                                // `InFlightWrite::drop` aborts the handle, marks `landed`, and
                                // durably records `unknown_outcome` in the SQLite journal.
                            }

                            let possibly_landed_call_ids: Vec<u64> =
                                landed.lock().unwrap().iter().copied().collect();
                            let blocked_step = done.step_index.unwrap_or(0);
                            let raw_args_summary = super::journal::canonical_json(&done.args);
                            let cell_abort = ctx.journal.abort_summary(
                                thread,
                                &ctx.lineage_id,
                                blocked_step,
                                &done.path,
                                done.line,
                                Some(&raw_args_summary),
                                possibly_landed_call_ids,
                                |s| ctx.port.redact_text(s),
                            );
                            if let (Some(fp), Some(key)) = (done.fingerprint, done.key) {
                                ctx.journal.record_blocked(
                                    thread,
                                    &ctx.lineage_id,
                                    blocked_step,
                                    &done.path,
                                    fp,
                                    key,
                                    handoff.handoff_id.clone(),
                                    done.line,
                                    cell_abort.blocked_call.args_summary.clone(),
                                );
                            }
                            let completed_steps =
                                ctx.journal.completed_steps_meta(thread, &ctx.lineage_id);
                            return Ok(ChildRunOutput {
                                frame: abort_frame,
                                needs_human: Some(Box::new(
                                    super::goat_port::CellNeedsHumanAbort {
                                        handoff,
                                        next,
                                        blocked_step,
                                        blocked_path: done.path,
                                        blocked_line: done.line,
                                        blocked_args: done.args,
                                        cell_abort,
                                        completed_steps,
                                    },
                                )),
                                unknown_outcome: None,
                                poisoned: true,
                            });
                        }
                    }
                }
            }
        };
        match timeout(remaining, work).await {
            Ok(Ok(result)) => {
                if result.poisoned || result.needs_human.is_some() {
                    self.kill().await;
                }
                Ok(result)
            }
            Ok(Err(e)) => {
                self.kill().await;
                Err(e)
            }
            Err(_) => {
                self.kill().await;
                Err(ChildError::Deadline)
            }
        }
    }
}

impl Drop for ScreenChild {
    fn drop(&mut self) {
        self.kill_group();
    }
}

async fn cell_in_plan_mode(
    code_ctx: Option<&super::goat_port::CodeCellRunContext>,
    engine: Option<&dyn super::app_port::AppEngine>,
    thread: &str,
) -> bool {
    if let Some(ctx) = code_ctx
        && ctx.port.is_plan_mode().await
    {
        return true;
    }
    if let Some(engine) = engine {
        return engine
            .is_plan_mode(&goat2_contracts::ThreadId::new(thread))
            .await;
    }
    false
}

async fn handle_cursor_call(
    method: &str,
    frame: &Value,
    run_id: &str,
    engine: Option<&dyn super::app_port::AppEngine>,
    cursor_phases: Option<&crate::cursor::ScreenCursorPhases>,
) -> Value {
    let invalid = |message: &str| {
        json!({
            "error": {
                "code": "invalid_argument",
                "message": message,
                "effectStarted": false,
                "safety": {"possibleCommit": false}
            }
        })
    };
    if frame.get("targetRef").is_some() {
        return invalid("screen.cursor calls do not take a target reference.");
    }
    let Some(args) = frame.get("args").and_then(Value::as_array) else {
        return invalid("screen.cursor call arguments must be an array.");
    };
    let host_allowed = engine.is_none_or(|e| e.host_cursor_allowed());
    match method {
        "cursor_state" => {
            if args.len() > 1 {
                return invalid("screen.cursor.state() takes no arguments.");
            }
            if let Some(first) = args.first() {
                match first.as_object() {
                    Some(map) if map.is_empty() => {}
                    _ => return invalid("screen.cursor.state() takes no arguments."),
                }
            }
            let view = cursor_phases.map(|phases| phases.view(run_id));
            let agent_enabled = view.is_none_or(|v| v.enabled);
            let overlay_enabled =
                cursor_phases.is_none_or(|phases| phases.native_overlay_enabled());
            let engine_effective = engine.is_none_or(|e| e.effective_cursor_enabled());
            let enabled = host_allowed && agent_enabled && overlay_enabled && engine_effective;
            let visible = enabled && view.is_some_and(|v| v.visible);
            json!({
                "result": {
                    "v": {
                        "enabled": enabled,
                        "visible": visible
                    }
                }
            })
        }
        "cursor_set_enabled" => {
            if args.len() != 1 {
                return invalid("screen.cursor.setEnabled(enabled) requires a boolean.");
            }
            let Some(map) = args[0].as_object() else {
                return invalid("screen.cursor.setEnabled(enabled) requires a boolean.");
            };
            if map.len() != 1 {
                return invalid(
                    "screen.cursor.setEnabled(enabled) only accepts the boolean enabled flag.",
                );
            }
            let Some(requested) = map.get("enabled").and_then(Value::as_bool) else {
                return invalid("screen.cursor.setEnabled(enabled) requires a boolean.");
            };
            if let Some(phases) = cursor_phases {
                phases.set_enabled(run_id, requested);
            }
            let overlay_enabled =
                cursor_phases.map_or(requested, |phases| phases.native_overlay_enabled());
            let engine_effective = if let Some(eng) = engine {
                eng.set_agent_cursor_enabled(overlay_enabled).await
            } else {
                overlay_enabled
            };
            let host_allowed = engine.is_none_or(|e| e.host_cursor_allowed());
            let view = cursor_phases.map(|phases| phases.view(run_id));
            let agent_enabled = view.map_or(requested, |v| v.enabled);
            let enabled = host_allowed && agent_enabled && overlay_enabled && engine_effective;
            let visible = enabled && view.is_some_and(|v| v.visible);
            json!({
                "result": {
                    "v": {
                        "enabled": enabled,
                        "visible": visible
                    }
                }
            })
        }
        _ => invalid("Unknown screen.cursor method."),
    }
}

#[cfg(test)]
mod receipt_tests {
    #[test]
    fn screen_call_receipt_refusal_never_records_typed_values() {
        let actions = std::sync::Mutex::new(super::super::supervisor::CellActions::default());
        let frame = serde_json::json!({"method":"type_text","args":[{"text":"private typed text", "value":"secret-value", "name":"private window", "url":"https://example.com/private"}]});
        let response = serde_json::json!({"error":{"code":"screen_paused","effectStarted":false,"message":"private text"}});
        super::record_screen_call(&actions, &frame, &response, std::time::Instant::now());
        let actions = actions.lock().unwrap();
        assert_eq!(actions.calls[0].outcome, "refused");
        assert_eq!(
            actions.calls[0].error_code.as_deref(),
            Some("screen_paused")
        );
        let json = serde_json::to_string(&actions.calls).unwrap();
        for secret in ["private", "secret-value", "https://"] {
            assert!(!json.contains(secret));
        }
    }

    #[test]
    fn screen_call_receipt_preserves_partial_and_unknown_outcomes() {
        let actions = std::sync::Mutex::new(super::super::supervisor::CellActions::default());
        super::record_screen_call(
            &actions,
            &serde_json::json!({"method":"click","args":[{}]}),
            &serde_json::json!({"result":{"v":{"category":"partial"}}}),
            std::time::Instant::now(),
        );
        super::record_screen_call(
            &actions,
            &serde_json::json!({"method":"click","args":[{}]}),
            &serde_json::json!({"error":{"code":"unknown_outcome","effectStarted":true}}),
            std::time::Instant::now(),
        );
        let actions = actions.lock().unwrap();
        assert_eq!(actions.calls[0].outcome, "partial");
        assert_eq!(actions.calls[1].outcome, "unknown_outcome");
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn cell_request() -> CellRequest<'static> {
        static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
        CellRequest {
            brain_deadline: None,
            run_id: "run",
            turn_id: "turn",
            cell_id: "cell",
            code: "",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: super::super::goat_port::CellMode::Screen,
            code_ctx: None,
            binding_hints: &HINTS,
            upload_roots: &[],
        }
    }
    /// A child that speaks the frame protocol directly, so the host's own checks are tested
    /// without the real child's checks in front of them. The handshake (ready line) proves it
    /// started before the cell deadline is armed.
    fn protocol_child(dir: &std::path::Path, calls: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let body = format!(
            "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\n{calls}echo '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\"}}'\nread end\n"
        );
        let path = dir.join("protocol-child");
        let source = dir.join("protocol-child.src");
        std::fs::write(&source, body).unwrap();
        assert!(
            std::process::Command::new("cp")
                .arg(&source)
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn call_line(id: u64, method: &str, args: &str, target: Option<&str>) -> String {
        let target = target
            .map(|t| format!(",\"targetRef\":{t}"))
            .unwrap_or_default();
        format!(
            "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":{id},\"method\":\"{method}\",\"args\":[{args}]{target}}}'\nread reply\n"
        )
    }

    async fn run_protocol_child(
        calls: &str,
    ) -> (
        Result<Value, ChildError>,
        std::sync::Arc<super::super::app_port::fake::FakeApp>,
        std::collections::BTreeSet<u64>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
        let mut child = ScreenChild::spawn(&protocol_child(dir.path(), calls))
            .await
            .unwrap();
        let result = child
            .run_with_engine(
                cell_request(),
                "thread",
                Some(app.clone()),
                None,
                None,
                Default::default(),
                landed.clone(),
                Default::default(),
                Default::default(),
            )
            .await
            .map(|o| o.frame);
        let landed = landed.lock().unwrap().clone();
        (result, app, landed)
    }

    #[tokio::test]
    async fn paused_app_receipt_is_recorded_after_dispatcher_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        app.set_not_ready("screen_paused", "Resume computer use");
        let actions = std::sync::Arc::new(std::sync::Mutex::new(
            super::super::supervisor::CellActions::default(),
        ));
        let mut child = ScreenChild::spawn(&protocol_child(
            dir.path(),
            &call_line(1, "type_text", "{\"text\":\"private\"}", None),
        ))
        .await
        .unwrap();
        child
            .run_with_engine(
                cell_request(),
                "thread",
                Some(app),
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                actions.clone(),
            )
            .await
            .unwrap();
        let calls = &actions.lock().unwrap().calls;
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].outcome, "refused");
        assert_eq!(calls[0].error_code.as_deref(), Some("screen_paused"));
        assert!(!serde_json::to_string(calls).unwrap().contains("private"));
    }

    /// C4 review R2 P1: a cell of the Pool's main bot runs under the absolute end of its brain
    /// permit. Started after it (it waited for a slot or the machine slept: here the wall clock is
    /// past it) or reaching it on either clock, every call is refused unsent and nothing reaches
    /// the engine; a permit still good lets the same call through.
    #[tokio::test]
    async fn a_cell_past_its_brain_permit_sends_nothing() {
        let wall_now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let calls = call_line(1, "launch_app", "{\"name\":\"X\"}", None);
        let run = |deadline: Option<(std::time::Instant, u64)>| {
            let calls = calls.clone();
            async move {
                let dir = tempfile::tempdir().unwrap();
                let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
                let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
                let mut child = ScreenChild::spawn(&protocol_child(dir.path(), &calls))
                    .await
                    .unwrap();
                let result = child
                    .run_with_engine(
                        CellRequest {
                            brain_deadline: deadline,
                            ..cell_request()
                        },
                        "thread",
                        Some(app.clone()),
                        None,
                        None,
                        Default::default(),
                        landed.clone(),
                        Default::default(),
                        Default::default(),
                    )
                    .await
                    .map(|o| o.frame);
                let landed = landed.lock().unwrap().clone();
                (result, app.calls().len(), landed)
            }
        };
        let later = std::time::Instant::now() + Duration::from_secs(60);
        // The wall clock is past the permit (slept, or started late): refused, nothing landed.
        let (result, sent, landed) = run(Some((later, wall_now.saturating_sub(1)))).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(sent, 0, "nothing reached the engine");
        assert!(landed.is_empty());
        // The monotonic clock is past it (the cell's own deadline is no later): nothing sent.
        let (_, sent, landed) = run(Some((std::time::Instant::now(), wall_now + 60_000))).await;
        assert_eq!(sent, 0, "nothing reached the engine");
        assert!(landed.is_empty());
        // A permit still good: the call runs.
        let (result, sent, _) = run(Some((later, wall_now + 60_000))).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(sent, 1);
    }

    #[tokio::test]
    async fn a_reused_call_id_ends_the_cell_and_keeps_the_possibly_landed_call() {
        let calls = call_line(1, "launch_app", "{\"name\":\"X\"}", None)
            + &call_line(1, "list_apps", "{}", None);
        let (result, app, landed) = run_protocol_child(&calls).await;
        assert!(matches!(result, Err(ChildError::Protocol)), "{result:?}");
        assert_eq!(
            app.calls().len(),
            1,
            "the reused id never reaches the engine"
        );
        assert!(
            landed.contains(&1),
            "a later result cannot erase a possibly landed call"
        );
    }

    #[tokio::test]
    async fn the_host_refuses_a_sixty_fifth_call_from_a_child_without_its_own_limit() {
        let calls: String = (1..=65)
            .map(|id| call_line(id, "list_apps", "{}", None))
            .collect();
        let (result, app, _) = run_protocol_child(&calls).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(app.calls().len(), 64);
    }

    #[tokio::test]
    async fn the_host_refuses_a_forged_target_from_a_child_without_its_own_checks() {
        let calls = call_line(
            1,
            "click",
            "{}",
            Some("{\"kind\":\"app\",\"id\":\"forged\"}"),
        ) + &call_line(2, "click", "{}", None);
        let (result, app, landed) = run_protocol_child(&calls).await;
        assert!(result.is_ok(), "{result:?}");
        assert!(
            app.calls().is_empty(),
            "no engine call for a forged or missing target"
        );
        assert!(landed.is_empty());
    }

    #[test]
    fn host_call_budget_refuses_sixty_fifth_call() {
        let mut budget = CallBudget::default();
        for _ in 0..64 {
            assert!(budget.admit());
        }
        assert!(!budget.admit());
        assert!(!budget.admit());
    }

    #[test]
    fn references_match_minted_fields_and_a_generation_the_engine_issued() {
        use super::super::app_port::AppBinding;
        let minted = json!({"kind":"app","environmentId":"t","runId":"r","turnId":"one","id":"opaque","generation":1});
        let at = |generation: u64| {
            let mut reference = minted.clone();
            reference["generation"] = json!(generation);
            reference
        };
        let mut table = Bindings {
            turn: "one".into(),
            ..Bindings::default()
        };
        table.mint(
            "opaque".into(),
            minted.clone(),
            AppBinding {
                pid: 2,
                window_id: 3,
            },
        );
        let ok = |table: &Bindings, reference: &Value| {
            table
                .resolve("one", Some(reference), Some(reference))
                .is_some()
        };
        assert!(ok(&table, &minted));
        assert!(
            !ok(&table, &at(2)),
            "a generation the engine never returned"
        );
        assert!(!ok(&table, &at(0)), "below the minted generation");
        // The engine raises it (v1: observe followed a sheet); older issued ones stay accepted.
        table.learn(Some(&minted), &json!({"targetRef": at(3)}));
        assert!(ok(&table, &at(3)));
        assert!(ok(&table, &at(2)));
        assert!(ok(&table, &minted));
        assert!(!ok(&table, &at(4)));
        // A raised ref for another turn teaches nothing; a lower one never lowers it.
        let mut other = at(9);
        other["turnId"] = json!("two");
        table.learn(Some(&minted), &json!({"observation": {"targetRef": other}}));
        table.learn(Some(&minted), &json!({"targetRef": at(2)}));
        assert!(!ok(&table, &at(9)));
        assert!(ok(&table, &at(3)));
        // Only the ref accepted for the call can be raised: a reply to a call on another
        // target, or to a targetless call, raises nothing (review P1).
        let other_minted = json!({"kind":"app","environmentId":"t","runId":"r","turnId":"one","id":"other","generation":1});
        table.mint(
            "other".into(),
            other_minted.clone(),
            AppBinding {
                pid: 4,
                window_id: 5,
            },
        );
        let mut other_raised = other_minted.clone();
        other_raised["generation"] = json!(7);
        table.learn(Some(&minted), &json!({"targetRef": other_raised}));
        table.learn(None, &json!({"targetRef": other_raised}));
        assert!(
            !ok(&table, &other_raised),
            "raised through another target's call"
        );
        table.learn(None, &json!({"targetRef": at(5)}));
        assert!(!ok(&table, &at(5)), "raised through a targetless call");
        table.learn(Some(&other_minted), &json!({"targetRef": other_raised}));
        assert!(ok(&table, &other_raised), "raised through its own call");
        // Every other field must equal the minted ref, the turn must match, and the frame's
        // targetRef must equal the one in the args.
        let mut forged = minted.clone();
        forged["kind"] = json!("tab");
        assert!(!ok(&table, &forged));
        assert!(!ok(&table, &json!({"id":"forged","generation":1})));
        assert!(table.resolve("two", Some(&minted), Some(&minted)).is_none());
        assert!(table.resolve("one", Some(&minted), Some(&at(3))).is_none());
    }

    /// Generation flow through the real dispatcher with a protocol-level child: bind, observe
    /// (the engine raises the generation), then input at the raised, an older issued and a
    /// never-issued generation.
    #[tokio::test]
    async fn the_host_follows_engine_generations_and_refuses_a_generation_never_issued() {
        use super::super::app_port::{AppMethod, Effect};
        let reference = |g: u32| {
            format!(
                r#"{{\"environmentId\":\"thread\",\"generation\":{g},\"id\":\"$ID\",\"kind\":\"app\",\"runId\":\"run\",\"turnId\":\"turn\"}}"#
            )
        };
        let call = |id: u32, method: &str, g: u32| {
            let r = reference(g);
            format!(
                r#"echo "{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":{id},\"method\":\"{method}\",\"args\":[{{\"targetRef\":{r}}}],\"targetRef\":{r}}}"
read reply
"#
            )
        };
        let calls = call_line(1, "bind_app", "{\"name\":\"X\"}", None)
            + r#"ID=$(printf '%s' "$reply" | sed -n 's/.*"id":"\(target[^"]*\)".*/\1/p')
"# + &call(2, "get_window_state", 1)
            + &call(3, "click", 2)
            + &call(4, "click", 1)
            + &call(5, "click", 3);
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        app.reply(
            AppMethod::BindApp,
            json!({"binding": {"pid": 1, "windowId": 2}}),
            Effect::NotSent,
        );
        app.bump_target_ref(AppMethod::GetWindowState);
        let mut child = ScreenChild::spawn(&protocol_child(dir.path(), &calls))
            .await
            .unwrap();
        let result = child
            .run_with_engine(
                cell_request(),
                "thread",
                Some(app.clone()),
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        let calls = app.calls();
        let seen: Vec<_> = calls
            .iter()
            .map(|c| {
                (
                    c.method,
                    c.ctx
                        .target_ref
                        .as_ref()
                        .and_then(|r| r["generation"].as_u64()),
                )
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                (AppMethod::BindApp, None),
                (AppMethod::GetWindowState, Some(1)),
                (AppMethod::Click, Some(2)),
                (AppMethod::Click, Some(1)),
            ],
            "generation 3 was never issued, so its click never reaches the engine"
        );
        let id = calls[1].ctx.target_ref.as_ref().unwrap()["id"]
            .as_str()
            .unwrap();
        assert!(id.starts_with("target"), "{id}");
        assert_eq!(
            calls[1].ctx.limits,
            super::super::app_port::AppLimits::default(),
            "no lowered limits: the contract defaults"
        );
        assert!(
            calls[1].args.get("targetRef").is_none(),
            "targetRef stays out of args"
        );
    }

    #[tokio::test]
    async fn app_calls_without_engine_explain_unavailability() {
        let mut child = ScreenChild::spawn(&crate::screen::test_support::ensure_helper())
            .await
            .unwrap();
        let result = child.run(CellRequest { code: "try { return await screen.list_apps() } catch (e) { return ({code:e.code, nextStep:e.nextStep, nothingSent:e.nothingSent}) }", ..cell_request() }).await.unwrap();
        assert_eq!(
            result["value"],
            json!({"code":"computer_use_unavailable", "nextStep":"Computer use is not available on this device yet", "nothingSent":true})
        );
    }

    #[tokio::test]
    async fn helper_has_own_process_group_and_lower_priority() {
        let mut child = ScreenChild::spawn(&crate::screen::test_support::ensure_helper())
            .await
            .unwrap();
        let pid = child.child.id().unwrap() as libc::pid_t;
        // SAFETY: querying the live child does not change process state.
        let (group, priority, host) = unsafe {
            (
                libc::getpgid(pid),
                libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t),
                libc::getpriority(libc::PRIO_PROCESS, 0),
            )
        };
        child.kill().await;
        assert_eq!(group, pid);
        assert_eq!(
            priority,
            (host + 10).min(19),
            "the cell runs 10 below the spawning thread"
        );
    }

    /// The engine sees the cell's lowered limits, and a reply larger than the return limit is
    /// refused with a typed error that keeps whether the call may have acted.
    #[tokio::test]
    async fn app_calls_carry_the_cell_limits_and_oversized_replies_are_refused() {
        use super::super::app_port::{AppLimits, AppMethod, Effect};
        let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
        let calls = call_line(1, "list_apps", "{}", None)
            + record
            + &call_line(2, "launch_app", "{\"name\":\"X\"}", None)
            + record;
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        app.reply(
            AppMethod::ListApps,
            json!({"apps": "x".repeat(200)}),
            Effect::NotSent,
        );
        app.reply(
            AppMethod::LaunchApp,
            json!({"log": "y".repeat(200)}),
            Effect::Started,
        );
        let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
        let path = protocol_child(dir.path(), &calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let result = child
            .run_with_engine(
                CellRequest {
                    limits: json!({"returnBytes": 64, "treeBytes": 512}),
                    ..cell_request()
                },
                "thread",
                Some(app.clone()),
                None,
                None,
                Default::default(),
                landed.clone(),
                Default::default(),
                Default::default(),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        let calls = app.calls();
        assert_eq!(calls.len(), 2);
        for call in &calls {
            assert_eq!(
                call.ctx.limits,
                AppLimits {
                    tree_bytes: 512,
                    return_bytes: 64,
                    image_bytes: goat2_contracts::screen_run::SCREEN_IMAGE_BYTES,
                }
            );
        }
        // The child wrote its result line only after recording every reply, so the file is complete.
        let replies: Vec<Value> = std::fs::read_to_string(path.with_extension("replies"))
            .or_else(|_| std::fs::read_to_string(format!("{}.replies", path.display())))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 2);
        assert_eq!(
            replies[0]["error"]["code"], "reply_too_large",
            "{}",
            replies[0]
        );
        assert_eq!(replies[0]["error"]["effectStarted"], false);
        assert_eq!(
            replies[1]["error"]["code"], "reply_too_large",
            "{}",
            replies[1]
        );
        assert_eq!(replies[1]["error"]["effectStarted"], true);
        assert!(landed.lock().unwrap().contains(&2));
        assert!(!landed.lock().unwrap().contains(&1));
    }

    /// Screenshot rules at the host: the image must name itself as the value's imageRef, be
    /// png or jpeg, be new in the cell and fit the cell's image budget; each refusal keeps the
    /// call's effect and nothing refused is held.
    #[tokio::test]
    async fn screenshots_are_checked_against_their_reply_and_the_cell_image_budget() {
        use super::super::app_port::{AppImage, AppMethod, Effect};
        let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
        let calls: String = (1..=4)
            .map(|id| call_line(id, "list_apps", "{}", None) + record)
            .chain(std::iter::once(
                call_line(5, "launch_app", "{\"name\":\"X\"}", None) + record,
            ))
            .collect();
        let image = |r: &str, mime: &'static str, len: usize| AppImage {
            image_ref: r.into(),
            mime_type: mime,
            bytes: vec![1; len],
        };
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        let list = |value: Value, img: AppImage| {
            app.reply_with_image(AppMethod::ListApps, value, img, Effect::NotSent)
        };
        list(json!({"imageRef":"a"}), image("a", "image/png", 4));
        list(json!({"imageRef":"x"}), image("b", "image/png", 1));
        list(json!({"imageRef":"c"}), image("c", "image/gif", 1));
        list(json!({"imageRef":"a"}), image("a", "image/jpeg", 1));
        app.reply_with_image(
            AppMethod::LaunchApp,
            json!({"imageRef":"d"}),
            image("d", "image/png", 8),
            Effect::Started,
        );
        let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
        let held = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let path = protocol_child(dir.path(), &calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let result = child
            .run_with_engine(
                CellRequest {
                    limits: json!({"imageBytes": 10}),
                    ..cell_request()
                },
                "thread",
                Some(app.clone()),
                None,
                None,
                Default::default(),
                landed.clone(),
                held.clone(),
                Default::default(),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        // The child wrote its result line only after recording every reply, so the file is complete.
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 5);
        assert_eq!(replies[0]["result"]["v"]["imageRef"], "a", "{}", replies[0]);
        for (reply, code, started) in [
            (&replies[1], "invalid_image", false),
            (&replies[2], "invalid_image", false),
            (&replies[3], "invalid_image", false),
            (&replies[4], "image_too_large", true),
        ] {
            assert_eq!(reply["error"]["code"], code, "{reply}");
            assert_eq!(reply["error"]["effectStarted"], started, "{reply}");
        }
        let held = held.lock().unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].image_ref, "a");
        assert!(landed.lock().unwrap().contains(&5));
    }

    struct MockGoatPort {
        read_barrier: Option<Arc<tokio::sync::Barrier>>,
        write_active: std::sync::atomic::AtomicUsize,
        write_max_overlap: std::sync::atomic::AtomicUsize,
        calls: std::sync::Mutex<Vec<(String, Value, Option<String>)>>,
        needs_human_on: Option<String>,
    }

    impl MockGoatPort {
        fn new() -> Self {
            Self {
                read_barrier: None,
                write_active: std::sync::atomic::AtomicUsize::new(0),
                write_max_overlap: std::sync::atomic::AtomicUsize::new(0),
                calls: std::sync::Mutex::new(Vec::new()),
                needs_human_on: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl super::super::goat_port::GoatCallPort for MockGoatPort {
        fn is_read_only(&self, path: &str) -> Option<bool> {
            match path {
                "thread.list" | "thread.read" | "workspace.read" | "goat.describe" => Some(true),
                "provider.update" | "thread.send" | "task.create" => Some(false),
                _ => None,
            }
        }

        async fn call(
            &self,
            path: &str,
            args: Value,
            idempotency_key: Option<String>,
            _meta: super::super::goat_port::CodeCellCallMeta,
        ) -> super::super::goat_port::GoatCallOutcome {
            use super::super::goat_port::GoatCallOutcome;
            self.calls.lock().unwrap().push((
                path.to_owned(),
                args.clone(),
                idempotency_key.clone(),
            ));

            if self.needs_human_on.as_deref() == Some(path) {
                return GoatCallOutcome::NeedsHuman {
                    handoff: crate::api::Handoff {
                        handoff_id: "req_code_approval".to_owned(),
                        approval: None,
                        kind: "approval".to_owned(),
                        title: format!("Approve {path}"),
                        state: "pending".to_owned(),
                        expires_at: None,
                        target_path: path.to_owned(),
                    },
                    next: Some(crate::api::NextCall {
                        after: "approval".to_owned(),
                        path: "code.run".to_owned(),
                        args: None,
                    }),
                };
            }

            if self.is_read_only(path) == Some(true) {
                if let Some(barrier) = &self.read_barrier {
                    barrier.wait().await;
                }
                return GoatCallOutcome::Ok {
                    value: json!({"ok": true, "path": path, "args": args, "key": idempotency_key}),
                };
            }

            // Write path: track concurrency to prove writes are strictly serialized.
            let active = self.write_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.write_max_overlap.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(25)).await;
            self.write_active.fetch_sub(1, Ordering::SeqCst);
            GoatCallOutcome::Ok {
                value: json!({"written": true, "path": path, "args": args, "key": idempotency_key}),
            }
        }

        fn redact_text(&self, text: &str) -> String {
            text.replace("SECRET_KEY_VALUE", "[REDACTED]")
        }
    }

    #[tokio::test]
    async fn code_mode_runs_reads_in_parallel_and_serializes_writes_fifo() {
        let mut port_raw = MockGoatPort::new();
        // Barrier of 2 proves BOTH read calls are simultaneously in flight on the JoinSet!
        port_raw.read_barrier = Some(Arc::new(tokio::sync::Barrier::new(2)));
        let port = Arc::new(port_raw);
        let journal = Arc::new(super::super::journal::CellJournalStore::new());
        let ctx = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_par".to_owned(),
            port: port.clone(),
            journal,
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };

        // Emit 2 parallel reads AND 2 pipelined writes before reading replies.
        let calls = concat!(
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"workspace.read\",\"args\":[{\"path\":\"a.txt\"}],\"parallel\":true}'\n",
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"goat.call\",\"path\":\"workspace.read\",\"args\":[{\"path\":\"b.txt\"}],\"parallel\":true}'\n",
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":3,\"method\":\"goat.call\",\"path\":\"thread.send\",\"args\":[{\"seq\":1}]}'\n",
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":4,\"method\":\"goat.call\",\"path\":\"thread.send\",\"args\":[{\"seq\":2}]}'\n",
            "read r1\nprintf '%s\\n' \"$r1\" >> \"$0.replies\"\n",
            "read r2\nprintf '%s\\n' \"$r2\" >> \"$0.replies\"\n",
            "read r3\nprintf '%s\\n' \"$r3\" >> \"$0.replies\"\n",
            "read r4\nprintf '%s\\n' \"$r4\" >> \"$0.replies\"\n",
        );
        let dir = tempfile::tempdir().unwrap();
        let path = protocol_child(dir.path(), calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let out = child
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out.frame["status"], "completed");
        assert!(out.needs_human.is_none());
        assert_eq!(
            port.write_max_overlap.load(Ordering::SeqCst),
            1,
            "writes must never overlap"
        );
        let recorded = port.calls.lock().unwrap();
        let write_seqs: Vec<u64> = recorded
            .iter()
            .filter(|(p, _, _)| p == "thread.send")
            .map(|(_, a, _)| a["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(write_seqs, vec![1, 2], "writes must execute strictly FIFO");
        // Also verify workspace.read preserved its own `path` argument (not confused with tool path).
        let read_files: Vec<&str> = recorded
            .iter()
            .filter(|(p, _, _)| p == "workspace.read")
            .map(|(_, a, _)| a["path"].as_str().unwrap())
            .collect();
        assert_eq!(read_files.len(), 2);
        assert!(read_files.contains(&"a.txt") && read_files.contains(&"b.txt"));
    }

    #[tokio::test]
    async fn code_mode_rejects_parallel_write_and_wait_and_enforces_task_caps() {
        let port = Arc::new(MockGoatPort::new());
        let journal = Arc::new(super::super::journal::CellJournalStore::new());
        let turn_tasks = Arc::new(std::sync::atomic::AtomicU32::new(6)); // Only 2 left in turn!
        let ctx = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_guards".to_owned(),
            port: port.clone(),
            journal,
            turn_task_count: turn_tasks.clone(),
        };
        let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
        let calls = format!(
            "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"provider.update\",\"args\":[{{}}],\"parallel\":true}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"goat.call\",\"path\":\"thread.wait\",\"args\":[{{}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":3,\"method\":\"goat.task\",\"args\":[{{\"task\":\"a\",\"mode\":\"wait\"}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":4,\"method\":\"goat.task\",\"args\":[{{\"task\":\"t1\"}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":5,\"method\":\"goat.task\",\"args\":[{{\"task\":\"t2\"}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":6,\"method\":\"goat.task\",\"args\":[{{\"task\":\"t3\"}}]}}'\nread reply\n{record}"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = protocol_child(dir.path(), &calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let out = child
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out.frame["status"], "completed");
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies[0]["error"]["code"], "parallel_read_only");
        assert_eq!(replies[1]["error"]["code"], "invalid_argument");
        assert_eq!(replies[2]["error"]["code"], "invalid_argument");
        assert_eq!(replies[3]["result"]["v"]["args"]["mode"], "async");
        assert_eq!(replies[4]["result"]["v"]["args"]["mode"], "async");
        assert_eq!(replies[5]["error"]["code"], "task_limit");
        assert_eq!(turn_tasks.load(Ordering::SeqCst), 8);
    }

    #[tokio::test]
    async fn code_mode_needs_human_aborts_cell_and_resume_replays_completed_steps() {
        let mut port_raw = MockGoatPort::new();
        port_raw.needs_human_on = Some("provider.update".to_owned());
        let port = Arc::new(port_raw);
        let journal = Arc::new(super::super::journal::CellJournalStore::new());

        // Step 0 completes (`thread.list`), Step 1 blocks (`provider.update` with a secret in args).
        // Child reads the `abort` frame and replies with `status: "aborted"`.
        let calls1 = concat!(
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"thread.list\",\"args\":[{\"limit\":5}],\"callLine\":2}'\n",
            "read r1\n",
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"goat.call\",\"path\":\"provider.update\",\"args\":[{\"token\":\"SECRET_KEY_VALUE\"}],\"callLine\":4}'\n",
            "read abort_frame\n",
            "printf '%s\\n' \"$abort_frame\" > \"$0.abort\"\n",
            "echo '{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"aborted\",\"console\":[]}'\n",
        );
        let dir = tempfile::tempdir().unwrap();
        let path1 = protocol_child(dir.path(), calls1);
        let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
        let ctx1 = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_resume".to_owned(),
            port: port.clone(),
            journal: journal.clone(),
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let out1 = child1
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx1),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert!(out1.poisoned);
        let abort = out1.needs_human.expect("needs_human abort");
        assert_eq!(abort.blocked_step, 1);
        assert_eq!(abort.blocked_path, "provider.update");
        assert_eq!(abort.blocked_line, Some(4));
        assert_eq!(abort.cell_abort.completed_count, 1);
        assert_eq!(
            abort.cell_abort.recent_keys,
            vec!["codecell:lin_resume:step:0"]
        );
        let summary_str = abort
            .cell_abort
            .blocked_call
            .args_summary
            .as_deref()
            .unwrap();
        assert!(!summary_str.contains("SECRET_KEY_VALUE"));
        assert!(summary_str.contains("[REDACTED]"));
        let abort_wire: Value = serde_json::from_str(
            &std::fs::read_to_string(format!("{}.abort", path1.display())).unwrap(),
        )
        .unwrap();
        assert_eq!(abort_wire["t"], "abort");
        assert_eq!(abort_wire["reason"], "needs_human");

        // Now resume with same lineage_id: Step 0 replays from journal (port NOT called again),
        // and a mutated Step 0 in a separate run returns `idempotency_conflict`.
        let port2 = Arc::new(MockGoatPort::new());
        let ctx2 = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_resume".to_owned(),
            port: port2.clone(),
            journal: journal.clone(),
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
        let calls2 = format!(
            "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"thread.list\",\"args\":[{{\"limit\":5}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"goat.call\",\"path\":\"provider.update\",\"args\":[{{\"enabled\":true}}]}}'\nread reply\n{record}"
        );
        let path2 = protocol_child(dir.path(), &calls2);
        let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
        let out2 = child2
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx2),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out2.frame["status"], "completed");
        let calls_made = port2.calls.lock().unwrap();
        assert_eq!(
            calls_made.len(),
            1,
            "step 0 must replay without calling port"
        );
        assert_eq!(calls_made[0].0, "provider.update");
        assert_eq!(
            calls_made[0].2.as_deref(),
            Some("codecell:lin_resume:step:1")
        );
    }

    struct BlockingWritePort {
        started: Arc<tokio::sync::Notify>,
        calls: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl super::super::goat_port::GoatCallPort for BlockingWritePort {
        fn is_read_only(&self, _path: &str) -> Option<bool> {
            Some(false)
        }
        async fn call(
            &self,
            path: &str,
            _args: Value,
            _idempotency_key: Option<String>,
            _meta: super::super::goat_port::CodeCellCallMeta,
        ) -> super::super::goat_port::GoatCallOutcome {
            self.calls.lock().unwrap().push(path.to_owned());
            self.started.notify_one();
            std::future::pending::<()>().await;
            unreachable!()
        }
        fn redact_text(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    /// R2-P1-A (case 1): an unkeyed write (`user.send`) still running when the child sends its
    /// `result` frame (e.g. cell deadline or unawaited write) MUST be persisted as
    /// `unknown_outcome`, so resuming with that `lineageId` returns `UnknownOutcome` and invokes
    /// the write tool ZERO times.
    #[tokio::test]
    async fn p1_a_unkeyed_write_interrupted_by_child_result_never_runs_twice_on_resume() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Arc::new(super::super::journal::CellJournalStore::new());
        journal.create_lineage("thread", "lin_p1a_result");

        let started = Arc::new(tokio::sync::Notify::new());
        let port1 = Arc::new(BlockingWritePort {
            started: started.clone(),
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let gate_file = dir.path().join("release_result");
        // Child emits unkeyed write call `user.send`, then waits for host to confirm the write
        // started (`gate_file`) before returning `result` (status: deadline) without waiting.
        let calls1 = format!(
            "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"user.send\",\"args\":[{{\"text\":\"hi\"}}]}}'\n\
             while [ ! -f \"{}\" ]; do :; done\n\
             echo '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"deadline\"}}'\n",
            gate_file.display()
        );
        let path1 = protocol_child(dir.path(), &calls1);
        let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
        let gate_file_clone = gate_file.clone();
        let release_task = tokio::spawn(async move {
            started.notified().await;
            std::fs::write(&gate_file_clone, b"go").unwrap();
        });
        let ctx1 = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_p1a_result".to_owned(),
            port: port1.clone(),
            journal: journal.clone(),
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let landed = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
        let out1 = child1
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx1),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                landed.clone(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        release_task.await.unwrap();
        assert_eq!(out1.frame["status"], "deadline");
        assert!(landed.lock().unwrap().contains(&1));
        assert_eq!(port1.calls.lock().unwrap().len(), 1);

        // Resume with the same `lineageId`: MUST fail closed with `UnknownOutcome` and NEVER call
        // `user.send` again.
        let port2 = Arc::new(BlockingWritePort {
            started: Arc::new(tokio::sync::Notify::new()),
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let calls2 = "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"user.send\",\"args\":[{\"text\":\"hi\"}]}'\nread reply\n";
        let path2 = protocol_child(dir.path(), calls2);
        let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
        let ctx2 = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_p1a_result".to_owned(),
            port: port2.clone(),
            journal: journal.clone(),
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let out2 = child2
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx2),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            out2.unknown_outcome,
            Some((0, "user.send".to_owned())),
            "resuming interrupted write must fail closed with UnknownOutcome"
        );
        assert!(
            port2.calls.lock().unwrap().is_empty(),
            "user.send must NEVER run a second time on resume"
        );
    }

    /// R2-P1-A (case 2): an unkeyed write still running when the cell future is dropped (e.g.
    /// backstop timeout or stop cancellation) MUST be persisted as `unknown_outcome` by
    /// `InFlightWrite::drop`, so resuming with that `lineageId` returns `UnknownOutcome` and calls
    /// the write tool ZERO times.
    #[tokio::test]
    async fn p1_a_unkeyed_write_interrupted_by_cancel_drop_never_runs_twice_on_resume() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Arc::new(super::super::journal::CellJournalStore::new());
        journal.create_lineage("thread", "lin_p1a_cancel");

        let started = Arc::new(tokio::sync::Notify::new());
        let port1 = Arc::new(BlockingWritePort {
            started: started.clone(),
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let calls1 = "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"user.send\",\"args\":[{\"text\":\"stop-me\"}]}'\nread reply\n";
        let path1 = protocol_child(dir.path(), calls1);
        let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
        let ctx1 = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_p1a_cancel".to_owned(),
            port: port1.clone(),
            journal: journal.clone(),
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let landed = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
        let run_fut = child1.run_with_engine(
            CellRequest {
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx1),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            landed.clone(),
            Default::default(),
            Default::default(),
        );
        // Cancel (drop) the running cell the instant the write is proved in-flight.
        tokio::select! {
            _ = run_fut => panic!("run_fut should not complete while write is blocked"),
            _ = started.notified() => {}
        }
        assert!(landed.lock().unwrap().contains(&1));
        assert_eq!(port1.calls.lock().unwrap().len(), 1);
        assert_eq!(
            journal.replay_or_admit(
                "thread",
                "lin_p1a_cancel",
                0,
                "user.send",
                &json!({"text": "stop-me"}),
            ),
            super::super::journal::ReplayDecision::UnknownOutcome {
                step_index: 0,
                path: "user.send".to_owned(),
            },
            "dropping cell with in-flight write must durably record unknown_outcome"
        );
    }

    struct EffectStartedErrorPort {
        calls: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl super::super::goat_port::GoatCallPort for EffectStartedErrorPort {
        fn is_read_only(&self, _path: &str) -> Option<bool> {
            Some(false)
        }
        async fn call(
            &self,
            path: &str,
            _args: Value,
            _idempotency_key: Option<String>,
            _meta: super::super::goat_port::CodeCellCallMeta,
        ) -> super::super::goat_port::GoatCallOutcome {
            self.calls.lock().unwrap().push(path.to_owned());
            super::super::goat_port::GoatCallOutcome::Error {
                code: "unknown_outcome".to_owned(),
                reason: "transport_cut".to_owned(),
                message: "connection dropped after send".to_owned(),
                retryable: false,
                effect_started: true,
            }
        }
        fn redact_text(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    /// R2-P1-A (case 3): a write returning `Error { effect_started: true }` MUST be persisted as
    /// `unknown_outcome` even if the script catches the error and finishes (or hits `NeedsHuman`
    /// later), so resuming with that `lineageId` returns `UnknownOutcome` and calls the tool ZERO
    /// times.
    #[tokio::test]
    async fn p1_a_write_effect_started_error_caught_by_script_never_runs_twice_on_resume() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Arc::new(super::super::journal::CellJournalStore::new());
        journal.create_lineage("thread", "lin_p1a_err");

        let port1 = Arc::new(EffectStartedErrorPort {
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let calls1 = "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"user.send\",\"args\":[{\"text\":\"maybe\"}]}'\nread reply\n";
        let path1 = protocol_child(dir.path(), calls1);
        let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
        let ctx1 = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_p1a_err".to_owned(),
            port: port1.clone(),
            journal: journal.clone(),
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let out1 = child1
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx1),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out1.frame["status"], "completed");
        assert_eq!(port1.calls.lock().unwrap().len(), 1);

        // Resume with same `lineageId`: MUST fail closed with `UnknownOutcome` and ZERO port calls.
        let port2 = Arc::new(EffectStartedErrorPort {
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let path2 = protocol_child(dir.path(), calls1);
        let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
        let ctx2 = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_p1a_err".to_owned(),
            port: port2.clone(),
            journal: journal.clone(),
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let out2 = child2
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx2),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out2.unknown_outcome, Some((0, "user.send".to_owned())));
        assert!(
            port2.calls.lock().unwrap().is_empty(),
            "user.send must NEVER run a second time after effect_started error"
        );
    }

    #[tokio::test]
    async fn host_rejects_malformed_cursor_calls_and_theme_motion_overrides_from_raw_child() {
        let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
        let calls: String = [
            // 1. Non-boolean enabled
            call_line(1, "cursor_set_enabled", "{\"enabled\":\"true\"}", None),
            // 2. Attempt to pass theme/motion override alongside enabled
            call_line(
                2,
                "cursor_set_enabled",
                "{\"enabled\":true,\"theme\":\"custom\"}",
                None,
            ),
            // 3. targetRef attached to cursor_state
            call_line(
                3,
                "cursor_state",
                "{}",
                Some("{\"kind\":\"app\",\"id\":\"t1\"}"),
            ),
            // 4. Unexpected argument on cursor_state
            call_line(4, "cursor_state", "{\"motion\":\"fast\"}", None),
            // 5. Valid cursor_set_enabled(true) while host ceiling is false
            call_line(5, "cursor_set_enabled", "{\"enabled\":true}", None),
        ]
        .into_iter()
        .map(|line| line + record)
        .collect();

        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        app.set_host_cursor_allowed(false);
        let phases = crate::cursor::ScreenCursorPhases::new(|_| {});
        let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
        let path = protocol_child(dir.path(), &calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let result = child
            .run_with_engine(
                cell_request(),
                "thread",
                Some(app),
                None,
                Some(phases),
                Default::default(),
                landed.clone(),
                Default::default(),
                Default::default(),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 5);
        for reply in &replies[0..4] {
            assert_eq!(reply["error"]["code"], "invalid_argument", "{reply}");
            assert_eq!(reply["error"]["effectStarted"], false, "{reply}");
        }
        assert_eq!(
            replies[4]["result"]["v"],
            json!({"enabled": false, "visible": false}),
            "{}",
            replies[4]
        );
        assert!(landed.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn code_cell_in_plan_mode_refuses_screen_tab_cursor_and_app_calls_with_plan_mode_read_only()
     {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct PlanReadOnlyPort {
            reads: AtomicUsize,
        }
        #[async_trait::async_trait]
        impl super::super::goat_port::GoatCallPort for PlanReadOnlyPort {
            fn is_read_only(&self, path: &str) -> Option<bool> {
                Some(path == "thread.list")
            }
            async fn call(
                &self,
                path: &str,
                _args: Value,
                _idempotency_key: Option<String>,
                _meta: super::super::goat_port::CodeCellCallMeta,
            ) -> super::super::goat_port::GoatCallOutcome {
                self.reads.fetch_add(1, Ordering::AcqRel);
                super::super::goat_port::GoatCallOutcome::Ok {
                    value: json!({ "path": path, "ok": true }),
                }
            }
            fn redact_text(&self, text: &str) -> String {
                text.to_owned()
            }
            async fn is_plan_mode(&self) -> bool {
                true
            }
        }

        struct SpyTabPort {
            sends: AtomicUsize,
        }
        #[async_trait::async_trait]
        impl super::super::relay::TabPort for SpyTabPort {
            fn thread_key(
                &self,
                thread: &goat2_contracts::ThreadId,
            ) -> Option<goat2_contracts::screen_relay::ScreenRelayThreadKey> {
                goat2_contracts::screen_relay::ScreenRelayThreadKey::new(format!(
                    "env:{}",
                    thread.as_str()
                ))
            }
            async fn send(
                &self,
                _thread: &goat2_contracts::ThreadId,
                _request: goat2_contracts::screen_relay::ScreenTabRequest,
                _deadline: tokio::time::Instant,
            ) -> super::super::relay::TabSend {
                self.sends.fetch_add(1, Ordering::AcqRel);
                panic!("Plan mode must never dispatch tab requests to TabPort");
            }
        }

        let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
        let calls: String = [
            // 1. Browser open_tab from goat_run in Plan mode -> must be refused
            call_line(1, "open_tab", "{\"url\":\"https://example.com\"}", None),
            // 2. Tab click on a tab target -> must be refused
            call_line(
                2,
                "click",
                "{\"ref\":1}",
                Some("{\"kind\":\"tab\",\"id\":\"tab-1\"}"),
            ),
            // 3. Tab type_text -> must be refused
            call_line(
                3,
                "type_text",
                "{\"text\":\"secret\"}",
                Some("{\"kind\":\"tab\",\"id\":\"tab-1\"}"),
            ),
            // 4. Tab evaluate -> must be refused
            call_line(
                4,
                "tab_evaluate",
                "{\"expression\":\"document.cookie\"}",
                Some("{\"kind\":\"tab\",\"id\":\"tab-1\"}"),
            ),
            // 5. Tab upload -> must be refused
            call_line(
                5,
                "tab_upload",
                "{\"ref\":1,\"paths\":[\"/etc/passwd\"]}",
                Some("{\"kind\":\"tab\",\"id\":\"tab-1\"}"),
            ),
            // 6. Cursor toggle -> must be refused
            call_line(6, "cursor_set_enabled", "{\"enabled\":true}", None),
            // 7. Desktop app click -> must be refused
            call_line(
                7,
                "click",
                "{\"ref\":1}",
                Some("{\"kind\":\"app\",\"id\":\"app-1\"}"),
            ),
            // 8. Read-only goat.call inside the same Plan code cell -> stays allowed
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":8,\"method\":\"goat.call\",\"path\":\"thread.list\",\"args\":[{}]}'\nread reply\n"
                .to_owned(),
        ]
        .into_iter()
        .map(|line| line + record)
        .collect();

        let dir = tempfile::tempdir().unwrap();
        let port = std::sync::Arc::new(PlanReadOnlyPort {
            reads: AtomicUsize::new(0),
        });
        let spy_tabs = std::sync::Arc::new(SpyTabPort {
            sends: AtomicUsize::new(0),
        });
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        let journal = std::sync::Arc::new(super::super::journal::CellJournalStore::new());
        journal.create_lineage("plan-thread", "lineage-plan-1");
        let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
        let path = protocol_child(dir.path(), &calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let result = child
            .run_with_engine(
                CellRequest {
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                        lineage_id: "lineage-plan-1".to_owned(),
                        port: port.clone(),
                        journal,
                        turn_task_count: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
                    }),
                    ..cell_request()
                },
                "plan-thread",
                Some(app),
                Some(spy_tabs.clone()),
                None,
                Default::default(),
                landed.clone(),
                Default::default(),
                Default::default(),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 8, "expected 8 replies, got {replies:?}");
        for reply in &replies[0..7] {
            assert_eq!(reply["error"]["code"], "plan_mode_read_only", "{reply}");
            assert_eq!(reply["error"]["effectStarted"], false, "{reply}");
            assert_eq!(reply["error"]["nothingSent"], true, "{reply}");
        }
        assert_eq!(
            replies[7]["result"]["v"],
            json!({"path": "thread.list", "ok": true}),
            "read-only goat_call must still succeed in Plan code cell: {}",
            replies[7]
        );
        assert_eq!(spy_tabs.sends.load(Ordering::Acquire), 0);
        assert_eq!(port.reads.load(Ordering::Acquire), 1);
        assert!(landed.lock().unwrap().is_empty());
    }

    struct CustomPayloadGoatPort {
        read_payload: Value,
        write_payload: Value,
        calls: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl super::super::goat_port::GoatCallPort for CustomPayloadGoatPort {
        fn is_read_only(&self, path: &str) -> Option<bool> {
            match path {
                "workspace.read" | "thread.list" => Some(true),
                "thread.send" => Some(false),
                _ => None,
            }
        }

        async fn call(
            &self,
            path: &str,
            _args: Value,
            _idempotency_key: Option<String>,
            _meta: super::super::goat_port::CodeCellCallMeta,
        ) -> super::super::goat_port::GoatCallOutcome {
            self.calls.lock().unwrap().push(path.to_owned());
            if self.is_read_only(path) == Some(true) {
                super::super::goat_port::GoatCallOutcome::Ok {
                    value: self.read_payload.clone(),
                }
            } else {
                super::super::goat_port::GoatCallOutcome::Ok {
                    value: self.write_payload.clone(),
                }
            }
        }

        fn redact_text(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    #[tokio::test]
    async fn code_mode_allows_large_read_reply_up_to_512kib_without_truncation() {
        let large_payload = json!({
            "path": "big.txt",
            "content": "a".repeat(200 * 1024),
        });
        let port = Arc::new(CustomPayloadGoatPort {
            read_payload: large_payload.clone(),
            write_payload: json!({}),
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let journal = Arc::new(super::super::journal::CellJournalStore::new());
        let ctx = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_large_read_ok".to_owned(),
            port: port.clone(),
            journal,
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let calls = concat!(
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"workspace.read\",\"args\":[{\"path\":\"big.txt\"}]}'\n",
            "IFS= read -r reply\n",
            "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n",
        );
        let dir = tempfile::tempdir().unwrap();
        let path = protocol_child(dir.path(), calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let out = child
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out.frame["status"], "completed");
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 1);
        assert!(replies[0].get("error").is_none(), "{}", replies[0]);
        assert_eq!(replies[0]["result"]["v"], large_payload);
    }

    #[tokio::test]
    async fn code_mode_truncates_oversized_read_reply_into_structured_envelope_and_replays_deterministically()
     {
        // >512 KiB payload with multi-byte UTF-8 ("é🚀" = 6 bytes * 100_000 = 600_000 bytes)
        // plus paging metadata.
        let huge_read = json!({
            "content": "é🚀".repeat(100_000),
            "nextCursor": "cur_page_2",
            "total": 999,
            "hasMore": true,
        });
        let raw_len = serde_json::to_string(&huge_read).unwrap().len();
        assert!(raw_len > goat2_contracts::CODE_RETURN_BYTES as usize);

        let dir = tempfile::tempdir().unwrap();
        let journal = Arc::new(super::super::journal::CellJournalStore::new());
        let port1 = Arc::new(CustomPayloadGoatPort {
            read_payload: huge_read.clone(),
            write_payload: json!({}),
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let calls = concat!(
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"thread.list\",\"args\":[{\"limit\":100}]}'\n",
            "IFS= read -r reply\n",
            "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n",
        );

        let path1 = protocol_child(dir.path(), calls);
        let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
        let out1 = child1
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                        lineage_id: "lin_trunc_read".to_owned(),
                        port: port1.clone(),
                        journal: journal.clone(),
                        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                    }),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out1.frame["status"], "completed");
        let replies1: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path1.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies1.len(), 1);
        let v1 = &replies1[0]["result"]["v"];
        assert_eq!(v1["truncated"], true, "{v1}");
        assert_eq!(v1["originalBytes"], json!(raw_len));
        assert_eq!(v1["maxBytes"], json!(goat2_contracts::CODE_RETURN_BYTES));
        assert!(
            v1["preview"].as_str().is_some_and(|p| !p.is_empty()),
            "{v1}"
        );
        assert!(
            v1["hint"]
                .as_str()
                .is_some_and(|h| h.contains("returnBytes")),
            "{v1}"
        );
        assert_eq!(v1["nextCursor"], "cur_page_2");
        assert_eq!(v1["paging"]["nextCursor"], "cur_page_2");
        assert_eq!(v1["paging"]["total"], 999);
        assert_eq!(v1["paging"]["hasMore"], true);
        assert!(
            serde_json::to_vec(&replies1[0]["result"]).unwrap().len()
                <= goat2_contracts::CODE_RETURN_BYTES as usize
        );

        // Journal replay produces the exact same bounded envelope without calling the port again.
        let port2 = Arc::new(CustomPayloadGoatPort {
            read_payload: json!({"shouldNotRun": true}),
            write_payload: json!({}),
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let dir2 = tempfile::tempdir().unwrap();
        let path2 = protocol_child(dir2.path(), calls);
        let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
        let out2 = child2
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                        lineage_id: "lin_trunc_read".to_owned(),
                        port: port2.clone(),
                        journal: journal.clone(),
                        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                    }),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out2.frame["status"], "completed");
        assert!(
            port2.calls.lock().unwrap().is_empty(),
            "replay must not re-invoke port"
        );
        let replies2: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path2.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies2[0]["result"]["v"], *v1);

        // Lowered `returnBytes` (2048) clamps the truncated envelope strictly inside 2048 bytes.
        let dir3 = tempfile::tempdir().unwrap();
        let path3 = protocol_child(dir3.path(), calls);
        let mut child3 = ScreenChild::spawn(&path3).await.unwrap();
        let port3 = Arc::new(CustomPayloadGoatPort {
            read_payload: json!({
                "content": "é🚀".repeat(2_000),
                "nextCursor": "cur_small",
                "total": 42,
            }),
            write_payload: json!({}),
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let out3 = child3
            .run_with_engine(
                CellRequest {
                    limits: json!({"returnBytes": 2048}),
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                        lineage_id: "lin_trunc_read_2048".to_owned(),
                        port: port3,
                        journal: journal.clone(),
                        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                    }),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out3.frame["status"], "completed");
        let replies3: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path3.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let v3 = &replies3[0]["result"]["v"];
        assert_eq!(v3["truncated"], true, "{v3}");
        assert_eq!(v3["maxBytes"], 2048);
        assert_eq!(v3["nextCursor"], "cur_small");
        assert_eq!(v3["paging"]["total"], 42);
        assert!(
            serde_json::to_vec(&replies3[0]["result"]).unwrap().len() <= 2048,
            "result exceeded lowered returnBytes=2048"
        );
    }

    #[tokio::test]
    async fn code_mode_oversized_write_reply_fails_closed_with_structured_detail_and_effect_started()
     {
        let huge_write = json!({
            "output": "w".repeat(600 * 1024),
        });
        let raw_len = serde_json::to_string(&huge_write).unwrap().len();
        assert!(raw_len > goat2_contracts::CODE_RETURN_BYTES as usize);

        let dir = tempfile::tempdir().unwrap();
        let journal = Arc::new(super::super::journal::CellJournalStore::new());
        let port1 = Arc::new(CustomPayloadGoatPort {
            read_payload: json!({}),
            write_payload: huge_write,
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let landed = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
        let calls = concat!(
            "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"thread.send\",\"args\":[{\"message\":\"hi\"}]}'\n",
            "IFS= read -r reply\n",
            "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n",
        );
        let path1 = protocol_child(dir.path(), calls);
        let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
        let out1 = child1
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                        lineage_id: "lin_oversized_write".to_owned(),
                        port: port1.clone(),
                        journal: journal.clone(),
                        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                    }),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                landed.clone(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out1.frame["status"], "completed");
        assert!(landed.lock().unwrap().contains(&1));
        assert_eq!(port1.calls.lock().unwrap().len(), 1);

        let replies1: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path1.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies1.len(), 1);
        assert!(replies1[0].get("result").is_none(), "{}", replies1[0]);
        let err = &replies1[0]["error"];
        assert_eq!(err["code"], "reply_too_large", "{err}");
        assert_eq!(err["effectStarted"], true);
        assert_eq!(err["safety"]["possibleCommit"], true);
        assert_eq!(err["detail"]["originalBytes"], json!(raw_len));
        assert_eq!(
            err["detail"]["maxBytes"],
            json!(goat2_contracts::CODE_RETURN_BYTES)
        );
        assert!(
            err["detail"]["hint"]
                .as_str()
                .is_some_and(|h| h.contains("returnBytes")),
            "{err}"
        );
        assert_eq!(err["limit"]["originalBytes"], json!(raw_len));
        assert_eq!(
            err["limit"]["maxBytes"],
            json!(goat2_contracts::CODE_RETURN_BYTES)
        );

        // Resuming the same lineage replays the error without re-executing the write.
        let port2 = Arc::new(CustomPayloadGoatPort {
            read_payload: json!({}),
            write_payload: json!({"shouldNotRun": true}),
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let dir2 = tempfile::tempdir().unwrap();
        let path2 = protocol_child(dir2.path(), calls);
        let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
        let out2 = child2
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                        lineage_id: "lin_oversized_write".to_owned(),
                        port: port2.clone(),
                        journal,
                        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                    }),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out2.frame["status"], "completed");
        assert!(
            port2.calls.lock().unwrap().is_empty(),
            "oversized write must be journaled and never re-executed on resume"
        );
        let replies2: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path2.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies2[0]["error"], *err);
    }

    #[tokio::test]
    async fn code_mode_parallel_supports_32_concurrent_reads() {
        let mut port_raw = MockGoatPort::new();
        // Barrier of 32 proves all 32 parallel reads are admitted simultaneously by `read_sem`.
        port_raw.read_barrier = Some(Arc::new(tokio::sync::Barrier::new(32)));
        let port = Arc::new(port_raw);
        let journal = Arc::new(super::super::journal::CellJournalStore::new());
        let ctx = super::super::goat_port::CodeCellRunContext {
            lineage_id: "lin_par_32".to_owned(),
            port: port.clone(),
            journal,
            turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };

        // Split 32 reads across two read-only tools (16 each) to stay within per-tool cap (16).
        let mut calls = String::new();
        for id in 1..=32u64 {
            let tool = if id <= 16 {
                "workspace.read"
            } else {
                "thread.read"
            };
            calls.push_str(&format!(
                "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":{id},\"method\":\"goat.call\",\"path\":\"{tool}\",\"args\":[{{\"id\":{id}}}],\"parallel\":true}}'\n"
            ));
        }
        for _ in 1..=32 {
            calls.push_str("IFS= read -r reply\nprintf '%s\\n' \"$reply\" >> \"$0.replies\"\n");
        }

        let dir = tempfile::tempdir().unwrap();
        let path = protocol_child(dir.path(), &calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let out = child
            .run_with_engine(
                CellRequest {
                    wall_ms: 10_000,
                    mode: super::super::goat_port::CellMode::Code,
                    code_ctx: Some(ctx),
                    ..cell_request()
                },
                "thread",
                None,
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(out.frame["status"], "completed");
        assert!(out.needs_human.is_none());
        assert_eq!(port.calls.lock().unwrap().len(), 32);
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 32);
        for reply in &replies {
            assert_eq!(reply["result"]["v"]["ok"], true, "{reply}");
        }
    }
}

/// The cell's priority is lowered from the host after the spawn on every Unix (the Linux-only
/// module above also checks it with the real cell): a protocol-speaking fake runs 10 below the
/// spawning thread, in its own process group. std starts the real cell without forking.
#[cfg(all(test, unix))]
mod spawn_priority_tests {
    use super::ScreenChild;

    #[tokio::test]
    async fn a_cell_runs_ten_below_the_spawning_thread_in_its_own_group() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("protocol-child");
        let body = "#!/bin/sh\necho '{\"t\":\"hello\",\"version\":1}'\nread boot\necho '{\"t\":\"ready\",\"version\":1}'\nread end\n";
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let pid = child.child.id().unwrap() as libc::pid_t;
        // SAFETY: querying the live child and this thread does not change process state.
        let (group, priority, host) = unsafe {
            (
                libc::getpgid(pid),
                libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t),
                libc::getpriority(libc::PRIO_PROCESS, 0),
            )
        };
        child.kill().await;
        assert_eq!(group, pid);
        assert_eq!(priority, (host + 10).min(19));
    }

    thread_local! {
        static FORKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    extern "C" fn count_fork() {
        FORKS.with(|forks| forks.set(forks.get() + 1));
    }

    /// How many times this thread has called `fork` since the counter was installed.
    /// `pthread_atfork`'s prepare handler runs in the thread that forks, before the fork;
    /// `posix_spawn` runs no handler (macOS: one syscall; glibc: a `CLONE_VFORK` clone that
    /// skips them).
    fn forks_on_this_thread() -> u64 {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            let prepare: unsafe extern "C" fn() = count_fork;
            // SAFETY: the handler only bumps a const-initialized thread local without a destructor.
            assert_eq!(
                unsafe { libc::pthread_atfork(Some(prepare), None, None) },
                0
            );
        });
        FORKS.with(std::cell::Cell::get)
    }

    /// std starts the real cell with `posix_spawn`. A `pre_exec` hook, and other `Command`
    /// options such as `uid`, `gid` or `groups`, make std fork and exec instead, and on macOS
    /// a fork can abort the child in `_notify_fork_child` (docs/backlog/P1.md). On Linux the
    /// cell also gets piped stdin/stdout, /dev/null stderr and none of the host's close-on-exec
    /// files.
    #[tokio::test]
    async fn the_real_cell_starts_without_fork() {
        let helper = crate::screen::test_support::ensure_helper();
        // Opened close-on-exec by std, before the spawn: the child must not hold it.
        #[cfg(target_os = "linux")]
        let held = tempfile::NamedTempFile::new().unwrap();
        let forks_before = forks_on_this_thread();
        let mut child = ScreenChild::spawn(&helper).await.unwrap();
        let forks = forks_on_this_thread() - forks_before;
        #[cfg(target_os = "linux")]
        let (stdio, open) = {
            let pid = child.child.id().unwrap();
            let target = |entry: std::path::PathBuf| {
                std::fs::read_link(entry).map_or_else(
                    |error| format!("unreadable: {error}"),
                    |path| path.to_string_lossy().into_owned(),
                )
            };
            let fds = std::path::PathBuf::from(format!("/proc/{pid}/fd"));
            let stdio = ["0", "1", "2"].map(|fd| target(fds.join(fd)));
            let open: Vec<String> = std::fs::read_dir(&fds)
                .unwrap()
                .map(|entry| target(entry.unwrap().path()))
                .collect();
            (stdio, open)
        };
        child.kill().await;
        assert_eq!(forks, 0, "std forked to start the screen cell");
        #[cfg(target_os = "linux")]
        {
            assert!(stdio[0].starts_with("pipe:"), "stdin: {}", stdio[0]);
            assert!(stdio[1].starts_with("pipe:"), "stdout: {}", stdio[1]);
            assert_eq!(stdio[2], "/dev/null", "stderr");
            let held = held.path().to_string_lossy().into_owned();
            assert!(!open.contains(&held), "the child inherited a host file");
        }
    }
}

#[cfg(all(test, unix))]
mod site_note_delivery_tests {
    use super::*;

    #[tokio::test]
    async fn site_note_delivery_rolls_back_when_send_frame_fails() {
        use crate::screen::relay::{
            TabPort as _, TabRelay,
            fake::{FakeDesktop, tab},
        };
        use crate::screen::site_notes::SiteNotesStore;
        use goat2_contracts::screen_relay::{ScreenRelayValue, ScreenTabOutcome, ScreenTabRequest};
        use std::os::unix::fs::PermissionsExt as _;

        static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
        let request = CellRequest {
            brain_deadline: None,
            run_id: "run",
            turn_id: "turn",
            cell_id: "cell",
            code: "",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: super::super::goat_port::CellMode::Screen,
            code_ctx: None,
            binding_hints: &HINTS,
            upload_roots: &[],
        };

        let relay = Arc::new(TabRelay::with_credential(
            crate::screen::relay::new_credential(),
        ));
        relay.set_environment("env".into());
        let thread = "thread";
        let thread_key = relay
            .thread_key(&goat2_contracts::ThreadId::new(thread))
            .unwrap();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab(thread_key.as_str(), "tab-rollback", 1)),
                value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
                truncated: false,
                receipt: None,
            }),
            _ => None,
        });

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("protocol-child");
        let source = dir.path().join("protocol-child.src");
        // Close child stdin before emitting the call frame so send_frame fails deterministically.
        let script = "#!/bin/sh\necho '{\"t\":\"hello\",\"version\":1}'\nread boot\necho '{\"t\":\"ready\",\"version\":1}'\nread cell\nexec <&-\necho '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"open_tab\",\"args\":[{\"url\":\"https://github.com/org/repo\"}]}'\n";
        std::fs::write(&source, script).unwrap();
        assert!(
            std::process::Command::new("cp")
                .arg(&source)
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

        let store = Arc::new(SiteNotesStore::new());
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        child.set_site_notes(Some(store.clone()));

        let err = child
            .run_with_engine(
                request,
                thread,
                None,
                Some(relay.clone()),
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await;
        assert!(err.is_err(), "closed stdin must fail send_frame: {err:?}");
        assert!(
            store
                .reserve_delivery(thread, "https://github.com/org/repo")
                .is_some(),
            "failed reply write must release the site note delivery reservation"
        );
    }

    #[tokio::test]
    async fn site_note_write_preserves_landed_when_send_frame_fails() {
        use crate::screen::relay::fake::tab;
        use crate::screen::site_notes::SiteNotesStore;
        use std::collections::BTreeSet;
        use std::os::unix::fs::PermissionsExt as _;

        static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
        let request = CellRequest {
            brain_deadline: None,
            run_id: "run",
            turn_id: "turn",
            cell_id: "cell",
            code: "",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: super::super::goat_port::CellMode::Screen,
            code_ctx: None,
            binding_hints: &HINTS,
            upload_roots: &[],
        };

        let thread = "thread";
        let store = Arc::new(SiteNotesStore::new());
        store.record_visit(thread, "https://github.com/org/repo");
        let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
        let target_ref = super::super::tabs::seed_tab_for_child_test(
            &bindings,
            thread,
            "run",
            "turn",
            "target-write",
            tab("env:thread", "tab-write", 1),
            Some("https://github.com/org/repo"),
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("protocol-child");
        let source = dir.path().join("protocol-child.src");
        let call_frame = json!({
            "t": "call",
            "runId": "run",
            "turnId": "turn",
            "cellId": "cell",
            "callId": 1,
            "method": "write_site_note",
            "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "text": "committed before pipe break"}]
        });
        let script = format!(
            "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nexec <&-\nprintf '%s\\n' '{}'\n",
            serde_json::to_string(&call_frame).unwrap()
        );
        std::fs::write(&source, script).unwrap();
        assert!(
            std::process::Command::new("cp")
                .arg(&source)
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

        let landed = Arc::new(std::sync::Mutex::new(BTreeSet::new()));
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        child.set_site_notes(Some(store.clone()));

        let err = child
            .run_with_engine(
                request,
                thread,
                None,
                None,
                None,
                bindings,
                landed.clone(),
                Default::default(),
                Default::default(),
            )
            .await;
        assert!(err.is_err(), "closed stdin must fail send_frame: {err:?}");
        assert!(
            landed.lock().unwrap().contains(&1),
            "committed write_site_note must remain in landed set after reply write failure"
        );
        assert_eq!(
            store.read_note("https://github.com").unwrap().unwrap().text,
            "committed before pipe break"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_wait_for_read_never_reports_possible_commit() {
        use std::collections::BTreeSet;
        use std::os::unix::fs::PermissionsExt as _;

        struct BlockingWaitForEngine {
            started: Arc<tokio::sync::Notify>,
        }

        #[async_trait::async_trait]
        impl super::super::app_port::AppEngine for BlockingWaitForEngine {
            async fn readiness(
                &self,
                _thread: &goat2_contracts::ThreadId,
            ) -> super::super::app_port::AppReadiness {
                super::super::app_port::AppReadiness::Ready
            }

            async fn call(
                &self,
                _ctx: super::super::app_port::AppCallCtx,
                method: super::super::app_port::AppMethod,
                _args: Value,
            ) -> Result<super::super::app_port::AppReply, super::super::app_port::AppError>
            {
                assert_eq!(method, super::super::app_port::AppMethod::WaitFor);
                self.started.notify_one();
                std::future::pending().await
            }
        }

        static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
        let request = CellRequest {
            brain_deadline: None,
            run_id: "run",
            turn_id: "turn",
            cell_id: "cell",
            code: "",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: super::super::goat_port::CellMode::Screen,
            code_ctx: None,
            binding_hints: &HINTS,
            upload_roots: &[],
        };

        let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
        let target_ref = json!({
            "kind": "app",
            "environmentId": "thread",
            "runId": "run",
            "turnId": "turn",
            "id": "win:7",
            "generation": 1,
        });
        {
            let mut table = bindings.lock().unwrap();
            table.turn = "turn".to_owned();
            table.refs.insert(
                "win:7".to_owned(),
                StoredRef {
                    minted: target_ref.clone(),
                    highest_generation: 1,
                    binding: super::super::app_port::AppBinding {
                        pid: 42,
                        window_id: 7,
                    },
                },
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("waitfor-cancel-child");
        let source = dir.path().join("waitfor-cancel-child.src");
        let call_frame = json!({
            "t": "call",
            "runId": "run",
            "turnId": "turn",
            "cellId": "cell",
            "callId": 1,
            "method": "wait_for",
            "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "timeoutMs": 10000}]
        });
        let script = format!(
            "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nprintf '%s\\n' '{}'\nsleep 30\n",
            serde_json::to_string(&call_frame).unwrap()
        );
        std::fs::write(&source, script).unwrap();
        assert!(
            std::process::Command::new("cp")
                .arg(&source)
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

        let started = Arc::new(tokio::sync::Notify::new());
        let engine: Arc<dyn super::super::app_port::AppEngine> = Arc::new(BlockingWaitForEngine {
            started: started.clone(),
        });
        let landed = Arc::new(std::sync::Mutex::new(BTreeSet::new()));
        let mut child = ScreenChild::spawn(&path).await.unwrap();

        let landed_ref = landed.clone();
        let started_wait = started.notified();
        let mut run_fut = Box::pin(child.run_with_engine(
            request,
            "thread",
            Some(engine),
            None,
            None,
            bindings,
            landed_ref,
            Default::default(),
            Default::default(),
        ));
        tokio::select! {
            res = &mut run_fut => panic!("blocking wait_for finished unexpectedly: {res:?}"),
            _ = started_wait => {}
        }
        // Cancel the cell mid-WaitFor read.
        drop(run_fut);

        assert!(
            landed.lock().unwrap().is_empty(),
            "cancelled read-only WaitFor must never be recorded in landed / possibleCommit"
        );
    }

    #[test]
    fn format_app_reply_hoists_verdicts_promotes_partial_and_passes_through_tier2_refusals() {
        use super::super::app_port::{AppMethod, AppReply, Effect};

        // 1. Confirmed input hoists c/w/e and unwraps pure v.
        let mut confirmed = AppReply {
            value: json!({
                "category": "confirmed",
                "result": {"typed": 19},
                "warnings": ["focus restored to the prior app (pid 10)"],
                "evidence": ["driver:effect=confirmed"],
            }),
            effect: Effect::Started,
            image: None,
        };
        let out = super::format_app_reply_response(AppMethod::TypeText, &mut confirmed);
        assert!(!out.halts_batch && !out.halts_cell);
        assert_eq!(out.response["result"]["c"], "confirmed");
        assert_eq!(out.response["result"]["v"], json!({"typed": 19}));
        assert_eq!(
            out.response["result"]["w"],
            json!(["focus restored to the prior app (pid 10)"])
        );
        assert_eq!(
            out.response["result"]["e"],
            json!(["driver:effect=confirmed"])
        );

        // 2. Partial (not_editable SentAx) promotes to unknown_outcome + halts cell/batch.
        let mut partial = AppReply {
            value: json!({
                "category": "partial",
                "result": {"code": "not_editable", "keys_sent": false},
                "warnings": ["target focus was not confirmed; no text or keys were sent"],
                "evidence": ["driver:effect=partial", "driver:code=not_editable", "driver:keys_sent=false"],
            }),
            effect: Effect::Started,
            image: None,
        };
        let out_partial = super::format_app_reply_response(AppMethod::TypeText, &mut partial);
        assert!(out_partial.halts_batch && out_partial.halts_cell);
        assert_eq!(out_partial.response["error"]["code"], "unknown_outcome");
        assert_eq!(out_partial.response["error"]["effectStarted"], true);

        // 3. Tier 2 Pass-Through refusal stays non-fatal `result` with c="refused", r.recoverable=true,
        //    halts remaining calls in the same batch (`halts_batch=true`) while keeping the cell alive (`halts_cell=false`).
        let mut refused = AppReply {
            value: json!({
                "category": "refused",
                "result": null,
                "warnings": [],
                "evidence": ["driver:effect=refused", "driver:code=future_unknown_code_xyz"],
                "refusal": {
                    "recoverable": true,
                    "effectStarted": false,
                    "nothingSent": true,
                    "code": "driver_refused",
                    "refusalCode": "future_unknown_code_xyz",
                    "recoveryAction": "use_different_tool",
                    "reason": "The driver refused this step before input was sent.",
                    "nextStep": "Re-observe and continue with an alternative route.",
                }
            }),
            effect: Effect::NotSent,
            image: None,
        };
        let out_refused = super::format_app_reply_response(AppMethod::Click, &mut refused);
        assert!(out_refused.halts_batch && !out_refused.halts_cell);
        assert!(out_refused.response.get("error").is_none());
        assert_eq!(out_refused.response["result"]["c"], "refused");
        assert_eq!(out_refused.response["result"]["r"]["recoverable"], true);
        assert_eq!(
            out_refused.response["result"]["r"]["refusalCode"],
            "future_unknown_code_xyz"
        );

        // 4. WaitFor strips category/evidence from v and hoists them to c/e (`DF-607`).
        let mut waited = AppReply {
            value: json!({
                "met": true,
                "status": "satisfied",
                "category": "confirmed",
                "evidence": ["verify_state:satisfied"],
            }),
            effect: Effect::NotSent,
            image: None,
        };
        let out_wait = super::format_app_reply_response(AppMethod::WaitFor, &mut waited);
        assert_eq!(out_wait.response["result"]["c"], "confirmed");
        assert_eq!(
            out_wait.response["result"]["e"],
            json!(["verify_state:satisfied"])
        );
        assert!(out_wait.response["result"]["v"].get("category").is_none());
        assert!(out_wait.response["result"]["v"].get("evidence").is_none());
        assert_eq!(out_wait.response["result"]["v"]["met"], true);
    }

    #[test]
    fn classify_script_error_tags_js_exceptions_without_touching_host_or_unawaited_errors() {
        let mut js_err = json!({
            "t": "result",
            "status": "failed",
            "error": {"name": "Error", "message": "TypeError: disc.apps.map is not a function"},
            "unawaitedCallIds": []
        });
        super::classify_script_error_frame(&mut js_err);
        assert_eq!(js_err["error"]["code"], "script_error");

        let mut host_err = json!({
            "t": "result",
            "status": "failed",
            "error": {"code": "permission_denied", "message": "denied"},
            "unawaitedCallIds": []
        });
        super::classify_script_error_frame(&mut host_err);
        assert_eq!(host_err["error"]["code"], "permission_denied");

        let mut unawaited = json!({
            "t": "result",
            "status": "failed",
            "error": {"name": "Error", "message": "Host calls remain unawaited."},
            "unawaitedCallIds": [1]
        });
        super::classify_script_error_frame(&mut unawaited);
        assert!(unawaited["error"].get("code").is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn batch_group_preflight_rejects_atomically_and_tier2_refusal_halts_batch_not_cell() {
        use super::super::app_port::{AppError, AppMethod, AppReply, Effect, fake::FakeApp};
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let target_ref = json!({
            "kind": "app",
            "environmentId": "thread",
            "runId": "run",
            "turnId": "turn",
            "id": "target-batch-1",
            "generation": 1
        });
        let bindings = std::sync::Arc::new(std::sync::Mutex::new(super::Bindings::default()));
        {
            let mut b = bindings.lock().unwrap();
            b.turn = "turn".into();
            b.mint(
                "target-batch-1".into(),
                target_ref.clone(),
                super::super::app_port::AppBinding {
                    pid: 42,
                    window_id: 7,
                },
            );
        }

        // Case 1: Batch of 2 calls rejected atomically by preflight_batch -> 0 calls dispatched!
        let f1 = json!({
            "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 1,
            "method": "click", "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "x": 10, "y": 10, "batch": {"index": 0, "size": 2}}]
        });
        let f2 = json!({
            "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 2,
            "method": "press_key", "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "key": "ctrl+v", "batch": {"index": 1, "size": 2}}]
        });
        let script1 = format!(
            "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nread r1\nread r2\nprintf '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":[%s,%s],\"console\":[]}}\\n' \"$r1\" \"$r2\"\n",
            serde_json::to_string(&f1).unwrap(),
            serde_json::to_string(&f2).unwrap(),
        );
        let p1 = dir.path().join("batch-preflight.sh");
        std::fs::write(&p1, script1).unwrap();
        std::fs::set_permissions(&p1, std::fs::Permissions::from_mode(0o700)).unwrap();

        static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
        let make_req = || CellRequest {
            brain_deadline: None,
            run_id: "run",
            turn_id: "turn",
            cell_id: "cell",
            code: "",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: super::super::goat_port::CellMode::Screen,
            code_ctx: None,
            binding_hints: &HINTS,
            upload_roots: &[],
        };

        let app1 = std::sync::Arc::new(FakeApp::new());
        app1.push_preflight_batch(Some(vec![
            (
                1,
                AppError::new("not_run", "sibling not run", Effect::NotSent),
            ),
            (
                2,
                AppError::new("permission_denied", "paste blocked", Effect::NotSent),
            ),
        ]));
        let mut child1 = ScreenChild::spawn(&p1).await.unwrap();
        let out1 = child1
            .run_with_engine(
                make_req(),
                "thread",
                Some(app1.clone()),
                None,
                None,
                bindings.clone(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .expect("batch preflight cell completes");
        assert!(
            app1.calls().is_empty(),
            "preflight_batch refusal must prevent ANY member from reaching engine.call"
        );
        assert_eq!(out1.frame["value"][0]["error"]["code"], "not_run");
        assert_eq!(out1.frame["value"][1]["error"]["code"], "permission_denied");

        // Case 2: Tier 2 Pass-Through refusal on batch member 1 halts remaining batch member 2
        // (`not_run`) so follow-up typing doesn't land in the wrong focus, while keeping the cell
        // alive so a subsequent standalone call 3 executes normally!
        let f3 = json!({
            "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 3,
            "method": "press_key", "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "key": "Return"}]
        });
        let script2 = format!(
            "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nread r1\nread r2\nprintf '%s\\n' '{}'\nread r3\nprintf '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":[%s,%s,%s],\"console\":[]}}\\n' \"$r1\" \"$r2\" \"$r3\"\n",
            serde_json::to_string(&f1).unwrap(),
            serde_json::to_string(&f2).unwrap(),
            serde_json::to_string(&f3).unwrap(),
        );
        let p2 = dir.path().join("batch-tier2-halt.sh");
        std::fs::write(&p2, script2).unwrap();
        std::fs::set_permissions(&p2, std::fs::Permissions::from_mode(0o700)).unwrap();

        let app2 = std::sync::Arc::new(FakeApp::new());
        app2.push(
            AppMethod::Click,
            Ok(AppReply {
                value: json!({
                    "category": "refused",
                    "result": null,
                    "warnings": [],
                    "evidence": ["driver:code=future_unknown_code_xyz"],
                    "refusal": {
                        "recoverable": true,
                        "effectStarted": false,
                        "nothingSent": true,
                        "code": "driver_refused",
                        "refusalCode": "future_unknown_code_xyz",
                        "recoveryAction": "use_different_tool",
                        "reason": "The driver refused this step before input was sent.",
                        "nextStep": "Re-observe and continue."
                    }
                }),
                effect: Effect::NotSent,
                image: None,
            }),
        );
        app2.push(
            AppMethod::PressKey,
            Ok(AppReply {
                value: json!({
                    "category": "confirmed",
                    "result": {"sent": true},
                    "warnings": [],
                    "evidence": ["driver:effect=confirmed"],
                }),
                effect: Effect::Started,
                image: None,
            }),
        );
        let mut child2 = ScreenChild::spawn(&p2).await.unwrap();
        let out2 = child2
            .run_with_engine(
                make_req(),
                "thread",
                Some(app2.clone()),
                None,
                None,
                bindings,
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .expect("tier2 pass-through batch halts sibling but keeps cell alive");
        assert_eq!(
            app2.calls().len(),
            2,
            "batch member 2 must be halted (not_run) while follow-up call 3 in the same cell executes"
        );
        assert_eq!(out2.frame["value"][0]["result"]["c"], "refused");
        assert_eq!(out2.frame["value"][0]["result"]["r"]["recoverable"], true);
        assert_eq!(out2.frame["value"][1]["error"]["code"], "not_run");
        assert_eq!(out2.frame["value"][2]["result"]["c"], "confirmed");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn c3_promise_all_same_target_press_key_uses_single_batch_fast_path_with_ordered_receipts()
     {
        use super::super::app_port::{
            AppBinding, AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply, Effect,
        };
        use std::os::unix::fs::PermissionsExt;
        use std::sync::{Arc, Mutex};

        struct BatchPressKeyEngine {
            batch_dispatches: Mutex<Vec<Vec<String>>>,
            single_calls: Mutex<Vec<AppMethod>>,
        }

        #[async_trait::async_trait]
        impl AppEngine for BatchPressKeyEngine {
            async fn readiness(&self, _thread: &goat2_contracts::ThreadId) -> AppReadiness {
                AppReadiness::Ready
            }
            async fn call(
                &self,
                _ctx: AppCallCtx,
                method: AppMethod,
                _args: Value,
            ) -> Result<AppReply, AppError> {
                self.single_calls.lock().unwrap().push(method);
                Ok(AppReply {
                    value: json!({"category": "confirmed"}),
                    effect: Effect::Started,
                    image: None,
                })
            }
            async fn call_press_key_batch(
                &self,
                calls: &[(AppCallCtx, Value)],
            ) -> Option<Vec<Result<AppReply, AppError>>> {
                let keys: Vec<String> = calls
                    .iter()
                    .map(|(_, args)| {
                        args.get("key")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned()
                    })
                    .collect();
                self.batch_dispatches.lock().unwrap().push(keys);
                let mut out = Vec::with_capacity(calls.len());
                for idx in 0..calls.len() {
                    out.push(Ok(AppReply {
                        value: json!({
                            "category": "confirmed",
                            "result": { "stepIndex": idx },
                            "warnings": [],
                            "evidence": ["run_steps:batch_press_key"],
                        }),
                        effect: Effect::Started,
                        image: None,
                    }));
                }
                Some(out)
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let target_ref = json!({
            "kind": "app",
            "environmentId": "thread",
            "runId": "run",
            "turnId": "turn",
            "id": "t-c3",
            "generation": 1
        });
        let bindings = Arc::new(Mutex::new(Bindings::default()));
        {
            let mut b = bindings.lock().unwrap();
            b.turn = "turn".into();
            b.mint(
                "t-c3".into(),
                target_ref.clone(),
                AppBinding {
                    pid: 42,
                    window_id: 7,
                },
            );
        }
        let frames: Vec<Value> = ["Enter", "Tab", "Escape"]
            .into_iter()
            .enumerate()
            .map(|(idx, key)| {
                json!({
                    "t": "call",
                    "runId": "run",
                    "turnId": "turn",
                    "cellId": "cell-c3",
                    "callId": (idx + 1) as u64,
                    "method": "press_key",
                    "targetRef": target_ref,
                    "args": [{"targetRef": target_ref, "key": key, "batch": {"index": idx, "size": 3}}]
                })
            })
            .collect();
        let script = format!(
            "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nread r1\nread r2\nread r3\nprintf '{{\"t\":\"result\",\"cellId\":\"cell-c3\",\"status\":\"completed\",\"value\":[%s,%s,%s],\"console\":[]}}\\n' \"$r1\" \"$r2\" \"$r3\"\n",
            serde_json::to_string(&frames[0]).unwrap(),
            serde_json::to_string(&frames[1]).unwrap(),
            serde_json::to_string(&frames[2]).unwrap(),
        );
        let path = dir.path().join("batch-press-key.sh");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

        static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
        let engine = Arc::new(BatchPressKeyEngine {
            batch_dispatches: Mutex::new(Vec::new()),
            single_calls: Mutex::new(Vec::new()),
        });
        let actions = Arc::new(Mutex::new(super::super::supervisor::CellActions::default()));
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let out = child
            .run_with_engine(
                CellRequest {
                    brain_deadline: None,
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "cell-c3",
                    code: "",
                    reset: false,
                    limits: json!({}),
                    wall_ms: 30_000,
                    mode: super::super::goat_port::CellMode::Screen,
                    code_ctx: None,
                    binding_hints: &HINTS,
                    upload_roots: &[],
                },
                "thread",
                Some(engine.clone()),
                None,
                None,
                bindings,
                Default::default(),
                Default::default(),
                actions.clone(),
            )
            .await
            .expect("C3 press_key batch cell completes");

        assert!(
            engine.single_calls.lock().unwrap().is_empty(),
            "same-target press_key batch must use call_press_key_batch, not sequential call()"
        );
        assert_eq!(
            *engine.batch_dispatches.lock().unwrap(),
            vec![vec![
                "Enter".to_owned(),
                "Tab".to_owned(),
                "Escape".to_owned()
            ]]
        );
        for idx in 0..3 {
            assert_eq!(out.frame["value"][idx]["callId"], (idx + 1) as u64);
            assert_eq!(out.frame["value"][idx]["result"]["c"], "confirmed");
            assert_eq!(out.frame["value"][idx]["result"]["v"]["stepIndex"], idx);
        }
        let recorded = &actions.lock().unwrap().calls;
        assert_eq!(recorded.len(), 3);
        let outcomes: Vec<&str> = recorded.iter().map(|c| c.outcome.as_str()).collect();
        assert_eq!(outcomes, vec!["confirmed", "confirmed", "confirmed"]);
        let shortcuts: Vec<Option<&str>> = recorded.iter().map(|c| c.shortcut.as_deref()).collect();
        assert_eq!(shortcuts, vec![Some("Enter"), Some("Tab"), Some("Escape")]);
    }
}
