//! OpenCode 2 one-shot structured text generation.
//!
//! Port of `apps/engine-helper/src/engines/opencode2/textGeneration.ts` (GOAT v1
//! `provider-opencode/src/server/v2/textGeneration.ts`): the model slug is checked before any server
//! starts; a private, empty scratch folder is the session's location and is removed on every path
//! (success, failure, timeout, and the caller dropping the future); the session asks for every
//! permission and each request is rejected as it arrives (free models refuse a session whose
//! permissions are denied up front); an interactive form fails the generation; the answer is the
//! text of the session's `session.text.ended` events once `session.execution.succeeded` arrives,
//! parsed as one JSON value. The session is interrupted and removed and the runtime closed before
//! the answer returns; a caller that drops the generation (the host's cancel, the TS abort signal)
//! gets the same cleanup on a spawned task ([Cleanup]). Error texts are fixed: provider failures
//! are classified ([crate::common::failures]) without echoing their text.

use std::{path::Path, path::PathBuf, time::Duration};

use goat2_contracts::ModelSelection;
use goat2_engine_api::{EngineError, RefusalReason};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    model_ref::{ModelRef, model_ref},
    runtime::{self, Closer, Options, Runtime, Startup},
    sdk_call,
};
use crate::{
    common::{
        failures::{FailureCategory, FailureSignal, failure_category, safe_failure},
        step_end::{StepFailure, error_names_schema_failure},
        text_generation::parse_json_reply,
    },
    runtime::http::{Http, Request},
    seam::TextParams,
};

/// textGeneration.ts:12-13: ask for everything, reject each request as it comes.
fn generation_permissions() -> Value {
    json!([{"action": "*", "resource": "*", "effect": "ask"}])
}

/// apps/engine-helper/src/textGeneration.ts:214 `createDeadlineSignal`: no positive bound = 180 s.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(180);
/// textGeneration.ts:147, 158, 239, 261, 268: each cleanup or reply call.
const CALL_BOUND: Duration = Duration::from_secs(5);

pub(super) const BAD_MODEL: &str = "OpenCode model selection must use the 'provider/model' format.";
pub(super) const TIMED_OUT: &str = "OpenCode text generation timed out.";
pub(super) const FAILED: &str = "OpenCode text generation failed.";
pub(super) const EXITED: &str = "OpenCode server exited unexpectedly.";
pub(super) const LOST: &str = "The OpenCode event stream was lost.";
pub(super) const INTERACTIVE: &str = "OpenCode requested interactive input during text generation.";
pub(super) const STOPPED: &str = "OpenCode stopped the generation.";
pub(super) const NO_TEXT: &str = "OpenCode could not generate the text.";
pub(super) const PROMPT_FAILED: &str = "OpenCode prompt failed.";
pub(super) const EMPTY: &str = "OpenCode returned empty output.";
pub(super) const TOOLS_REFUSED: &str = "Tools are not available while generating text.";

fn transport(message: &str) -> EngineError {
    EngineError::Transport(message.to_owned())
}

/// The helper's `refused` code as the helper driver mapped it
/// (`crates/goat2-engine-sdk/src/helper/factory.rs` `generate_text`).
fn refused(message: String) -> EngineError {
    let lower = message.to_ascii_lowercase();
    let reason =
        if lower.contains("quota") || lower.contains("usage") || lower.contains("rate limit") {
            RefusalReason::Quota
        } else if lower.contains("permission") || lower.contains("forbidden") {
            RefusalReason::Permission
        } else {
            RefusalReason::Auth
        };
    EngineError::Refused { reason, message }
}

/// textGeneration.ts:15-29 `resolveModelRef` (the helper's `bad_request`, a transport error on
/// the host side).
fn resolve_model_ref(params: &TextParams) -> Result<ModelRef, EngineError> {
    let variant = params
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|variant| !variant.is_empty());
    let selection: ModelSelection = serde_json::from_value(json!({
        "instanceId": if params.instance_id.is_empty() { "opencode" } else { params.instance_id.as_str() },
        "model": params.model,
        "options": variant.map(|variant| json!([{"id": "variant", "value": variant}])),
    }))
    .map_err(|_| transport(BAD_MODEL))?;
    model_ref(&selection, None).ok_or_else(|| transport(BAD_MODEL))
}

fn number(value: Option<&Value>) -> Option<u16> {
    let number = value?.as_f64()?;
    (number.fract() == 0.0 && (0.0..=f64::from(u16::MAX)).contains(&number))
        .then_some(number as u16)
}

/// textGeneration.ts:31-53 `classifyOpenCode2Failure` over an error record: a failed execution's
/// `error`, or a declared SDK error's body (`_tag` as its name, `data.message` standing in for a
/// missing message). Unclassified failures get `fallback`.
fn classify(record: Option<&Value>, fallback: &str) -> EngineError {
    let Some(record) = record.filter(|record| record.is_object()) else {
        return transport(fallback);
    };
    if error_names_schema_failure(record) {
        return schema_failed();
    }
    fn text_of(value: Option<&Value>) -> Option<&str> {
        value.and_then(Value::as_str)
    }
    let message = match record.get("message") {
        Some(message) => text_of(Some(message)),
        None => text_of(record.pointer("/data/message")),
    };
    let text = [message, text_of(record.pointer("/response/body"))]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
    let status = match record.get("status") {
        Some(status) => number(Some(status)),
        None => number(record.get("statusCode")),
    };
    let category = failure_category(&FailureSignal {
        status,
        name: text_of(record.get("_tag")).or_else(|| text_of(record.get("name"))),
        kind: text_of(record.get("type")),
        text: Some(&text),
    });
    match category {
        Some(category) => {
            let (message, kind, auth) = safe_failure("OpenCode", category);
            if category == FailureCategory::SchemaEnforcement {
                schema_failed()
            } else if auth || kind == "usage_limit" {
                refused(message)
            } else {
                EngineError::Transport(message)
            }
        }
        None => transport(fallback),
    }
}

fn schema_failed() -> EngineError {
    EngineError::SchemaEnforcement {
        message: goat2_engine_api::schema_generation_message("OpenCode"),
    }
}

/// textGeneration.ts:55-70 `eventSessionId`.
fn event_session(event: &Value) -> Option<&str> {
    let data = event.get("data").filter(|data| data.is_object())?;
    data.get("sessionID")
        .and_then(Value::as_str)
        .or_else(|| data.pointer("/form/sessionID").and_then(Value::as_str))
}

/// One part of a text key as a JavaScript template renders `value ?? fallback`.
fn key_part(value: Option<&Value>, fallback: impl FnOnce() -> String) -> String {
    match value {
        None | Some(Value::Null) => fallback(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => match number.as_i64() {
            Some(integer) => integer.to_string(),
            None => number.to_string(),
        },
        Some(other) => other.to_string(),
    }
}

/// The finished texts in arrival order; a repeated key replaces its text in place (a `Map`).
#[derive(Default)]
struct Texts {
    entries: Vec<(String, String)>,
    /// How the last step failed, if it did.
    step: Option<StepFailure>,
}

impl Texts {
    fn set(&mut self, key: String, text: String) {
        match self
            .entries
            .iter_mut()
            .find(|(existing, _)| *existing == key)
        {
            Some(entry) => entry.1 = text,
            None => self.entries.push((key, text)),
        }
    }

    fn joined(&self) -> String {
        self.entries
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned()
    }
}

/// A private, empty folder under the system temp folder (`withTempDir`'s `mkdtemp`), removed when
/// dropped.
pub(super) struct Scratch(pub PathBuf);

impl Scratch {
    pub(super) fn create(prefix: &str) -> Option<Self> {
        use rand::Rng as _;
        let base = std::env::temp_dir();
        for _ in 0..8 {
            let suffix: String = rand::rng()
                .sample_iter(rand::distr::Alphanumeric)
                .take(6)
                .map(char::from)
                .collect();
            let path = base.join(format!("{prefix}{suffix}"));
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Some(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return None,
            }
        }
        None
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The scratch folder prefix (`withTempDir("goat2-opencode2-text-", ...)`).
pub(super) const SCRATCH_PREFIX: &str = "goat2-opencode2-text-";

/// textGeneration.ts:277-313 `generateOpenCode2Text`.
pub(super) async fn generate(params: TextParams) -> Result<Value, EngineError> {
    let timeout = if params.timeout.is_zero() {
        DEFAULT_TIMEOUT
    } else {
        params.timeout
    };
    goat2_engine_api::retry_schema_failures(timeout, |timeout| {
        let params = TextParams {
            timeout,
            ..params.clone()
        };
        generate_with(params, Startup::default())
    })
    .await
}

/// [generate] with the startup's seams (tests inject a launcher, the helper's fake module); the
/// startup bound is set here.
pub(super) async fn generate_with(
    params: TextParams,
    mut startup: Startup,
) -> Result<Value, EngineError> {
    // Validate before launching a server so invalid model slugs never start or leak one.
    resolve_model_ref(&params)?;
    let timeout = if params.timeout.is_zero() {
        DEFAULT_TIMEOUT
    } else {
        params.timeout
    };
    let deadline = Instant::now() + timeout;
    let Some(scratch) = Scratch::create(SCRATCH_PREFIX) else {
        return Err(transport(FAILED));
    };
    startup.timeout = Duration::from_secs(15)
        .min(timeout.max(Duration::from_secs(1)))
        .min(deadline.saturating_duration_since(Instant::now()));
    let started = runtime::connect_with(
        Options {
            cwd: scratch.0.clone(),
            launch: params.launch.clone(),
            external: params.external.clone(),
            skill_dirs: Vec::new(),
            session: false,
        },
        runtime::classify,
        startup,
    )
    .await;
    match started {
        Ok(runtime) => {
            let location = scratch.0.clone();
            with_runtime_keeping(runtime, &params, &location, deadline, Some(scratch)).await
        }
        Err(_) if Instant::now() >= deadline => Err(transport(TIMED_OUT)),
        Err(error) => {
            drop(scratch);
            Err(transport(&crate::select::with_startup_cause(
                FAILED, &error,
            )))
        }
    }
}

/// What the generation ended with.
type Outcome = Result<String, EngineError>;

/// textGeneration.ts:257-273 `finally`: interrupt and remove the session (5 s each), close the
/// runtime, then remove the scratch folder. [Cleanup::finish] awaits it; when the generation is
/// dropped mid-flight the same steps run on a spawned task (the v1 port's `Cleanup` does the
/// same), so an external server never keeps the session and an owned one is closed before its
/// working folder goes.
struct Cleanup {
    session: Option<String>,
    armed: Option<(Http, Closer, Option<Scratch>)>,
}

impl Cleanup {
    async fn finish(mut self) {
        if let Some((http, closer, scratch)) = self.armed.take() {
            undo(http, closer, self.session.take(), scratch).await;
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some((http, closer, scratch)) = self.armed.take() {
            let session = self.session.take();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(undo(http, closer, session, scratch));
            }
        }
    }
}

async fn undo(http: Http, closer: Closer, session: Option<String>, scratch: Option<Scratch>) {
    if let Some(id) = &session {
        let id = sdk_call::segment(id);
        let interrupt = Request::post(format!("/api/session/{id}/interrupt")).timeout(CALL_BOUND);
        let _ = sdk_call::call(&http, interrupt, sdk_call::SESSION_INTERRUPT).await;
        let remove = Request::delete(format!("/api/session/{id}")).timeout(CALL_BOUND);
        let _ = sdk_call::call(&http, remove, sdk_call::SESSION_REMOVE).await;
    }
    closer.close().await;
    drop(scratch);
}

/// textGeneration.ts:72-275 `generateOpenCode2TextWithRuntime`: the runtime is closed on every
/// path, including an invalid model.
#[cfg(test)]
pub(super) async fn with_runtime(
    runtime: Runtime,
    params: &TextParams,
    location: &Path,
    deadline: Instant,
) -> Result<Value, EngineError> {
    with_runtime_keeping(runtime, params, location, deadline, None).await
}

/// [with_runtime] that also owns the scratch folder at `location`, removed after the runtime closed.
async fn with_runtime_keeping(
    mut runtime: Runtime,
    params: &TextParams,
    location: &Path,
    deadline: Instant,
    scratch: Option<Scratch>,
) -> Result<Value, EngineError> {
    let model = match resolve_model_ref(params) {
        Ok(model) => model,
        Err(error) => {
            runtime.close().await;
            drop(scratch);
            return Err(error);
        }
    };
    let http = runtime.http.clone();
    let mut cleanup = Cleanup {
        session: None,
        armed: Some((http.clone(), runtime.closer(), scratch)),
    };
    let outcome = converse(
        &mut runtime,
        &Turn {
            http: &http,
            prompt: &params.prompt,
            location,
            model: &model,
            deadline,
        },
        &mut cleanup.session,
    )
    .await;
    cleanup.finish().await;
    runtime.close().await;
    let text = outcome?;
    if text.is_empty() {
        return Err(transport(EMPTY));
    }
    parse_json_reply(&text, "OpenCode").map_err(EngineError::Transport)
}

/// What one generation sends.
struct Turn<'a> {
    http: &'a Http,
    prompt: &'a str,
    location: &'a Path,
    model: &'a ModelRef,
    deadline: Instant,
}

/// Create the session, send the prompt and follow the session's events until it ends
/// (textGeneration.ts:86-247).
async fn converse(runtime: &mut Runtime, turn: &Turn<'_>, session: &mut Option<String>) -> Outcome {
    let failure = runtime.failure();
    let mut outcome: Option<Outcome> = None;
    let mut streaming = true;
    let body = json!({
        "title": "GOAT text generation",
        "location": {"directory": turn.location.to_string_lossy()},
        "model": turn.model,
        "permissions": generation_permissions(),
    });
    let create = sdk_call::call(
        turn.http,
        Request::post("/api/session").json(body),
        sdk_call::SESSION_CREATE,
    );
    tokio::pin!(create);
    // No session yet: its events cannot have arrived, but a lost stream or the server's exit
    // already decides the outcome (the create still finishes, so its session can be removed).
    let created = loop {
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(turn.deadline) => return Err(transport(TIMED_OUT)),
            gone = failure.wait(), if outcome.is_none() => {
                outcome = Some(Err(transport(if gone.is_some() { EXITED } else { LOST })));
            }
            created = &mut create => break created,
            event = runtime.next_value(), if streaming => {
                if event.is_err() {
                    streaming = false;
                    outcome.get_or_insert(Err(transport(LOST)));
                }
            }
        }
    };
    let created = created.map_err(|_| transport(FAILED))?;
    let Some(id) = created
        .pointer("/data/id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return Err(transport(FAILED));
    };
    *session = Some(id.to_owned());
    if let Some(outcome) = outcome {
        return outcome;
    }
    let prompt = sdk_call::call(
        turn.http,
        Request::post(format!("/api/session/{}/prompt", sdk_call::segment(id)))
            .json(json!({"id": format!("msg_{}", uuid::Uuid::new_v4()), "text": turn.prompt})),
        sdk_call::SESSION_PROMPT,
    );
    tokio::pin!(prompt);
    let mut prompted = false;
    let mut texts = Texts::default();
    loop {
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(turn.deadline) => return Err(transport(TIMED_OUT)),
            gone = failure.wait() => {
                return Err(transport(if gone.is_some() { EXITED } else { LOST }));
            }
            answered = &mut prompt, if !prompted => {
                prompted = true;
                if let Err(error) = answered {
                    return Err(classify(error.declared(), PROMPT_FAILED));
                }
            }
            event = runtime.next_value() => {
                let Ok(event) = event else {
                    return Err(transport(LOST));
                };
                if event_session(&event) != Some(id) {
                    continue;
                }
                if let Some(done) = on_event(turn, &event, &mut texts).await {
                    return done;
                }
            }
        }
    }
}

/// One event of our session (textGeneration.ts:130-183); Some = the generation ended.
async fn on_event(turn: &Turn<'_>, event: &Value, texts: &mut Texts) -> Option<Outcome> {
    let data = event.get("data").cloned().unwrap_or(Value::Null);
    match event.get("type").and_then(Value::as_str) {
        Some("session.text.ended") => {
            if let Some(text) = data.get("text").and_then(Value::as_str) {
                let count = texts.entries.len();
                let key = format!(
                    "{}:{}",
                    key_part(data.get("assistantMessageID"), String::new),
                    key_part(data.get("ordinal"), || count.to_string())
                );
                texts.set(key, text.to_owned());
            }
            None
        }
        Some("permission.asked") => {
            if let (Some(session), Some(request)) = (
                data.get("sessionID").and_then(Value::as_str),
                data.get("id").and_then(Value::as_str),
            ) {
                let reply = Request::post(format!(
                    "/api/session/{}/permission/{}/reply",
                    sdk_call::segment(session),
                    sdk_call::segment(request)
                ))
                .json(json!({"decision": "reject", "message": TOOLS_REFUSED}))
                .timeout(CALL_BOUND);
                tokio::select! {
                    _ = sdk_call::call(turn.http, reply, sdk_call::PERMISSION_REPLY) => {}
                    _ = tokio::time::sleep_until(turn.deadline) => {}
                }
            }
            None
        }
        Some("form.created") => {
            if let (Some(form), Some(session)) = (
                data.pointer("/form/id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty()),
                data.pointer("/form/sessionID")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty()),
            ) {
                let cancel = Request::delete(format!(
                    "/api/session/{}/form/{}",
                    sdk_call::segment(session),
                    sdk_call::segment(form)
                ))
                .timeout(CALL_BOUND);
                let _ = sdk_call::call(turn.http, cancel, sdk_call::FORM_CANCEL).await;
            }
            Some(Err(transport(INTERACTIVE)))
        }
        Some("session.step.ended") => {
            let field = |key: &str| data.get(key).and_then(Value::as_str);
            texts.step = StepFailure::of(field("finish"), field("rawFinish"));
            None
        }
        Some("session.execution.succeeded") => Some(match texts.step {
            Some(StepFailure::Schema) => Err(schema_failed()),
            Some(StepFailure::Error) => Err(transport(NO_TEXT)),
            None => Ok(texts.joined()),
        }),
        Some("session.execution.failed") => {
            let error = classify(data.get("error"), NO_TEXT);
            let unnamed = error == transport(NO_TEXT);
            Some(Err(if unnamed && texts.step == Some(StepFailure::Schema) {
                schema_failed()
            } else {
                error
            }))
        }
        Some("session.execution.interrupted") => Some(Err(transport(STOPPED))),
        _ => None,
    }
}

/// [sdk_call::CallError] is classified through its declared body only.
#[cfg(test)]
pub(super) fn classify_call(error: &sdk_call::CallError, fallback: &str) -> EngineError {
    classify(error.declared(), fallback)
}

/// [classify] over one error record, for the tests of each failure shape.
#[cfg(test)]
pub(super) fn classify_record(record: &Value, fallback: &str) -> EngineError {
    classify(Some(record), fallback)
}

#[cfg(test)]
#[path = "text_generation_tests.rs"]
mod tests;
