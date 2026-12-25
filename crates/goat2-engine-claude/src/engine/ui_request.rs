//! Fail-closed interactive bridge for CLI `ui_request` control requests.
//!
//! Eligible owner-operated threads with a live interactive UI route validated prompts through the
//! host's standard `RequestOpened` (`ApprovalRequest` / `UserInputRequest`) channel with a bounded
//! timeout. Restricted, external, non-owner, headless, confined, or strict-MCP sessions always
//! fail closed with an explicit typed decline and never surface a UI prompt.

use super::*;
use goat2_engine_api::InteractiveUiEligibility;

/// Default bounded timeout for an interactive `ui_request` prompt.
pub(super) const DEFAULT_UI_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Minimum explicit timeout accepted from a `ui_request` payload.
const MIN_UI_REQUEST_TIMEOUT: Duration = Duration::from_secs(1);
/// Maximum bounded timeout allowed for any `ui_request` prompt.
const MAX_UI_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum concurrent pending `ui_request` prompts per session.
pub(super) const MAX_PENDING_UI_REQUESTS: usize = 8;

const MAX_TITLE_CHARS: usize = 200;
const MAX_PROMPT_CHARS: usize = 2_000;
const MAX_OPTION_LABEL_CHARS: usize = 200;
const MAX_OPTIONS: usize = 20;
const MAX_URL_CHARS: usize = 2_048;

/// Aborts a spawned timeout task automatically whenever the owning `Pending::UiRequest` is
/// removed, drained on turn end/exit, or cancelled via `ControlCancel`.
#[derive(Debug)]
pub(super) struct AbortOnDrop(pub(super) tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How a live bridged `ui_request` encodes its answer back to the CLI.
#[derive(Debug)]
pub(super) enum UiRequestKind {
    Approval,
    Question {
        schema: Option<Value>,
        primary_field: String,
    },
}

/// Typed rejection for malformed or unsupported `ui_request` payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UiRequestReject {
    UnsupportedKind,
    InvalidPayload,
    InvalidUrl,
}

impl UiRequestReject {
    pub(super) fn error_code(self) -> &'static str {
        match self {
            Self::UnsupportedKind => "ui_request_unsupported_kind",
            Self::InvalidPayload => "ui_request_invalid_payload",
            Self::InvalidUrl => "ui_request_invalid_url",
        }
    }

    pub(super) fn reason_code(self) -> &'static str {
        match self {
            Self::UnsupportedKind => "unsupported_kind",
            Self::InvalidPayload => "invalid_payload",
            Self::InvalidUrl => "invalid_url",
        }
    }
}

/// Validated, sanitized `ui_request` payload ready to emit as an interactive request.
#[derive(Debug)]
pub(super) enum ParsedUiRequest {
    Approval {
        prompt: String,
        reason: Option<String>,
    },
    Question {
        summary: String,
        questions: Vec<goat2_contracts::UserInputQuestion>,
        schema: Option<Value>,
        primary_field: String,
    },
}

/// Explicit typed decline payload returned over the control protocol whenever a `ui_request`
/// cannot be bridged or times out.
pub(super) fn typed_ui_request_decline(error: &str, reason: &str) -> Value {
    json!({
        "action": "decline",
        "error": error,
        "reason": reason,
    })
}

/// Removes ASCII control characters (except `\n` and `\t` when `allow_newlines` is set), trims
/// surrounding whitespace, and bounds length in Unicode scalar values.
pub(super) fn sanitize_ui_text(raw: &str, max_chars: usize, allow_newlines: bool) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    for ch in raw.trim().chars() {
        if count >= max_chars {
            break;
        }
        if ch.is_control() {
            if allow_newlines && matches!(ch, '\n' | '\t') {
                out.push(ch);
                count += 1;
            }
            continue;
        }
        out.push(ch);
        count += 1;
    }
    out.trim().to_owned()
}

/// Validates a handoff/URL `ui_request` target: strictly `https://` or loopback `http://`
/// (`127.0.0.1`, `[::1]`, `localhost`) with no userinfo, fragment, or control characters.
pub(super) fn validate_handoff_url(raw: &str) -> Result<String, UiRequestReject> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_URL_CHARS
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(UiRequestReject::InvalidUrl);
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| UiRequestReject::InvalidUrl)?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err(UiRequestReject::InvalidUrl);
    }
    let allowed = match parsed.scheme() {
        "https" => parsed.host().is_some(),
        "http" => match parsed.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
            None => false,
        },
        _ => false,
    };
    if !allowed {
        return Err(UiRequestReject::InvalidUrl);
    }
    Ok(parsed.to_string())
}

/// Computes the bounded timeout for a `ui_request` from optional payload fields and driver default.
pub(super) fn clamp_ui_request_timeout(request: &Value, default_timeout: Duration) -> Duration {
    let bounded_default = default_timeout.min(MAX_UI_REQUEST_TIMEOUT);
    let requested_ms = request
        .get("timeout_ms")
        .or_else(|| request.get("timeoutMs"))
        .or_else(|| request.get("timeout"))
        .and_then(Value::as_u64)
        .filter(|&ms| ms > 0);
    match requested_ms {
        Some(ms) => {
            let floor = MIN_UI_REQUEST_TIMEOUT.min(bounded_default);
            Duration::from_millis(ms).clamp(floor, MAX_UI_REQUEST_TIMEOUT)
        }
        None => bounded_default,
    }
}

fn non_empty_field(
    request: &Value,
    keys: &[&str],
    max_chars: usize,
    newlines: bool,
) -> Option<String> {
    keys.iter()
        .find_map(|k| request.get(*k).and_then(Value::as_str))
        .map(|s| sanitize_ui_text(s, max_chars, newlines))
        .filter(|s| !s.is_empty())
}

fn parse_select_options(request: &Value) -> Vec<goat2_contracts::UserInputOption> {
    let Some(arr) = request
        .get("options")
        .or_else(|| request.get("choices"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in arr.iter().take(MAX_OPTIONS) {
        if let Some(s) = entry.as_str() {
            let label = sanitize_ui_text(s, MAX_OPTION_LABEL_CHARS, false);
            if !label.is_empty() {
                out.push(goat2_contracts::UserInputOption {
                    label: label.clone(),
                    description: label.clone(),
                    value: Some(label),
                    preview: None,
                });
            }
        } else if let Some(obj) = entry.as_object() {
            let label = obj
                .get("label")
                .or_else(|| obj.get("title"))
                .or_else(|| obj.get("value"))
                .and_then(Value::as_str)
                .map(|s| sanitize_ui_text(s, MAX_OPTION_LABEL_CHARS, false))
                .unwrap_or_default();
            if label.is_empty() {
                continue;
            }
            let value = obj
                .get("value")
                .and_then(Value::as_str)
                .map(|s| sanitize_ui_text(s, MAX_OPTION_LABEL_CHARS, false))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| label.clone());
            let description = obj
                .get("description")
                .and_then(Value::as_str)
                .map(|s| sanitize_ui_text(s, MAX_OPTION_LABEL_CHARS, false))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| label.clone());
            out.push(goat2_contracts::UserInputOption {
                label,
                description,
                value: Some(value),
                preview: None,
            });
        }
    }
    out
}

/// Parses and validates a CLI `ui_request` payload fail-closed.
pub(super) fn parse_ui_request_payload(
    request: &Value,
) -> Result<ParsedUiRequest, UiRequestReject> {
    let raw_kind = request
        .get("kind")
        .or_else(|| request.get("method"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .ok_or(UiRequestReject::UnsupportedKind)?;

    let title = non_empty_field(request, &["title", "header"], MAX_TITLE_CHARS, false);
    let message = non_empty_field(
        request,
        &["message", "prompt", "description"],
        MAX_PROMPT_CHARS,
        true,
    );

    match raw_kind.as_str() {
        "confirm" | "dialog" | "approval" => {
            let (prompt, reason) = match (title, message) {
                (Some(t), Some(m)) => (m, Some(t)),
                (Some(t), None) => (t, None),
                (None, Some(m)) => (m, None),
                (None, None) => return Err(UiRequestReject::InvalidPayload),
            };
            Ok(ParsedUiRequest::Approval { prompt, reason })
        }
        "handoff" | "url" => {
            let raw_url = request
                .get("url")
                .and_then(Value::as_str)
                .ok_or(UiRequestReject::InvalidUrl)?;
            let safe_url = validate_handoff_url(raw_url)?;
            let body = message
                .or_else(|| title.clone())
                .ok_or(UiRequestReject::InvalidPayload)?;
            let prompt = format!("{body}\n{safe_url}");
            Ok(ParsedUiRequest::Approval {
                prompt,
                reason: title,
            })
        }
        "input" | "prompt" | "question" => {
            let header = title
                .clone()
                .unwrap_or_else(|| "Input requested".to_owned());
            let question = message.or(title).ok_or(UiRequestReject::InvalidPayload)?;
            let initial_answer = non_empty_field(
                request,
                &["default", "initial_value", "initialValue"],
                MAX_PROMPT_CHARS,
                false,
            );
            let options = parse_select_options(request);
            let allow_custom = options.is_empty()
                || request
                    .get("allow_custom_answer")
                    .or_else(|| request.get("allowCustomAnswer"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let field_id = "value".to_owned();
            Ok(ParsedUiRequest::Question {
                summary: items::truncate(&question, MAX_TITLE_CHARS),
                questions: vec![goat2_contracts::UserInputQuestion {
                    id: field_id.clone(),
                    header,
                    question,
                    options,
                    multi_select: Some(false),
                    allow_custom_answer: Some(allow_custom),
                    initial_answer,
                    required: Some(true),
                }],
                schema: None,
                primary_field: field_id,
            })
        }
        "select" | "choice" => {
            let options = parse_select_options(request);
            if options.is_empty() {
                return Err(UiRequestReject::InvalidPayload);
            }
            let header = title
                .clone()
                .unwrap_or_else(|| "Selection requested".to_owned());
            let question = message.or(title).ok_or(UiRequestReject::InvalidPayload)?;
            let field_id = "value".to_owned();
            Ok(ParsedUiRequest::Question {
                summary: items::truncate(&question, MAX_TITLE_CHARS),
                questions: vec![goat2_contracts::UserInputQuestion {
                    id: field_id.clone(),
                    header,
                    question,
                    options,
                    multi_select: Some(false),
                    allow_custom_answer: Some(false),
                    initial_answer: None,
                    required: Some(true),
                }],
                schema: None,
                primary_field: field_id,
            })
        }
        "form" => {
            let schema = request
                .get("requested_schema")
                .or_else(|| request.get("requestedSchema"))
                .or_else(|| request.get("schema"))
                .cloned()
                .ok_or(UiRequestReject::InvalidPayload)?;
            let fallback = message
                .or(title)
                .unwrap_or_else(|| "Additional input required.".to_owned());
            let mut questions = elicitation_form_questions(&schema, &fallback);
            if questions.is_empty() {
                return Err(UiRequestReject::InvalidPayload);
            }
            questions.truncate(MAX_OPTIONS);
            for q in &mut questions {
                q.header = sanitize_ui_text(&q.header, MAX_TITLE_CHARS, false);
                q.question = sanitize_ui_text(&q.question, MAX_PROMPT_CHARS, true);
                if let Some(ref mut init) = q.initial_answer {
                    *init = sanitize_ui_text(init, MAX_PROMPT_CHARS, false);
                }
                q.options.truncate(MAX_OPTIONS);
                for opt in &mut q.options {
                    opt.label = sanitize_ui_text(&opt.label, MAX_OPTION_LABEL_CHARS, false);
                    opt.description =
                        sanitize_ui_text(&opt.description, MAX_OPTION_LABEL_CHARS, false);
                    if let Some(ref mut v) = opt.value {
                        *v = sanitize_ui_text(v, MAX_OPTION_LABEL_CHARS, false);
                    }
                }
            }
            let primary_field = questions
                .first()
                .map(|q| q.id.clone())
                .unwrap_or_else(|| "value".to_owned());
            Ok(ParsedUiRequest::Question {
                summary: items::truncate(&fallback, MAX_TITLE_CHARS),
                questions,
                schema: Some(schema),
                primary_field,
            })
        }
        _ => Err(UiRequestReject::UnsupportedKind),
    }
}

/// Encodes a host `RequestAnswer` back into a CLI `ui_request` control response payload.
pub(super) fn encode_ui_request_answer(kind: &UiRequestKind, answer: &RequestAnswer) -> Value {
    match kind {
        UiRequestKind::Approval => match answer.outcome {
            RequestOutcome::Accept
            | RequestOutcome::AcceptForSession
            | RequestOutcome::AcceptAlways => json!({
                "action": "accept",
                "confirmed": true,
            }),
            RequestOutcome::Decline => json!({
                "action": "decline",
                "confirmed": false,
                "reason": "user_declined",
            }),
            _ => json!({
                "action": "cancel",
                "confirmed": false,
                "reason": "user_cancelled",
            }),
        },
        UiRequestKind::Question {
            schema,
            primary_field,
        } => match (&answer.outcome, &answer.answers) {
            (RequestOutcome::Answered, Some(answers)) => {
                if let Some(schema) = schema {
                    json!({
                        "action": "accept",
                        "content": elicitation_answers_to_content(schema, answers),
                    })
                } else {
                    let primary = answers
                        .get(primary_field)
                        .or_else(|| answers.values().next())
                        .cloned()
                        .unwrap_or(Value::Null);
                    json!({
                        "action": "accept",
                        "value": primary,
                        "answers": answers,
                    })
                }
            }
            (RequestOutcome::Decline, _) => json!({
                "action": "decline",
                "reason": "user_declined",
            }),
            _ => json!({
                "action": "cancel",
                "reason": "user_cancelled",
            }),
        },
    }
}

impl Inner {
    /// Fail-closed interactive bridge for CLI `ui_request` control requests.
    pub(super) fn on_ui_request(self: &Arc<Self>, request_id: &str, request: &Value) {
        if self.bot_api_confined {
            self.write(&protocol::control_success(
                request_id,
                typed_ui_request_decline("ui_request_confined", "confined"),
            ));
            return;
        }
        if self.strict_mcp_only_tools.is_some() {
            self.write(&protocol::control_success(
                request_id,
                typed_ui_request_decline("ui_request_restricted", "strict_mcp_sandbox"),
            ));
            return;
        }
        if request_id.trim().is_empty() {
            self.write(&protocol::control_success(
                request_id,
                typed_ui_request_decline("ui_request_invalid_id", "empty_request_id"),
            ));
            return;
        }
        let eligibility = self
            .options
            .interactive_ui_policy
            .read()
            .ok()
            .and_then(|guard| {
                guard
                    .as_ref()
                    .map(|policy| policy.check_thread(&self.thread_id))
            })
            .unwrap_or(InteractiveUiEligibility::Headless);
        if !eligibility.is_allowed() {
            self.write(&protocol::control_success(
                request_id,
                typed_ui_request_decline("ui_request_ineligible", eligibility.reason_code()),
            ));
            return;
        }
        let parsed = match parse_ui_request_payload(request) {
            Ok(parsed) => parsed,
            Err(reject) => {
                self.write(&protocol::control_success(
                    request_id,
                    typed_ui_request_decline(reject.error_code(), reject.reason_code()),
                ));
                return;
            }
        };

        let timeout_duration = clamp_ui_request_timeout(request, self.options.ui_request_timeout);

        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let state = &mut *guard;
        let Some(now_turn) = state.turn.as_ref().map(|t| t.id.clone()) else {
            drop(guard);
            self.write(&protocol::control_success(
                request_id,
                typed_ui_request_decline("ui_request_no_active_turn", "no_active_turn"),
            ));
            return;
        };
        if state.pending.contains_key(request_id) {
            drop(guard);
            self.write(&protocol::control_success(
                request_id,
                typed_ui_request_decline("ui_request_duplicate_id", "duplicate_request_id"),
            ));
            return;
        }
        let live_ui_requests = state
            .pending
            .values()
            .filter(|p| matches!(p, Pending::UiRequest { .. }))
            .count();
        if live_ui_requests >= MAX_PENDING_UI_REQUESTS {
            drop(guard);
            self.write(&protocol::control_success(
                request_id,
                typed_ui_request_decline("ui_request_limit_exceeded", "too_many_pending"),
            ));
            return;
        }

        self.report_turn_started(state);
        let native_id = format!("cli-ui-request:{request_id}");

        let timeout = tokio::runtime::Handle::try_current().ok().map(|handle| {
            let weak = Arc::downgrade(self);
            let req_id = request_id.to_owned();
            let join = handle.spawn(async move {
                tokio::time::sleep(timeout_duration).await;
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let removed = inner
                    .state
                    .lock()
                    .ok()
                    .and_then(|mut s| s.pending.remove(&req_id))
                    .is_some();
                if removed {
                    inner.emit(EngineEvent::RequestClosed {
                        key: req_id.clone(),
                    });
                    inner.write(&protocol::control_success(
                        &req_id,
                        typed_ui_request_decline("ui_request_timeout", "timeout"),
                    ));
                }
            });
            AbortOnDrop(join.abort_handle())
        });

        match parsed {
            ParsedUiRequest::Approval { prompt, reason } => {
                let prompt = self.redact_secrets(&prompt);
                let reason = reason.map(|r| self.redact_secrets(&r));
                let options = vec![
                    goat2_contracts::ApprovalOption {
                        decision: goat2_contracts::ApprovalDecision::Cancel,
                        label: "Cancel".into(),
                        warning: None,
                    },
                    goat2_contracts::ApprovalOption {
                        decision: goat2_contracts::ApprovalDecision::Decline,
                        label: "Decline".into(),
                        warning: None,
                    },
                    goat2_contracts::ApprovalOption {
                        decision: goat2_contracts::ApprovalDecision::Accept,
                        label: "Approve".into(),
                        warning: None,
                    },
                ];
                let item = self.item(
                    state,
                    &now_turn,
                    &native_id,
                    Some(&native_id),
                    TurnItemStatus::Waiting,
                    TurnItemBody::ApprovalRequest {
                        request_id: RequestId::from(request_id),
                        request_kind: goat2_contracts::ProviderRequestKind::Permission,
                        prompt: Some(prompt.clone()),
                        reason,
                        options: Some(options),
                        exact: false,
                    },
                );
                state.pending.insert(
                    request_id.to_owned(),
                    Pending::UiRequest {
                        kind: UiRequestKind::Approval,
                        _timeout: timeout,
                    },
                );
                self.emit(EngineEvent::RequestOpened {
                    turn_id: now_turn,
                    key: request_id.to_owned(),
                    item_id: Some(ItemId::from(native_id.as_str())),
                    kind: RequestKind::Approval,
                    summary: items::truncate(&prompt, MAX_TITLE_CHARS),
                    item: Some(Box::new(item)),
                });
            }
            ParsedUiRequest::Question {
                summary,
                mut questions,
                schema,
                primary_field,
            } => {
                let summary = self.redact_secrets(&summary);
                for q in &mut questions {
                    q.header = self.redact_secrets(&q.header);
                    q.question = self.redact_secrets(&q.question);
                    if let Some(ref mut init) = q.initial_answer {
                        *init = self.redact_secrets(init);
                    }
                    for opt in &mut q.options {
                        opt.label = self.redact_secrets(&opt.label);
                        opt.description = self.redact_secrets(&opt.description);
                        if let Some(ref mut v) = opt.value {
                            *v = self.redact_secrets(v);
                        }
                    }
                }
                let item = self.item(
                    state,
                    &now_turn,
                    &native_id,
                    Some(&native_id),
                    TurnItemStatus::Waiting,
                    TurnItemBody::UserInputRequest {
                        restart_message_eligible: Some(false),
                        request_id: RequestId::from(request_id),
                        questions,
                    },
                );
                state.pending.insert(
                    request_id.to_owned(),
                    Pending::UiRequest {
                        kind: UiRequestKind::Question {
                            schema,
                            primary_field,
                        },
                        _timeout: timeout,
                    },
                );
                self.emit(EngineEvent::RequestOpened {
                    turn_id: now_turn,
                    key: request_id.to_owned(),
                    item_id: Some(ItemId::from(native_id.as_str())),
                    kind: RequestKind::Question,
                    summary: items::truncate(&summary, MAX_TITLE_CHARS),
                    item: Some(Box::new(item)),
                });
            }
        }
    }
}
