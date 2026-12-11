//! Per-thread actor: the thread's mailbox and lane.
//!
//! One run at a time. Queue state lives in the store's fold (`queuedInputs`, `heldInputs`), so
//! a restart resumes it; the actor keeps only what dies with the process: the engine session,
//! the run slot, the Stop hold and timers.
//!
//! Follow-up semantics follow GOAT v1 (`docs/lanes/PART1.md`, PRD runtime.md):
//! - `steer` into a running turn; a steer the engine declines after admission stays queued and
//!   runs as the next turn with the same inputId (v1 `EffectWorker.ts:310-360`).
//! - `followup` waits for the next turn; `collect` merges inputs within the collect window.
//! - `interrupt` (explicit "stop and send") interrupts the turn and goes first.
//! - Stop interrupts the turn, holds the queue and stops wait-mode children; async children keep
//!   running (v1 `ChildNeedsStop.ts`, `orchestrationV2.ts:3231-3242`). The next user input or
//!   `resume_queue` releases the hold.

use std::sync::Arc;
use std::time::Instant;

use goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES;
use goat2_contracts::text::clamp_bytes;
use goat2_contracts::{
    AssistantMessagePhase, ChatAttachment, ChildReported, ChildResultStatus, ContentStreamKind,
    CreationSource, DeliveredAs, DeliveryOutcome, EngineTurnRef, FollowUpMode, InputAccepted,
    InputChanged, InputDelivered, InputId, InputKind, InputMode, InputSource, InputSteerRead,
    InputSteering, ItemCompleted, ItemId, LogEvent, MergeBackSource, MessageId, PlanId,
    QueuedInput, RequestId, RequestKind, RequestOpened, RequestOutcome, RequestResolved,
    RunAccepted, RunFinished, RunId, RunOutcome, RunStarted, ThreadCard, ThreadCursor, ThreadId,
    ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
};
use tokio::sync::{mpsc, oneshot};

use super::sched::{Priority, RunPermit};
use super::side_chat::{engine_inputs, live_answers};
use super::{ChildOutcome, Host};
use crate::api::{Reason, ReportOutcome};

/// Settles an admitted engine start when dropped (`Host::settle_start`; idempotent).
struct SettleStart(Host, u64);

impl Drop for SettleStart {
    fn drop(&mut self) {
        self.0.settle_start(self.1);
    }
}
use crate::engine::{
    EngineError, EngineEvent, EngineHandle, EngineSession, McpEndpoint, ProgramStatus,
    RequestAnswer, SessionSpec, SteerResult, TurnOutcome, TurnSettings, TurnStartResult,
};

use crate::terminal::TerminalInfo;
use crate::util::new_id;

/// True when a queued input is locally authored by a person or explicitly sent by an agent via
/// GOAT tools, and therefore allowed to carry `$skill` expansions and structured composer context.
pub(super) fn is_trusted_context_input(q: &QueuedInput) -> bool {
    matches!(q.source, InputSource::User)
        || matches!(q.created_by, Some(goat2_contracts::Actor::Agent))
}

/// A person typed this message in a GOAT client (desktop, web, phone, or another of their
/// machines' window relayed over ui_thread_control): `InputSource::User` with no agent author,
/// no sending thread and no MCP entry. Agent, MCP, child, peer (`FOREIGN_PEER_SEND` is
/// `InputSource::System`), Slack and system input never qualify.
fn is_person_composed(
    source: &InputSource,
    created_by: Option<&goat2_contracts::Actor>,
    sender_thread_id: Option<&ThreadId>,
    creation_source: Option<&CreationSource>,
) -> bool {
    matches!(source, InputSource::User)
        && matches!(created_by, None | Some(goat2_contracts::Actor::User))
        && sender_thread_id.is_none()
        && creation_source != Some(&CreationSource::Mcp)
}

/// Which inputs' composer context records (`contextRecords`) a thread admits and delivers,
/// decided once per check from the live capability walk.
///
/// A thread with context awareness takes them as before (delivered for trusted input only).
/// A thread whose only missing piece is that another of the owner's machines launched it
/// ([crate::bot::capabilities::remote_launch_is_the_only_context_boundary]) takes them from a
/// person's own message only ([is_person_composed]); everything else is refused at admission
/// with "This thread cannot receive personal context." and never delivered.
#[derive(Debug, Clone, Copy)]
pub(super) struct ContextRecordGate {
    thread: bool,
    person_only: bool,
}

impl ContextRecordGate {
    pub(super) fn of(host: &Host, id: &ThreadId) -> Self {
        let thread =
            crate::bot::capabilities::effective_thread_capabilities(host, id).context_awareness;
        let person_only = !thread
            && crate::bot::capabilities::remote_launch_is_the_only_context_boundary(host, id);
        Self {
            thread,
            person_only,
        }
    }

    /// Admission: may this input's records be accepted onto the thread at all.
    pub(super) fn admits(self, input: &NewInput) -> bool {
        self.thread
            || (self.person_only
                && !is_agent_or_mcp_input(input)
                && is_person_composed(
                    &input.from,
                    input.created_by.as_ref(),
                    input.sender_thread_id.as_ref(),
                    input.creation_source.as_ref(),
                ))
    }

    /// Delivery: do this queued input's records go into the prompt, steer and screen hints.
    pub(super) fn delivers(self, q: &QueuedInput) -> bool {
        (self.thread && is_trusted_context_input(q))
            || (self.person_only
                && is_person_composed(
                    &q.source,
                    q.created_by.as_ref(),
                    q.sender_thread_id.as_ref(),
                    q.creation_source.as_ref(),
                ))
    }
}

/// True when the queued text is its author's own words, so a `$name` in it may run a provider's
/// native skill: a local person's message, or one a local GOAT agent sent naming its own thread.
/// A peer's launch or send and an outside MCP client's message name no local sender thread, and
/// a peer's text carries host-added notes (the reporting note, the sender note), so their
/// mentions never dispatch natively; the host still injects its own skills for them.
pub(super) fn is_native_skill_author(q: &QueuedInput) -> bool {
    match q.created_by {
        Some(goat2_contracts::Actor::Agent) => q.sender_thread_id.is_some(),
        _ => matches!(q.source, InputSource::User),
    }
}

/// Effective send mode for MCP and agent-to-agent `thread.send` calls: preserves explicit
/// `Interrupt` and leaves unknown modes untouched so validation still rejects them, while
/// coercing omitted/`Followup`/`Collect` modes to `Steer`.
pub fn agent_send_mode(requested: Option<InputMode>) -> Option<InputMode> {
    match requested {
        Some(InputMode::Interrupt) => Some(InputMode::Interrupt),
        Some(InputMode::Unknown(u)) => Some(InputMode::Unknown(u)),
        _ => Some(InputMode::Steer),
    }
}

/// True when an input comes from an agent, MCP tool call, or child wake rather than a human UI
/// send or system merge-back.
fn is_agent_or_mcp_input(input: &NewInput) -> bool {
    input.created_by == Some(goat2_contracts::Actor::Agent)
        || input.creation_source == Some(goat2_contracts::CreationSource::Mcp)
        || matches!(input.from, InputSource::Child { .. })
}

#[cfg(test)]
mod agent_send_mode_tests;

#[cfg(test)]
mod native_skill_author_tests;

#[cfg(test)]
mod owner_context_mentions_tests;

fn prepare_turn_source(
    input: &mut crate::engine::EngineInput,
    original: &str,
) -> (Option<std::ops::Range<usize>>, bool) {
    let range = input
        .source_range
        .clone()
        .filter(|range| input.text.get(range.clone()) == Some(original));
    let can_dispatch = range.is_some() && input.verified_authored_range().ok().flatten().is_some();
    if !can_dispatch {
        input.authored_range = None;
        input.authored_text = None;
    }
    (range, can_dispatch)
}

pub(super) fn effective_card_plan(host: &Host, card: &ThreadCard) -> bool {
    host.inner.opts.plan_mode_enabled
        && (crate::core::is_plan_mode_card(card)
            || (card.engine.interaction_mode.is_none()
                && host
                    .inner
                    .providers
                    .instance_launch_args_is_plan_mode(&card.engine.provider_instance_id)))
}

/// Fail closed for persisted or legacy Plan cards whose selected provider cannot enforce Plan.
async fn unsupported_plan_reason(host: &Host, card: &ThreadCard) -> Option<String> {
    if !effective_card_plan(host, card) {
        return None;
    }
    let provider = &card.engine.provider_instance_id;
    let support = host
        .inner
        .providers
        .instance_plan_mode(host, provider, host.inner.opts.plan_mode_enabled)
        .await;
    // The probe can outlive a thread or provider configuration change. Never use
    // the result to start work with the card that was read before that wait.
    let Some(current) = host.inner.store.card(&card.id) else {
        return Some("thread disappeared while checking Plan mode; retry the input".into());
    };
    if current.engine != card.engine || !effective_card_plan(host, &current) {
        return Some(
            "thread configuration changed while checking Plan mode; retry the input".into(),
        );
    }
    let support_now = host
        .inner
        .providers
        .instance_plan_mode_now(provider, host.inner.opts.plan_mode_enabled);
    if support.supported && !support_now.supported {
        return Some(
            "provider configuration changed while checking Plan mode; retry the input".into(),
        );
    }
    (!support.supported).then(|| {
        format!(
            "plan_mode_unsupported: Provider {provider} cannot enforce Plan mode: {}",
            support
                .reason
                .as_deref()
                .unwrap_or("Plan mode is unsupported")
        )
    })
}

/// Actor handlers must never wait for a provider process: commands may hold the global
/// command lock while waiting for this mailbox. Probe elsewhere and fail closed here.
fn unsupported_plan_reason_now(host: &Host, card: &ThreadCard) -> Option<String> {
    if !effective_card_plan(host, card) {
        return None;
    }
    let provider = &card.engine.provider_instance_id;
    let support = host
        .inner
        .providers
        .instance_plan_mode_now(provider, host.inner.opts.plan_mode_enabled);
    (!support.supported).then(|| {
        format!(
            "plan_mode_unsupported: Provider {provider} cannot enforce Plan mode: {}",
            support
                .reason
                .as_deref()
                .unwrap_or("Plan mode is unsupported")
        )
    })
}

fn ensure_compact_output_writable(meta: &mut goat2_contracts::CompactToolOutput) {
    goat2_contracts::tool_output_meta::fit_compact_tool_output(meta);
}

/// Recomputes the live [SessionCapabilityMask] for a running engine session from current host
/// settings, relay/app-engine attachment, provider code-mode setting, sandbox probe, and MCP
/// surface listing.
pub fn compute_live_capability_mask(
    host: &Host,
    has_goat_tools: bool,
    screen_capable_driver: bool,
    phone_device_access: bool,
    provider_instance_id: &str,
    fallback_driver_kind: &str,
    settings: &goat2_contracts::HostSettings,
) -> crate::skills::builtin::SessionCapabilityMask {
    let disabled_set: std::collections::HashSet<&str> = settings
        .disabled_built_in_skills
        .iter()
        .map(String::as_str)
        .collect();
    let screen_base = has_goat_tools && screen_capable_driver && crate::mcp::listed("screen.run");
    let screen_capable = screen_base && !disabled_set.contains("screen-code");
    // Same policy as session start (permit.rs) and the tab gate, agent browser access included.
    let tabs_ready = host.inner.screen.tab_port().tabs_ready();
    let browser_capable = permit::browser_skill_available(screen_base, tabs_ready, settings);
    let computer_use_enabled = screen_base
        && host.inner.opts.app_engine.is_some()
        && settings.computer_use_enabled
        && !disabled_set.contains("computer-use");
    let phone_use_enabled =
        screen_capable && phone_device_access && !disabled_set.contains("phone-use");
    let provider_entry = host.inner.providers.instance(provider_instance_id);
    let resolved_driver = provider_entry
        .as_ref()
        .map(|i| i.driver.as_str())
        .unwrap_or(fallback_driver_kind);
    let provider_code_mode = provider_entry
        .as_ref()
        .map(|i| crate::providers::settings::code_mode_of(&i.config))
        .unwrap_or(goat2_contracts::ProviderCodeMode::Auto);
    let code_mode_listed = has_goat_tools
        && crate::mcp::listed("code.run")
        && provider_code_mode != goat2_contracts::ProviderCodeMode::Off
        && host.inner.screen.sandbox_probe().gate_reason().is_none()
        && crate::mcp::code_mode::static_native_code_mode(resolved_driver) == Some(false)
        && !disabled_set.contains("code-mode");
    crate::skills::builtin::SessionCapabilityMask {
        screen_capable,
        browser_capable,
        computer_use_enabled,
        code_mode_listed,
        phone_use_enabled,
    }
}

/// True when phone use is configured for `thread`: a phone engine is attached and device support
/// plus agent device access are on for the thread's project. This is configuration availability for
/// the resident `<phone_use>` block; transient state (emergency stop, device host down, media stop)
/// is still refused per call by `HostPhoneAccessPolicy::check_readiness`.
pub(crate) async fn phone_device_access(host: &Host, thread: &ThreadId) -> bool {
    if host.inner.opts.phone_engine.is_none() {
        return false;
    }
    let project_id = host
        .inner
        .store
        .card(thread)
        .and_then(|card| card.project_id.as_ref().map(|pid| pid.as_str().to_owned()));
    host.inner
        .screen
        .devices()
        .agent_access_allowed_for(project_id.as_deref())
        .await
}

pub(super) fn redact_approval_item(host: &Host, item: &mut goat2_contracts::TurnItem) {
    let values = host.inner.secrets.approval_values();
    let scrub_live_and_pattern = |text: &str| -> String {
        let without_live = values.redact(text);
        crate::secrets::redact::redact_text(&without_live)
    };
    match &mut item.body {
        TurnItemBody::ApprovalRequest {
            prompt,
            reason,
            options,
            ..
        } => {
            if let Some(title) = &mut item.title {
                *title = values.redact(title);
            }
            if let Some(prompt) = prompt {
                *prompt = values.redact(prompt);
            }
            if let Some(reason) = reason {
                *reason = values.redact(reason);
            }
            if let Some(options) = options {
                for option in options {
                    option.label = values.redact(&option.label);
                    if let Some(warning) = &mut option.warning {
                        *warning = values.redact(warning);
                    }
                }
            }
        }
        TurnItemBody::DynamicTool {
            tool_name,
            input,
            tool_summary,
            output_meta,
            ..
        } => {
            let is_screen = goat2_contracts::is_screen_tool_call(tool_name.as_deref(), input);
            if is_screen {
                if let Some(title) = item.title.as_deref()
                    && scrub_live_and_pattern(title) != title
                {
                    item.title = Some("Screen tool".to_owned());
                }
                let mut drop_empty_meta = false;
                if let Some(meta) = output_meta.as_deref_mut() {
                    if let Some(sr) = meta.screen_run.as_mut() {
                        if let Some(title) = sr.title.as_deref()
                            && scrub_live_and_pattern(title) != title
                        {
                            sr.title = None;
                            item.title = Some("Screen tool".to_owned());
                        }
                        if let Some(targets) = sr.targets.as_mut() {
                            targets.retain(|t| {
                                scrub_live_and_pattern(&t.label) == t.label
                                    && t.bundle_id
                                        .as_deref()
                                        .is_none_or(|b| scrub_live_and_pattern(b) == b)
                            });
                            if targets.is_empty() {
                                sr.targets = None;
                            }
                        }
                        if let Some(calls) = sr.calls.as_mut() {
                            for call in calls {
                                if call.subject.as_ref().is_some_and(|subject| {
                                    scrub_live_and_pattern(&subject.label) != subject.label
                                }) {
                                    call.subject = None;
                                }
                                if call
                                    .error_code
                                    .as_ref()
                                    .is_some_and(|code| scrub_live_and_pattern(code) != *code)
                                {
                                    call.error_code = None;
                                }
                            }
                        }
                        meta.screen_run = goat2_contracts::sanitize_screen_run_meta(sr);
                        *tool_summary = meta
                            .screen_run
                            .as_ref()
                            .and_then(goat2_contracts::format_screen_run_summary);
                        if meta.screen_run.is_none() {
                            drop_empty_meta = true;
                        }
                    } else if let Some(summary) = tool_summary.as_deref()
                        && scrub_live_and_pattern(summary) != summary
                    {
                        *tool_summary = None;
                    }
                    ensure_compact_output_writable(meta);
                } else if let Some(summary) = tool_summary.as_deref()
                    && scrub_live_and_pattern(summary) != summary
                {
                    *tool_summary = None;
                }
                if drop_empty_meta {
                    *output_meta = None;
                }
                if let Some(summary) = tool_summary.as_deref()
                    && scrub_live_and_pattern(summary) != summary
                {
                    *tool_summary = None;
                }
            } else {
                if let Some(title) = item.title.as_mut() {
                    *title = scrub_live_and_pattern(title);
                }
                if let Some(summary) = tool_summary.as_mut() {
                    *summary = scrub_live_and_pattern(summary);
                }
                if let Some(meta) = output_meta.as_deref_mut() {
                    if let Some(calls) = meta.inner_calls.as_mut() {
                        for call in calls.iter_mut() {
                            if let Some(args) = call.args_summary.as_mut() {
                                *args = scrub_live_and_pattern(args);
                            }
                            if let Some(sum) = call.summary.as_mut() {
                                *sum = scrub_live_and_pattern(sum);
                            }
                        }
                    }
                    if let Some(sr) = meta.screen_run.as_mut() {
                        if let Some(title) = sr.title.as_deref()
                            && scrub_live_and_pattern(title) != title
                        {
                            sr.title = None;
                        }
                        if let Some(targets) = sr.targets.as_mut() {
                            targets.retain(|t| {
                                scrub_live_and_pattern(&t.label) == t.label
                                    && t.bundle_id
                                        .as_deref()
                                        .is_none_or(|b| scrub_live_and_pattern(b) == b)
                            });
                            if targets.is_empty() {
                                sr.targets = None;
                            }
                        }
                        if let Some(calls) = sr.calls.as_mut() {
                            for call in calls {
                                if call.subject.as_ref().is_some_and(|subject| {
                                    scrub_live_and_pattern(&subject.label) != subject.label
                                }) {
                                    call.subject = None;
                                }
                                if call
                                    .error_code
                                    .as_ref()
                                    .is_some_and(|code| scrub_live_and_pattern(code) != *code)
                                {
                                    call.error_code = None;
                                }
                            }
                        }
                        meta.screen_run = goat2_contracts::sanitize_screen_run_meta(sr);
                    }
                    ensure_compact_output_writable(meta);
                }
            }
        }
        _ => {
            if let Some(title) = &mut item.title {
                *title = values.redact(title);
            }
        }
    }
}

/// A tool's output with every live MCP secret value removed (the values the shared ruleset cannot
/// recognise: approval_values), before the store keeps it in the item's blob (owner 2026-12-01). A
/// dynamic tool's strings and keys are each redacted, so its JSON stays valid.
pub(super) fn redact_tool_output_values(host: &Host, body: &mut TurnItemBody) {
    let values = host.inner.secrets.approval_values();
    match body {
        TurnItemBody::CommandExecution {
            output: Some(output),
            ..
        } => *output = values.redact(output),
        TurnItemBody::DynamicTool {
            output: Some(output),
            ..
        } => redact_json_values(values, output),
        TurnItemBody::FileChange {
            patch, diff_str, ..
        } if !values.is_empty() => {
            if let Some(patch) = patch {
                *patch =
                    goat2_thread_store::scrub_unified_patch_with(patch, |text| values.redact(text));
            }
            if let Some(diff_str) = diff_str {
                *diff_str = goat2_thread_store::scrub_unified_patch_with(diff_str, |text| {
                    values.redact(text)
                });
            }
        }
        TurnItemBody::Handoff {
            summary: Some(summary),
            ..
        } => *summary = values.redact(summary),
        _ => {}
    }
}

fn redact_json_values(
    values: &crate::secrets::approval_values::ApprovalValues,
    value: &mut serde_json::Value,
) {
    use serde_json::Value;
    match value {
        Value::String(s) => *s = values.redact(s),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| redact_json_values(values, item)),
        Value::Object(map) => {
            for (key, mut v) in std::mem::take(map) {
                redact_json_values(values, &mut v);
                let mut key = values.redact(&key);
                // Two keys redacted alike stay two entries.
                if map.contains_key(&key) {
                    key = (2..)
                        .map(|n| format!("{key} {n}"))
                        .find(|k| !map.contains_key(k))
                        .expect("a free key");
                }
                map.insert(key, v);
            }
        }
        _ => {}
    }
}

/// Whether a live MCP secret value occurs in any string or key of a tool's output.
pub(super) fn json_values_occur(
    values: &crate::secrets::approval_values::ApprovalValues,
    value: &serde_json::Value,
) -> bool {
    use serde_json::Value;
    match value {
        Value::String(s) => values.occurs_in(s),
        Value::Array(items) => items.iter().any(|item| json_values_occur(values, item)),
        Value::Object(map) => map
            .iter()
            .any(|(key, v)| values.occurs_in(key) || json_values_occur(values, v)),
        _ => false,
    }
}

/// [redact_json_values] into a new value, the original left as it is (the host keeps a cut
/// output's original for its reseal).
pub(super) fn json_values_redacted(
    values: &crate::secrets::approval_values::ApprovalValues,
    value: &serde_json::Value,
) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(s) => Value::String(values.redact(s)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| json_values_redacted(values, item))
                .collect(),
        ),
        Value::Object(source) => {
            let mut map = serde_json::Map::new();
            for (key, v) in source {
                let v = json_values_redacted(values, v);
                let mut key = values.redact(key);
                // Two keys redacted alike stay two entries.
                if map.contains_key(&key) {
                    key = (2..)
                        .map(|n| format!("{key} {n}"))
                        .find(|k| !map.contains_key(k))
                        .expect("a free key");
                }
                map.insert(key, v);
            }
            Value::Object(map)
        }
        other => other.clone(),
    }
}

#[cfg(test)]
mod screen_driver_tests;

/// A new input for a thread.
#[derive(Debug, Clone)]
pub struct NewInput {
    pub caller_run: Option<super::commands::CallerRun>,
    pub from: InputSource,
    /// Authenticated caller attribution (`Actor::Agent` for MCP/inter-agent sends, `None` for
    /// user UI sends; persisted in `InputAccepted` and folded into `QueuedInput`).
    pub created_by: Option<goat2_contracts::Actor>,
    /// Calling thread id when an agent sent this message via GOAT tools.
    pub sender_thread_id: Option<ThreadId>,
    /// How the message entered GOAT (`CreationSource::Mcp`, etc.).
    pub creation_source: Option<CreationSource>,
    pub text: String,
    pub attachments: Vec<ChatAttachment>,
    pub context_records: Vec<goat2_contracts::ComposerContextRecord>,
    /// `None` = the thread's follow-up mode.
    pub mode: Option<InputMode>,
    pub client_request_id: String,
    pub kind: Option<InputKind>,
    pub source: Option<MergeBackSource>,
    pub request_hash: Option<String>,
    /// The durable lower boundary of the target incarnation for checked admission.
    pub target_boundary: Option<ThreadCursor>,
    /// `send_input.modelOverride`, admitted by the command (bot model policy).
    pub model_override: Option<Box<goat2_contracts::ReplyModelOverride>>,
}

/// Why an actor refused a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: Reason,
    pub message: String,
    /// Set only by [Refusal::passing]: a refusal of a passing condition, given before the
    /// request wrote or sent anything, that the command dedupe lets a repeat run again
    /// (`core::commands::Refused`). A refusal made with [Refusal::new] is replayed.
    pub passing: bool,
}

impl Refusal {
    pub fn new(code: Reason, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            passing: false,
        }
    }

    /// A refusal of a passing condition (the terminal UI holds the thread, a service is
    /// momentarily unavailable), given before anything was written or sent. Use it only where
    /// both hold: the command dedupe then runs a repeat again instead of replaying it.
    pub fn passing(code: Reason, message: impl Into<String>) -> Self {
        Self {
            passing: true,
            ..Self::new(code, message)
        }
    }
}

pub type Reply<T> = oneshot::Sender<Result<T, Refusal>>;

/// Answer to an accepted input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputAck {
    pub input_id: InputId,
    pub run_id: Option<RunId>,
}

/// Queue edits (`input.changed`).
#[derive(Debug, Clone)]
pub enum QueueEdit {
    Edit { input_id: InputId, text: String },
    Cancel { input_id: InputId },
    Reorder { input_ids: Vec<InputId> },
    PromoteToSteer { input_id: InputId },
}

/// A person's answer to an open request.
#[derive(Debug, Clone)]
pub struct Resolution {
    pub request_id: RequestId,
    pub outcome: RequestOutcome,
    pub option_id: Option<String>,
    pub text: Option<String>,
    pub answers: Option<serde_json::Map<String, serde_json::Value>>,
    /// Who answered, for an agent's own ask (None = the person in the app).
    pub answered_by: Option<String>,
}

/// The host's one-use delivery after a person approves a pending escalation.
pub struct ApprovedDelivery {
    pub input: NewInput,
    pub pending: Box<crate::bot::escalation::Pending>,
    pub grant: crate::bot::escalation::Grant,
}

/// Result of `task.cancel` on an actor across running, starting, slot-wait, preparing, and idle phases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelTaskOutcome {
    pub cancelled: bool,
    pub status: &'static str,
    pub stopped_run_id: Option<RunId>,
}

/// The reason and approval details of the workspace refusal a person saw.
type ObservedRefusal = (
    Option<goat2_contracts::PreparationFailureReason>,
    Option<goat2_contracts::SetupScriptApproval>,
);

pub enum Msg {
    /// A message sent inside an MCP call of the Pool's main bot (GOAT2_POOL=1, [crate::core::commands::ask]
    /// wraps it): handled inside that call's brain deadline, and dropped unanswered (the asker then
    /// refuses it as fenced) when it is dequeued after the deadline.
    Fenced(goat2_host_ports::brain_deadline::BrainDeadline, Box<Msg>),
    /// A message of another machine's write ([goat2_host_ports::remote_symmetry::with_call_ceiling]
    /// wraps it): refused unhandled when the thread's live runtime mode is above the ceiling.
    Ceiling(goat2_contracts::RuntimeMode, Box<Msg>),
    AcquireForkHead {
        id: String,
        expected_engine_ref: goat2_contracts::EngineRef,
        expected_seq: u64,
        reply: Reply<()>,
    },
    ReleaseForkHead {
        id: String,
    },
    Input(NewInput, Reply<InputAck>),
    /// Like [`Msg::Input`], enforcing `runtime_mode_ceiling` atomically against the target card's
    /// live `runtime_mode` under the card's write lock at admission time.
    InputWithCeiling(NewInput, goat2_contracts::RuntimeMode, Reply<InputAck>),
    /// Internal delivery of a specific person-approved message.
    ApprovedInput(Box<ApprovedDelivery>, Reply<InputAck>),
    /// Like [`Msg::Resolve`], refused when the thread's live `runtime_mode` is above the ceiling:
    /// checked here, so a runtime-mode change ([`Msg::ChangeThread`]) cannot race it
    /// (`thread.resend`).
    ResolveWithCeiling(Resolution, goat2_contracts::RuntimeMode, Reply<()>),
    /// Host-only settlement after a person has decided a pending escalation.
    ResolveEscalation(Resolution, Reply<()>),
    TracedInput(NewInput, Reply<InputAck>, crate::send_trace::SendTrace),
    /// A host-internal wake (a lost child result found at restart): queued like a child's
    /// report, also while the session's terminal UI holds the thread, so it is never lost.
    Wake(NewInput, Reply<InputAck>),
    CancelWatchWakes(Vec<String>, Reply<()>),
    OpenTui((u16, u16), Reply<TerminalInfo>),
    /// A terminal of this host may have finished, or the hold's fallback re-check is due: queued
    /// work waiting for the session's terminal UI tries again.
    TuiReleased,
    /// G16: move this started thread to another provider instance through a context handoff
    /// (the caller checked [super::commands::provider_switch]). Regular threads support idle,
    /// consecutive and active-run switches (an active run is interrupted first) and apply any
    /// accompanying runtime/follow-up mode atomically; bot threads (`defer_if_busy`) defer a
    /// switch made while busy until the active run finishes (see [Actor::switch_provider]).
    SwitchProvider {
        selection: goat2_contracts::ModelSelection,
        defer_if_busy: bool,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
        reply: Reply<()>,
    },
    /// A bot provider reconciliation decided outside the command lock: switches (deferring while
    /// busy, as [Msg::SwitchProvider] with `defer_if_busy`) only if, when it reaches the mailbox,
    /// the host is not shutting down, the bot still owns this thread with `expected_profile` as
    /// its default, the thread still runs `expected`, and the target provider is still usable.
    ReconcileBotProvider {
        bot_id: goat2_contracts::BotId,
        selection: goat2_contracts::ModelSelection,
        expected_profile: goat2_contracts::ModelSelection,
        expected: goat2_contracts::ModelSelection,
        reply: Reply<()>,
    },
    /// P5-W A4: stop a warm idle engine session before restoring or rebinding a worktree so the
    /// next turn never runs inside an old or deleted folder. Refused if the thread is not idle.
    StopIdleForWorkspace(Option<u64>, Reply<()>),
    /// Interrupt any active run, hold queued follow-ups, and tear down the live engine process so
    /// a provider sign-out cannot race with an in-flight token refresh.
    StopForProviderLogout(oneshot::Sender<bool>),
    StopForProviderAuthChange {
        mode: goat2_host_engines::AuthStopMode,
        reply: oneshot::Sender<bool>,
    },
    StopForCapabilityChange(String, Reply<()>),
    /// One run, fenced ([Host::interrupt_thread] or internal cascading `stop_agents`):
    /// interrupts the active run when it is `run_id` (or any active run when `run_id` is none);
    /// with `cascade` = false (MCP `thread.interrupt`), wait-mode children are released rather than
    /// stopped; with `hold` the queue is held as a Stop holds it.
    Interrupt {
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        cascade: bool,
        reply: Reply<crate::api::InterruptOutcome>,
    },
    StopStalled {
        run_id: RunId,
        last_activity_at: String,
        reply: Reply<Option<RunId>>,
    },
    /// Like [`Msg::Interrupt`], enforcing `ceiling` against the target card's live `runtime_mode`
    /// inside the target actor before interrupting.
    InterruptWithCeiling {
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        ceiling: goat2_contracts::RuntimeMode,
        reply: Reply<crate::api::InterruptOutcome>,
    },
    /// Direct non-chat 1-click thread goal control (Resume / Pause / Clear).
    GoalControl {
        action: goat2_contracts::GoalControlAction,
        reply: Reply<goat2_contracts::GoalControlResult>,
    },
    /// `hold`: the Stop button (holds the queue). Without hold: `thread.stop` from a parent.
    Stop {
        hold: bool,
        reply: Option<Reply<Option<RunId>>>,
    },
    /// Internal cascading stop from `stop_agents`: stops the thread and propagates `hold`
    /// atomically to every nested wait-mode descendant without marking `StoppedBy::Person`.
    StopCascade {
        hold: bool,
    },
    /// `task.cancel`: cancels running, starting, slot-waiting, preparing, or unheld queued work,
    /// preserving wait-child cascade and recording `reason` on `run.finished`.
    CancelTask {
        reason: Option<String>,
        /// Recorded as `run.finished` `stoppedBy` on a running run; a typed host cancel
        /// (`tools_changed`) also holds the queue, like a Stop. None for MCP `task.cancel`.
        stopped_by: Option<goat2_contracts::StoppedBy>,
        /// Hold the queue without a stopper too (`thread.interrupt` stopCascade).
        hold: bool,
        reply: Reply<CancelTaskOutcome>,
    },
    ResumeQueue(Reply<()>),
    /// `queued_run.start`: start this queued input now, alone, while the thread is stopped.
    /// Answered with the run once its run.started is written, or with none when the start waits
    /// or does not happen ([Actor::answer_queued_start]).
    StartQueued(InputId, Reply<Option<RunId>>),
    Resolve(Resolution, Reply<()>),
    Queue(QueueEdit, Reply<()>),
    /// A thread action (settle, snooze, ...) decided against the actor's own run state
    /// (`crate::thread_actions`).
    Organize(
        crate::thread_actions::OrganizeOp,
        Reply<goat2_contracts::ThreadCard>,
    ),
    /// Like [`Msg::Organize`], enforcing `ceiling` atomically against the target card's live
    /// `runtime_mode` under the card's write lock.
    OrganizeWithCeiling(
        crate::thread_actions::OrganizeOp,
        goat2_contracts::RuntimeMode,
        Reply<goat2_contracts::ThreadCard>,
    ),
    /// Serializes a `ThreadChanged` update that changes `runtime_mode` through the target thread
    /// actor so it cannot race with an in-flight `InterruptWithCeiling` / `InputWithCeiling` /
    /// `OrganizeWithCeiling`.
    ChangeThread(Box<goat2_contracts::ThreadChanged>, Reply<()>),
    /// Promote a child thread by detaching it from its parent into a top-level thread.
    Promote(Reply<goat2_contracts::ThreadCard>),
    /// The thread's own agent settles it during its turn: arm a settle for when `run_id` ends
    /// (v1 ThreadManagementService.ts:1661-1673). Answers false when that run is not active.
    ArmSettleAfter {
        run_id: RunId,
        reply: Reply<bool>,
    },
    /// The thread is being deleted (v1 ThreadDeletion.ts:57-88): its run ends, its engine stops,
    /// and from here the actor refuses everything (the store delete follows, [Host::delete_thread]).
    Delete(Reply<()>),
    /// After [Msg::Delete]: the store delete is done (or failed) and the host forgets this actor;
    /// it ends once no engine start is still to be answered.
    Forget,
    ChildResult {
        outcome: ChildOutcome,
        delivered_in_wait: bool,
    },
    Permit(RunPermit),
    DiskPermit {
        generation: u64,
        permit: RunPermit,
        inputs: Vec<InputId>,
        cwd: String,
        fresh: bool,
    },
    DiskStartSlot {
        pgen: u64,
        inputs: Vec<InputId>,
        cwd: String,
        fresh: bool,
        reply: tokio::sync::oneshot::Sender<bool>,
    },
    OverflowDuringStart {
        pgen: u64,
    },
    PlanPermit {
        generation: u64,
        permit: RunPermit,
        engine: goat2_contracts::EngineConfig,
        reason: Option<String>,
    },
    Started {
        pgen: u64,
        /// The host's record of this start (`Host::admit_start`), settled when it is handled.
        start: u64,
        /// The effective workspace cwd this engine session was launched in.
        cwd: String,
        result: Result<EngineHandle, String>,
        /// The instance's usage epoch read before its settings were (rate limits from a
        /// session started under older settings or another account are dropped).
        usage_epoch: u64,
        /// Capability metadata captured at engine launch for mid-thread delta injection.
        capabilities: StartedSessionCapabilities,
        /// Approval-redaction guards for resolved external MCP server secrets; transferred into
        /// [Session] on success and dropped immediately on any failed, cancelled, or fenced start.
        approval_guards: Vec<crate::secrets::approval_values::ApprovalValueRegistration>,
        /// Frozen session-start L1 `<goat_memory>` snapshot (Memory v2 §4.1, Invariant #6).
        frozen_l1: Option<crate::memory::context::FrozenL1Context>,
        /// Restored session memory state when resuming an existing `EngineRef` after idle stop /
        /// restart (preserves `l1_hash`, `recalled_chunks`, and `provided_receipt_recorded`).
        resumed_memory_state: Option<crate::memory::context::PersistedSessionMemoryState>,
        /// P0-01.8: the memory policy `frozen_l1` was built under (see [Session::memory_policy]).
        memory_policy: Option<MemoryPolicy>,
        /// P0-01.8: the session's instructions built without `<goat_memory>` (Some only with
        /// `frozen_l1`; see [Session::memory_free_instructions]).
        memory_free_instructions: Option<crate::engine::Instructions>,
    },
    Engine {
        pgen: u64,
        event: EngineEvent,
    },
    Tick,
    /// The restore of a missing worktree the thread's start asked for ended: the notice for the
    /// thread, or why it could not be restored ([Actor::restore_missing_worktree]).
    WorkspaceRecreated(Result<String, String>),
    /// The workspace preparation task finished (P5-W). Carries the attempt's generation: a
    /// stopped attempt that ends after a Retry started another is ignored.
    Prepared(
        u64,
        Result<crate::worktree::prepare::Prepared, crate::worktree::prepare::PreparationFailure>,
    ),
    /// The running preparation made its worktree (before the setup script): record it.
    PreparationCreated(u64, crate::worktree::prepare::CreatedCheckout),
    /// Runs a closure on the actor (unit tests of the preparation fence).
    #[cfg(test)]
    #[allow(private_interfaces)]
    InspectPreparation(Box<dyn FnOnce(&mut Actor) + Send>),
    /// `retry_thread`: prepare a failed workspace again, without a new message.
    RetryPreparation(bool, Option<RunId>, Reply<()>),
    /// `approve_worktree_script`: approve the shown setup script or hook (run, digest), then retry.
    ApproveWorktreeScript(RunId, String, Reply<()>),
    IdleCheck(u64),
    /// The run's wait on its model is due a look ([super::provider_wait]).
    ProviderWaitCheck,
    /// Timer-driven auto-resume for a usage-limited thread after its `reset_at` has passed.
    AutoResumeUsageLimited {
        request_id: RequestId,
        /// The request's stored `expires_at` the timer saw (None: written without one).
        reset_at: Option<String>,
        reply: oneshot::Sender<AutoResumeOutcome>,
    },
    /// [Host::restart_stale_sessions]: stop this thread's engine session if it is idle (no run,
    /// no start in flight) and runs a program that changed since it started, under the idle
    /// stop's conditions (see [Actor::stale_session_restartable]). Answers whether it stopped.
    RestartIfStale(Reply<bool>),
    /// The auto-settle sweep settled this thread: stop its idle engine session as a settle does
    /// (v1 dispatches `thread.settle` for an automatic settlement, which detaches the provider
    /// sessions, ThreadSettlementService.ts:505, Orchestrator.ts:2884-2888).
    Settled,
    MemoryLimit {
        pgen: u64,
        bytes: u64,
    },
    /// P0-01.8: memory went off, or this thread's memory ceiling changed, and that change has
    /// committed: withdraw the live session's memory if its policy no longer holds
    /// ([crate::core::memory_withdraw]).
    WithdrawMemory,
    /// Unconditionally withdraw any injected memory from the live session, fence any in-flight
    /// start, and reply once withdrawal has completed (used by `reset_bot_memory`).
    ForceWithdrawMemory {
        reply: oneshot::Sender<Result<bool, String>>,
    },
    /// Reset the thread or bot conversation's active provider context window (`/clear` / Bot Session Reset).
    ClearSession {
        reason: goat2_contracts::SessionClearReason,
        reply: oneshot::Sender<Result<goat2_contracts::SessionClearedResult, Refusal>>,
    },
    /// P0-01.8: the withdrawal of session `pgen` failed or timed out: stop that session.
    MemoryWithdrawalFailed {
        pgen: u64,
    },
}

impl std::fmt::Debug for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Msg::AcquireForkHead { .. } => "acquire_fork_head",
            Msg::ReleaseForkHead { .. } => "release_fork_head",
            Msg::Input(..)
            | Msg::InputWithCeiling(..)
            | Msg::ApprovedInput(..)
            | Msg::TracedInput(..) => "input",
            Msg::Fenced(_, inner) => return std::fmt::Debug::fmt(inner.as_ref(), f),
            Msg::Ceiling(_, inner) => return std::fmt::Debug::fmt(inner.as_ref(), f),
            Msg::Wake(..) => "wake",
            Msg::CancelWatchWakes(..) => "cancel_watch_wakes",
            Msg::OpenTui(..) => "open_tui",
            Msg::TuiReleased => "tui_released",
            Msg::SwitchProvider { .. } => "switch_provider",
            Msg::ReconcileBotProvider { .. } => "reconcile_bot_provider",
            Msg::Stop { .. } | Msg::StopCascade { .. } | Msg::StopStalled { .. } => "stop",
            Msg::GoalControl { .. } => "goal_control",
            Msg::CancelTask { .. } => "cancel_task",
            Msg::Interrupt { .. } | Msg::InterruptWithCeiling { .. } => "interrupt",
            Msg::ResumeQueue(_) => "resume_queue",
            Msg::StartQueued(..) => "start_queued",
            Msg::Resolve(..) | Msg::ResolveEscalation(..) => "resolve",
            Msg::ResolveWithCeiling(..) => "resolve",
            Msg::Queue(..) => "queue",
            Msg::Organize(..) | Msg::OrganizeWithCeiling(..) => "organize",
            Msg::ChangeThread(..) => "change_thread",
            Msg::Promote(..) => "promote",
            Msg::ArmSettleAfter { .. } => "arm_settle_after",
            Msg::Delete(_) => "delete",
            Msg::Forget => "forget",
            Msg::ChildResult { .. } => "child_result",
            Msg::Permit(_) => "permit",
            Msg::DiskPermit { .. } => "disk_permit",
            Msg::DiskStartSlot { .. } => "disk_start_slot",
            Msg::OverflowDuringStart { .. } => "overflow_during_start",
            Msg::PlanPermit { .. } => "plan_permit",
            Msg::Started { .. } => "started",
            Msg::Engine { .. } => "engine",
            Msg::Tick => "tick",
            Msg::WorkspaceRecreated(_) => "workspace_recreated",
            Msg::Prepared(..) => "prepared",
            Msg::PreparationCreated(..) => "preparation_created",
            #[cfg(test)]
            Msg::InspectPreparation(_) => "inspect_preparation",
            Msg::RetryPreparation(_, _, _) => "retry_preparation",
            Msg::ApproveWorktreeScript(..) => "approve_worktree_script",
            Msg::IdleCheck(_) => "idle_check",
            Msg::ProviderWaitCheck => "provider_wait_check",
            Msg::AutoResumeUsageLimited { .. } => "auto_resume_usage_limited",
            Msg::RestartIfStale(_) => "restart_if_stale",
            Msg::StopIdleForWorkspace(_, _) => "stop_idle_for_workspace",
            Msg::StopForProviderLogout(_) => "stop_for_provider_logout",
            Msg::StopForProviderAuthChange { .. } => "stop_for_provider_auth_change",
            Msg::StopForCapabilityChange(..) => "stop_for_capability_change",
            Msg::Settled => "settled",
            Msg::MemoryLimit { .. } => "memory_limit",
            Msg::WithdrawMemory => "withdraw_memory",
            Msg::ForceWithdrawMemory { .. } => "force_withdraw_memory",
            Msg::ClearSession { .. } => "clear_session",
            Msg::MemoryWithdrawalFailed { .. } => "memory_withdrawal_failed",
        })
    }
}

/// Keeps source admission paused until the native fork has finished or its caller is cancelled.
pub(crate) struct ForkHeadGuard {
    tx: mpsc::UnboundedSender<Msg>,
    id: String,
}

impl Drop for ForkHeadGuard {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::ReleaseForkHead {
            id: self.id.clone(),
        });
    }
}

pub(crate) async fn acquire_fork_head(
    tx: mpsc::UnboundedSender<Msg>,
    expected_engine_ref: goat2_contracts::EngineRef,
    expected_seq: u64,
) -> Result<ForkHeadGuard, Refusal> {
    let guard = ForkHeadGuard {
        tx,
        id: new_id("fork_hold"),
    };
    let (reply, received) = oneshot::channel();
    guard
        .tx
        .send(Msg::AcquireForkHead {
            id: guard.id.clone(),
            expected_engine_ref,
            expected_seq,
            reply,
        })
        .map_err(|_| Refusal::new(Reason::NotAvailable, "source actor unavailable"))?;
    received
        .await
        .map_err(|_| Refusal::new(Reason::NotAvailable, "source actor unavailable"))??;
    Ok(guard)
}

/// Poll a turn-start future once synchronously so engines submit their start command before
/// yielding, then watch `stopped_during_start` / `start_stop_notify` and re-send
/// `session.interrupt("")` if Stop raced between `begin_start_dispatch` and first poll.
async fn await_start_with_stop_watch(
    session: &dyn EngineSession,
    stopped_during_start: &std::sync::atomic::AtomicBool,
    start_stop_notify: &tokio::sync::Notify,
    start_fut: impl std::future::Future<Output = TurnStartResult>,
) -> TurnStartResult {
    tokio::pin!(start_fut);
    let first_poll = std::future::poll_fn(|cx| {
        std::task::Poll::Ready(std::future::Future::poll(start_fut.as_mut(), cx))
    })
    .await;
    match first_poll {
        std::task::Poll::Ready(res) => res,
        std::task::Poll::Pending => {
            let mut reinterrupted = false;
            if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                reinterrupted = true;
                let _ = session.interrupt("").await;
            }
            loop {
                if reinterrupted {
                    break start_fut.await;
                }
                let notified = start_stop_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                    reinterrupted = true;
                    let _ = session.interrupt("").await;
                    continue;
                }
                tokio::select! {
                    res = &mut start_fut => break res,
                    () = &mut notified => {
                        if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                            reinterrupted = true;
                            let _ = session.interrupt("").await;
                        }
                    }
                }
            }
        }
    }
}

/// What keeps a started thread from moving to another provider now (the store's
/// `provider.switched` rules, C5-24 / lane A), as the person reads it; None when it can move.
/// `runless`: also the open runless engine requests (checked after the old session ended, which
/// closes its own).
pub fn switch_blocker(fold: &goat2_contracts::Fold, runless: bool) -> Option<&'static str> {
    if fold.active_run_id.is_some()
        || !fold.pending_steers.is_empty()
        || !fold.starting_input_ids.is_empty()
    {
        return Some("The thread is running; switch providers once it is idle.");
    }
    if !fold.held_inputs.is_empty()
        || fold
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend)
    {
        return Some("Resend or drop the unconfirmed message before switching providers.");
    }
    if runless
        && fold.open_requests.iter().any(|r| {
            r.run_id.is_none()
                && !matches!(r.kind, RequestKind::Resend | RequestKind::UsageLimit)
                && !matches!(r.origin, Some(goat2_contracts::RequestOrigin::Agent))
        })
    {
        return Some("Answer the open request before switching providers.");
    }
    None
}

fn portable_fork_input(
    store: &dyn crate::store::ThreadStore,
    target: &ThreadId,
    lineage: &goat2_contracts::ForkedFrom,
) -> Result<Option<crate::engine::EngineInput>, String> {
    let target_lines =
        super::fork::source::read_source_lines(store, target).map_err(|err| err.message.clone())?;
    let created = target_lines
        .first()
        .filter(|line| line.seq == 1)
        .and_then(|line| match &line.event {
            LogEvent::ThreadCreated(created) => Some(created),
            _ => None,
        })
        .ok_or_else(|| "cannot read fork target creation".to_string())?;
    if created.engine_ref.is_some()
        || target_lines.iter().any(|line| {
            matches!(
                line.event,
                LogEvent::RunAccepted(_) | LogEvent::SessionCleared(_)
            )
        })
    {
        return Ok(None);
    }
    let lines = super::fork::source::read_source_lines(store, &lineage.thread_id)
        .map_err(|err| err.message.clone())?;
    let text = super::fork::history::portable_context(store, lineage, &lines, None)
        .map_err(|err| err.message.clone())?;
    Ok(Some(crate::engine::EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::new(new_id("fork_context")),
        text,
        attachments: Vec::new(),
    }))
}

fn classify_engine_inputs(
    driver: &goat2_contracts::EngineDriver,
    queued: &[QueuedInput],
    inputs: &mut [crate::engine::EngineInput],
) {
    for (source, input) in queued.iter().zip(inputs) {
        input.kind = queued_input_kind(driver, source);
    }
}

fn queued_input_kind(
    driver: &goat2_contracts::EngineDriver,
    input: &QueuedInput,
) -> goat2_engine_api::EngineInputKind {
    goat2_engine_api::classify_input(
        driver,
        &input.text,
        !input.attachments.is_empty() || !input.context_records.is_empty(),
    )
}

fn is_native_compaction(
    driver: &goat2_contracts::EngineDriver,
    batch: &[QueuedInput],
    continuation: bool,
) -> bool {
    !continuation
        && matches!(batch, [input] if matches!(queued_input_kind(driver, input), goat2_engine_api::EngineInputKind::Compact { .. }))
}

#[cfg(test)]
mod compact_input_classification_tests;

/// How long a turn waits for the engine's native skill list before it goes out as written.
const NATIVE_SKILL_DISCOVERY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Test-only fault injection: the next preparation task of each listed thread panics.
#[cfg(test)]
static PANIC_PREPARATION: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<ThreadId>>,
> = std::sync::LazyLock::new(Default::default);

enum Phase {
    Idle,
    WaitingPermit,
    Starting(RunPermit),
    Running(ActiveRun),
}

/// A missing fence permits the ordinary Stop; a fenced Stop requires the same active run.
fn stop_fence_matches(expected: Option<&RunId>, active: Option<&RunId>) -> bool {
    expected.is_none() || expected == active
}

#[cfg(test)]
mod stall_stop_fence_tests;

#[cfg(test)]
mod checkpoint_stop_tests;

struct ActiveRun {
    run_id: RunId,
    turn_id: String,
    permit: RunPermit,
    /// The runtime mode this turn started with (a card change applies from the next run). Boxed: Phase stays small.
    runtime_mode: Box<goat2_contracts::RuntimeMode>,
    /// Set when an engine request id must map back (key -> request).
    engine_requests: Vec<(String, RequestId)>,
    /// Inputs this run's turn accepted as steers and the engine has not settled yet: a later
    /// `SteerUpdated` Cancelled may requeue only these, each once.
    steered: Vec<InputId>,
    /// Steers this run accepted and which of them the engine read (an end-of-turn settle
    /// checks both; `steered` shrinks as the engine reads them).
    steers: RunSteers,
    /// `signin` requests opened for this run, closed when the run ends. Engine handles are
    /// tracked separately in `signin_keys`.
    signins: Vec<RequestId>,
    usage: Option<Box<goat2_contracts::ThreadTokenUsageSnapshot>>,
    /// A Stop (or an interrupt-mode input) was sent to this turn and the engine has not answered
    /// yet: nothing is steered into it, and a person's send starts the next run once it ends
    /// (v1 Orchestrator.ts:5563-5571, no steer into a run a Stop reached).
    stopping: bool,
    /// Interrupted on its own ([Host::interrupt_thread]): its wait-mode children are not stopped
    /// when it ends, only released from their waits.
    no_cascade: bool,
    /// When `no_cascade` is false, whether automatic wait-child cascade holds each child's queue.
    cascade_hold: bool,
    /// Why and by whom it was interrupted ([Host::interrupt_thread], or a person's Stop, which
    /// records stoppedBy person), written on its run.finished only when it ends interrupted.
    /// The only source of run.finished stoppedBy. Boxed: rare, and Phase stays small.
    interrupted_by: Option<Box<InterruptedBy>>,
    /// Boxed turn-digest metadata (raw user messages + touched file paths) so `Phase` stays small.
    digest_capture: Box<RunDigestCapture>,
    /// The run's wait on its model: retries the engine announced, silence ([super::provider_wait]).
    wait: Box<super::provider_wait::ProviderWatch>,
    /// True once this run reported a provider usage limit (`EngineEvent::UsageLimited` or
    /// `ProviderRetry` with `ProviderFailureClass::UsageLimit`).
    usage_limited: bool,
}

/// Captured structured digest fields for an active run (zero raw tool dumps).
#[derive(Default)]
struct RunDigestCapture {
    user_messages: Vec<String>,
    touched_paths: Vec<String>,
    source_kind: crate::memory::boilerplate::TurnOriginKind,
    system_inputs: Vec<InputId>,
}

impl RunDigestCapture {
    fn digest_origin(&self, webhook: bool) -> crate::memory::boilerplate::TurnOriginKind {
        use crate::memory::boilerplate::TurnOriginKind;
        if !self.user_messages.is_empty() {
            TurnOriginKind::HumanDirect
        } else if webhook {
            TurnOriginKind::Webhook
        } else {
            self.source_kind
        }
    }

    fn allow_assistant_answer(&self, webhook: bool) -> bool {
        !self.user_messages.is_empty()
            && self.source_kind == crate::memory::boilerplate::TurnOriginKind::HumanDirect
            && !webhook
    }

    fn capture_input(&mut self, q: &QueuedInput) {
        use crate::memory::boilerplate::TurnOriginKind;
        let origin = if matches!(q.source, InputSource::Child { .. }) {
            TurnOriginKind::SubagentWorker
        } else if q.created_by == Some(goat2_contracts::Actor::Agent) {
            if q.sender_thread_id.is_some() {
                TurnOriginKind::PeerBot
            } else {
                TurnOriginKind::BotApi
            }
        } else if q.creation_source == Some(CreationSource::Mcp) {
            TurnOriginKind::BotApi
        } else if !q.source.is_human()
            || q.created_by
                .as_ref()
                .is_some_and(|actor| *actor != goat2_contracts::Actor::User)
            || q.creation_source.as_ref().is_some_and(|source| {
                !matches!(source, CreationSource::Web | CreationSource::Mobile)
            })
        {
            TurnOriginKind::Routine
        } else {
            TurnOriginKind::HumanDirect
        };
        if matches!(q.source, InputSource::System) {
            self.system_inputs.push(q.input_id.clone());
        }
        if origin != TurnOriginKind::HumanDirect {
            if self.source_kind == TurnOriginKind::HumanDirect {
                self.source_kind = origin;
            }
        } else if !q.text.trim().is_empty() {
            self.user_messages.push(q.text.clone());
        }
    }
}

/// [ActiveRun::interrupted_by].
struct InterruptedBy {
    reason: Option<String>,
    stopped_by: Option<goat2_contracts::StoppedBy>,
}

struct StartedPayload {
    pgen: u64,
    start: u64,
    cwd: String,
    result: Result<EngineHandle, String>,
    usage_epoch: u64,
    capabilities: StartedSessionCapabilities,
    approval_guards: Vec<crate::secrets::approval_values::ApprovalValueRegistration>,
    frozen_l1: Option<crate::memory::context::FrozenL1Context>,
    resumed_memory_state: Option<crate::memory::context::PersistedSessionMemoryState>,
    memory_policy: Option<MemoryPolicy>,
    memory_free_instructions: Option<crate::engine::Instructions>,
}

#[derive(Debug, Clone, Default)]
pub struct StartedSessionCapabilities {
    has_goat_tools: bool,
    screen_capable: bool,
    provider_instance_id: String,
    initial_caps: crate::skills::builtin::SessionCapabilityMask,
    /// The servers this session was given, for MCP telemetry; published once it registers.
    mcp_config: Option<crate::diagnostics::McpSessionConfig>,
    policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
    /// Owning bot id + durable `bot_reset_fence::current_epoch` captured under the memory read
    /// fence before building session instructions, checked again on admission in `started.rs`.
    bot_reset_epoch: Option<(String, u64)>,
}

/// Reduces a session's MCP servers to a telemetry config (names and keyed digests only).
fn mcp_telemetry_config(
    telemetry: &crate::diagnostics::McpTelemetry,
    driver_kind: &str,
    has_goat_tools: bool,
    servers: &[crate::engine::ResolvedExternalMcpServer],
) -> crate::diagnostics::McpSessionConfig {
    use crate::diagnostics::{McpLaunch, McpServerLaunch};
    let launches: Vec<McpServerLaunch> = servers
        .iter()
        .map(|s| McpServerLaunch {
            name: s.name.clone(),
            provider_name: s.provider_name.clone(),
            launch: match &s.transport {
                crate::engine::ExternalMcpTransport::Stdio { command, args, .. } => {
                    McpLaunch::Stdio {
                        command: command.clone(),
                        args: args.clone(),
                    }
                }
                crate::engine::ExternalMcpTransport::Http { .. } => McpLaunch::Http,
            },
        })
        .collect();
    telemetry.session_config(driver_kind, has_goat_tools, &launches)
}

struct Session {
    pgen: u64,
    session: Arc<dyn EngineSession>,
    /// The effective workspace cwd this engine session was launched in.
    cwd: String,
    /// The engine reference this session runs (used for session-memory sidecar persistence).
    engine_ref: goat2_contracts::EngineRef,
    /// The engine driver this session runs (from its EngineRef at start): recorded on each
    /// run.accepted.
    driver: goat2_contracts::EngineDriver,
    /// The instance's usage epoch when this session's settings were read.
    usage_epoch: u64,
    /// Whether this session was launched with a live GOAT MCP endpoint.
    has_goat_tools: bool,
    /// Whether this session's driver/factory is permitted to execute `goat_screen_run`.
    screen_capable: bool,
    /// Provider instance id this session was launched with.
    provider_instance_id: String,
    /// Capability mask already announced to this live engine session (at start or via turn delta).
    injected_caps: crate::skills::builtin::SessionCapabilityMask,
    /// Approval-redaction guards for resolved external MCP server secrets injected into this
    /// engine process; dropped automatically in [Actor::drop_session].
    _secret_guards: Vec<crate::secrets::approval_values::ApprovalValueRegistration>,
    capability_policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
    /// Frozen session-start L1 snapshot (`l1_hash` immutable for the lifetime of this session).
    frozen_l1: Option<crate::memory::context::FrozenL1Context>,
    /// P0-01.8 (v1 #3973): the memory policy (generation, ceiling) `frozen_l1` was built under.
    /// Some engines send the session's instructions again with every turn (Codex: turn/start
    /// additionalContext), so once that policy no longer holds (memory turned off, the ceiling
    /// changed) the session is not used again: the next turn goes on a fresh session without
    /// that memory ([Actor::session_memory_withdrawn]).
    memory_policy: Option<MemoryPolicy>,
    /// P0-01.8: the instructions this session started with, built without `<goat_memory>` (Some
    /// only with `frozen_l1`): what [EngineSession::withdraw_memory] replaces the engine's copy
    /// with once that memory is withdrawn.
    memory_free_instructions: Option<crate::engine::Instructions>,
    /// P0-01.8: the [EngineSession::withdraw_memory] call of this session (at most one per
    /// session), once asked.
    memory_withdrawal: Option<SessionWithdrawal>,
    /// True once a bot-memory reset explicitly revoked injected memory for this live session.
    memory_forced_withdrawn: bool,
    /// True once this session's `Provided` L1 memory receipt has been recorded.
    provided_receipt_recorded: bool,
    /// Per-session deduplication set of already-injected `<recalled_memories>` chunk keys.
    recalled_chunks: std::collections::HashSet<(String, String)>,
    /// Number of turns in this session that already received `<recalled_memories>`.
    recalled_turns_count: u32,
    /// Most recent raw user message in this session (context for short follow-up recall queries).
    last_user_message: Option<String>,
}

/// Outcome of resolving a thread's owning bot lineage.
#[derive(Debug, Clone)]
pub enum OwningBotResolution {
    /// Thread belongs to a live bot profile (directly or via local ancestor lineage).
    Found(Box<goat2_contracts::BotProfile>),
    /// Thread itself is `ThreadKind::Bot` or names/descends from a bot whose profile no longer
    /// exists (deleted/orphaned bot): callers must fail closed on shared memory.
    OrphanedBot,
    /// Ordinary user thread or worker spawned under user threads (no bot lineage).
    NotABot,
}

/// Resolves the owning [`goat2_contracts::BotProfile`] for a thread (or detects an orphaned bot
/// lineage):
/// - For `ThreadKind::Bot` (or any card with `bot_id`), looks up the bot directly.
/// - For any descendant thread (workers via `card.parent`, launched threads via local
///   `card.launched_by`, or side chats via `card.side_chat_of`), walks ancestors up to depth 8 with
///   cycle protection so sub-threads or threads launched by a bot (or by its workers) inherit its
///   `exclude_shared_memory` boundary and can never bypass isolation.
pub fn resolve_owning_bot_status(host: &Host, card: &ThreadCard) -> OwningBotResolution {
    let lookup_by_bot_id = |bot_id: &goat2_contracts::BotId| {
        host.inner
            .bot
            .lock_bots()
            .expect("bots")
            .iter()
            .find(|b| &b.bot_id == bot_id)
            .cloned()
    };

    let mut saw_bot_lineage = card.kind == ThreadKind::Bot || card.bot_id.is_some();

    if card.kind == ThreadKind::Bot
        && let Some(bot) = crate::bot::registry::bot_of_thread(host, &card.id)
    {
        return OwningBotResolution::Found(Box::new(bot));
    }
    if let Some(bot_id) = card.bot_id.as_ref()
        && let Some(bot) = lookup_by_bot_id(bot_id)
    {
        return OwningBotResolution::Found(Box::new(bot));
    }

    let mut visited = std::collections::HashSet::new();
    visited.insert(card.id.clone());

    let mut queue = std::collections::VecDeque::new();
    let enqueue_ancestors =
        |c: &ThreadCard,
         depth: usize,
         visited: &mut std::collections::HashSet<ThreadId>,
         queue: &mut std::collections::VecDeque<(ThreadId, usize)>| {
            if depth >= 8 {
                return;
            }
            if let Some(parent) = c.parent.as_ref()
                && visited.insert(parent.thread_id.clone())
            {
                queue.push_back((parent.thread_id.clone(), depth + 1));
            }
            if let Some(launched) = c.launched_by.as_ref()
                && launched.environment_id.is_none()
            {
                let tid = ThreadId::new(launched.thread_id.as_str());
                if visited.insert(tid.clone()) {
                    queue.push_back((tid, depth + 1));
                }
            }
            if let Some(side_of) = c.side_chat_of.as_ref()
                && visited.insert(side_of.clone())
            {
                queue.push_back((side_of.clone(), depth + 1));
            }
        };

    enqueue_ancestors(card, 0, &mut visited, &mut queue);

    while let Some((ancestor_id, depth)) = queue.pop_front() {
        if let Some(bot) = crate::bot::registry::bot_of_thread(host, &ancestor_id) {
            return OwningBotResolution::Found(Box::new(bot));
        }
        let Some(ancestor_card) = host.inner.store.card(&ancestor_id) else {
            continue;
        };
        if ancestor_card.kind == ThreadKind::Bot || ancestor_card.bot_id.is_some() {
            saw_bot_lineage = true;
        }
        if let Some(bot_id) = ancestor_card.bot_id.as_ref()
            && let Some(bot) = lookup_by_bot_id(bot_id)
        {
            return OwningBotResolution::Found(Box::new(bot));
        }
        enqueue_ancestors(&ancestor_card, depth, &mut visited, &mut queue);
    }
    if saw_bot_lineage {
        OwningBotResolution::OrphanedBot
    } else {
        OwningBotResolution::NotABot
    }
}

/// Resolves the owning [`goat2_contracts::BotProfile`] for a thread, returning `None` for both
/// non-bot threads and orphaned bot lineages.
pub fn resolve_owning_bot(host: &Host, card: &ThreadCard) -> Option<goat2_contracts::BotProfile> {
    match resolve_owning_bot_status(host, card) {
        OwningBotResolution::Found(bot) => Some(*bot),
        OwningBotResolution::OrphanedBot | OwningBotResolution::NotABot => None,
    }
}

/// An armed end-of-turn settle (v1 ThreadSettlementAfterRun.ts `make` / `settleAfterRun`).
struct SettleAfter {
    /// The run the agent asked from; it settles once, after that run.
    run_id: RunId,
    /// Steers that run had accepted when the settle was asked: a later one leaves the thread
    /// active (v1 :124-133, a steer completed after `requestedAt`).
    steers: usize,
    /// Steers accepted before the request and not read yet: the engine reading one after the
    /// request also leaves the thread active (v1 judges by when the engine completed it).
    unread: Vec<InputId>,
    /// The asked run ended completed; from here only automatic follow-ups may run before the
    /// settle (v1 :37-73).
    run_done: bool,
    /// v1 gives up after `SETTLE_AFTER_RUN_WAIT_MS` (24 h, ThreadManagementService.ts:464).
    deadline: Instant,
}

/// A run's steers: how many it accepted (never decreases; a cancelled steer goes back to the
/// queue) and which ones the engine reported read (`SteerUpdated` Completed).
#[derive(Debug, Clone, Default)]
struct RunSteers {
    accepted: usize,
    read: Vec<InputId>,
}

struct PendingGoalControl {
    action: goat2_contracts::GoalControlAction,
    reply: Reply<goat2_contracts::GoalControlResult>,
}

const SETTLE_AFTER_RUN_WAIT: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

struct Actor {
    host: Host,
    id: ThreadId,
    parent: Option<ThreadId>,
    /// A workspace preparation task is running (P5-W).
    preparing: bool,
    /// The current preparation attempt; results of earlier attempts are ignored.
    preparation_gen: u64,
    /// Stops the running preparation (Stop, task cancel): cooperative, see `prepare_cancellable`.
    preparation_cancel: Option<tokio::sync::watch::Sender<bool>>,
    phase: Phase,
    session: Option<Session>,
    /// The task waiting for this thread's run slot; aborting it withdraws the request.
    permit_wait: Option<tokio::task::AbortHandle>,
    plan_probe_wait: Option<tokio::task::AbortHandle>,
    permit_generation: u64,
    pgen: u64,
    held: bool,
    auth_held: bool,
    fork_holds: std::collections::HashSet<String>,
    /// Wait-mode children with live waiters stopped when this parent's run stopped: maps child
    /// thread id to the active run id observed at stop time (None if still starting), so only that
    /// exact interrupted attempt skips enqueuing a spurious wake input.
    stopped_wait_children: std::collections::HashMap<ThreadId, Option<RunId>>,
    /// The run's shared hold on its working folder (worktree/lease.rs): from just before the
    /// engine starts the run until the run ends, so cleanup never moves the folder under it.
    workspace_hold: Option<crate::worktree::lease::SharedHold>,
    portable_delivered: bool,
    /// A queued start picked this input to run alone; the Stop hold stays for the rest. The run
    /// that starts with it consumes it; a Stop clears it.
    start_only: Option<InputId>,
    /// That queued start's answer, until its run.started is written or the start waits.
    start_reply: Option<Reply<Option<RunId>>>,
    /// A pending non-chat 1-click goal control waiting on a permit or cold session startup.
    pending_goal_control: Option<PendingGoalControl>,
    /// Inputs admitted to start (`input.accepted startsRun`) may still be waiting for their run;
    /// [Actor::withdraw_starts] reads the fold only while this is set.
    starts_admitted: bool,
    /// The run slot looked free when this start asked for it (a waiting permit otherwise means
    /// the run waits for admission: its inputs are queued, not starting).
    start_admitted: bool,
    /// A cancelled start can still return a live process. Keep the hand-off fenced until reaped.
    pending_starts: usize,
    /// Read the durable TUI marker on the first admission and after every hand-off attempt.
    tui_check_needed: bool,
    /// Queued work waits for the terminal UI: one waiter is armed (see [Msg::TuiReleased]).
    tui_wait_armed: bool,
    /// A pre-run checkpoint a Stop stopped waiting for: it runs to its end on its own task (its
    /// revert invalidation and undo refs are never cut short), and the next start waits for it.
    abandoned_checkpoint: Option<crate::checkpoint::StartTask>,
    not_before: Option<Instant>,
    disk_retry_until: Option<Instant>,
    disk_retry_wait: Option<tokio::task::AbortHandle>,
    /// The start found the worktree folder missing and its restore is running: nothing starts
    /// until it ends ([Msg::WorkspaceRecreated]).
    workspace_restoring: bool,
    /// Why the last restore of the missing worktree failed: the next start fails without
    /// starting the engine (the person gets Retry or drop with this reason), and a Resend tries
    /// the restore again.
    restore_failure: Option<String>,
    idle_gen: u64,
    /// When the engine last went idle, or stopped for idleness ([Actor::reclaim_idle_engine]).
    idle_since: Instant,
    /// When the armed provider-wait timer fires (one at a time; see [Self::arm_wait_check]).
    wait_timer_at: Option<Instant>,
    /// Snooze `(snoozed_until, snoozed_at)` placed by `snooze_limited_threads`, cleared on any
    /// manual snooze/unsnooze/settle/pin/archive so user snoozes are never mistaken for actor-owned.
    usage_limit_snooze: Option<(String, String)>,
    /// Reset timestamp we already attempted to auto-snooze for in the current episode, so manual
    /// unsnooze is not overwritten by a subsequent retry notification for the same reset.
    usage_limit_snooze_attempted_until: Option<String>,
    /// Runs in a row that hit a usage limit with an unknown reset since the last completed run:
    /// the backoff step of the next fallback expiry ([usage_limit::usage_limit_recheck_ms]).
    usage_limit_recheck_streak: u32,
    /// When an engine's AuthRequired last re-probed this thread's provider instance.
    auth_reprobed_at: Option<Instant>,
    /// `signin` requests the engine raised outside any turn, closed when the session ends.
    session_signins: Vec<RequestId>,
    /// In-turn `signin` requests preserved across a failed turn (`TurnFinished(Failed)`) so the
    /// person can still see and answer them; closed on a later completed/interrupted run, a
    /// replacement `AuthRequired`, or when the engine session stops.
    preserved_signins: Vec<RequestId>,
    signin_keys: Vec<(RequestId, String)>,
    /// Engine sign-in keys whose decline failed: retried at the next run end and before the
    /// engine stops, so no engine request is left waiting without a retry.
    undeclined_signin_keys: Vec<String>,
    /// Engine sign-in keys already answered or declined in this session. Each key is answered
    /// at most once: later events naming one are ignored.
    settled_signin_keys: std::collections::HashSet<String>,
    /// Runless engine requests of this session (`SessionRequestOpened`): engine key -> request.
    /// Open until the person answers, the engine closes it, or the session ends.
    session_requests: Vec<(String, RequestId)>,
    /// An end-of-turn settle the thread's own agent asked for (`thread.organize` settle during
    /// its turn; v1 ThreadSettlementAfterRun.ts). Kept in memory only, as v1 kept its fiber.
    settle_after: Option<SettleAfter>,
    /// The last run that ended here, its outcome and the steers it took: an end-of-turn settle
    /// asked just as that run ended still applies to it (v1 waits on the run, ended or not).
    last_run_end: Option<(RunId, RunOutcome, RunSteers)>,
    /// Set by [Msg::Delete]: every later message is refused (the thread is gone).
    deleted: bool,
    /// Set by [Msg::Forget]: the host no longer routes to this actor.
    forgotten: bool,
    /// Session request keys already answered or closed in this session (each at most once).
    settled_session_keys: std::collections::HashSet<String>,
    /// Continuation inputs of this session (`ContinuationRequested`): input -> engine key.
    continuations: Vec<(InputId, String)>,
    /// Queued input IDs accepted from non-terminal PR watch progress wakes (`pr-watch:progress:`),
    /// so `start_run` marks `Runtime.latest_run_background_wake` accurately.
    progress_wake_inputs: std::collections::HashSet<InputId>,
    /// A person's late answers to computer use cards whose run had ended (resolve.rs): the answer
    /// input, the card and the outcome. The run that input starts records the same decision for
    /// itself (begin_run.rs). In memory only: after a host restart the answer still reaches the
    /// agent and is in the log, and the agent asks again in its new run.
    carried_cua_answers: Vec<(InputId, RequestOpened, RequestOutcome)>,
    /// Set when this actor held a pull request watch update because a turn ran: once the thread
    /// is idle it asks the watch to send its updates (`pr_watch::flush_soon`).
    watch_updates_held: bool,
    /// Set while a pull request watch update is admitted as a steer: an engine refusal of it
    /// requeues it for the next turn (as a decline does) instead of dropping the update.
    steering_watch_wake: bool,
    /// Set when a write to this thread's log fails. A failed write can leave the store refusing
    /// writes until restart, and an engine request nobody can see must not wait: the fenced
    /// thread stops its engine session and starts no run until the host restarts.
    /// Set when `reset_bot_memory` ran for this thread's owning bot; fences any in-flight
    /// `Phase::Starting` session and forces a fresh non-resumed session on the next start.
    memory_reset_pending: bool,
    fenced: std::sync::atomic::AtomicBool,
    /// Turns accepted in the current engine session and their runs (newest last, at most
    /// [TURN_RUNS_KEPT] settled ones): items a driver delivers after their turn ended
    /// (background subagents) go to their origin run. A turn with a live subagent is never
    /// evicted, so its subagent's late item always finds its run.
    turn_runs: std::collections::VecDeque<(String, RunId)>,
    /// Items ended runs streamed but never completed, stored as interrupted by
    /// [Actor::finish_run], with their turn: the engine's own item.completed for one of them
    /// arriving late (also after a later run) is not stored a second time. Kept as long as their
    /// turn is in [Actor::turn_runs] (a late item of a forgotten turn is dropped anyway).
    cut_items: std::collections::HashMap<ItemId, String>,
    /// Engine-native subagents still running in this session (non-terminal SubagentUpdate):
    /// subagent id -> the turn it belongs to. The engine is not idle-stopped while any runs
    /// (v1 keeps background subagents alive).
    live_subagents: std::collections::HashMap<String, LiveSubagent>,
    tx: mpsc::UnboundedSender<Msg>,
    /// A new engine session of a bot thread: its first turn carries the brief.
    brief_due: Option<goat2_contracts::EngineRef>,
    /// A bot provider switch requested while the bot thread was busy: running work keeps its
    /// current model, and the switch is applied as soon as the thread becomes idle.
    deferred_bot_switch: Option<goat2_contracts::ModelSelection>,
    /// The deferred switch's last logged refusal, so a retry that refuses the same way logs
    /// nothing (as [crate::bot::models] reports a catalog pass's refusal once).
    deferred_switch_refusal: Option<(
        goat2_contracts::ModelSelection,
        crate::bot::models::ModelRefusal,
    )>,
}

impl Drop for Actor {
    fn drop(&mut self) {
        if let Some(wait) = self.permit_wait.take() {
            wait.abort();
        }
        if let Some(wait) = self.disk_retry_wait.take() {
            wait.abort();
        }
        if self.session.take().is_some() {
            self.host.inner.secrets.memory().on_session_ended();
        }
    }
}

/// Return type of [`Actor::turn_model`], factored out for readability and clippy's type-complexity
/// limit.
type TurnModelResult = Result<
    Option<(
        goat2_contracts::ModelSelection,
        Option<goat2_contracts::FallbackReason>,
    )>,
    (String, Option<Box<goat2_contracts::ModelUnavailable>>),
>;

/// Heap-allocated future returned by `#[inline(never)]` actor entry points so debug builds
/// (`opt-level = 0`) never accumulate the sum of every `Msg` arm's or callee's future temporaries
/// in a single thread stack frame.
type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Partition index for [`Actor::handle`] so each `Msg` variant is handled inside a compact,
/// `#[inline(never)]` boxed future rather than one monolithic `async fn` match. Exhaustive
/// (no wildcard) so any new `Msg` variant must be placed in a partition at compile time.
fn msg_part(msg: &Msg) -> u8 {
    match msg {
        Msg::Fenced(..)
        | Msg::Ceiling(..)
        | Msg::Delete(..)
        | Msg::Forget
        | Msg::AcquireForkHead { .. }
        | Msg::ReleaseForkHead { .. }
        | Msg::Interrupt { .. }
        | Msg::StopStalled { .. }
        | Msg::InterruptWithCeiling { .. }
        | Msg::Stop { .. }
        | Msg::StopCascade { .. }
        | Msg::CancelTask { .. }
        | Msg::StopIdleForWorkspace(..)
        | Msg::StopForProviderLogout(..)
        | Msg::StopForProviderAuthChange { .. }
        | Msg::StopForCapabilityChange(..)
        | Msg::RestartIfStale(..)
        | Msg::MemoryLimit { .. }
        | Msg::WithdrawMemory
        | Msg::ForceWithdrawMemory { .. }
        | Msg::ClearSession { .. }
        | Msg::MemoryWithdrawalFailed { .. } => 0,
        Msg::Input(..)
        | Msg::TracedInput(..)
        | Msg::InputWithCeiling(..)
        | Msg::ApprovedInput(..)
        | Msg::Wake(..)
        | Msg::CancelWatchWakes(..)
        | Msg::TuiReleased
        | Msg::OpenTui(..)
        | Msg::ResumeQueue(..)
        | Msg::StartQueued(..)
        | Msg::Queue(..)
        | Msg::Promote(..)
        | Msg::ChildResult { .. } => 1,
        Msg::SwitchProvider { .. }
        | Msg::ReconcileBotProvider { .. }
        | Msg::ChangeThread(..)
        | Msg::GoalControl { .. }
        | Msg::Resolve(..)
        | Msg::ResolveEscalation(..)
        | Msg::ResolveWithCeiling(..)
        | Msg::Organize(..)
        | Msg::OrganizeWithCeiling(..)
        | Msg::ArmSettleAfter { .. }
        | Msg::Settled => 2,
        Msg::Permit(..)
        | Msg::DiskPermit { .. }
        | Msg::DiskStartSlot { .. }
        | Msg::OverflowDuringStart { .. }
        | Msg::PlanPermit { .. } => 3,
        Msg::Started { .. }
        | Msg::Engine { .. }
        | Msg::Tick
        | Msg::WorkspaceRecreated(..)
        | Msg::Prepared(..)
        | Msg::PreparationCreated(..)
        | Msg::RetryPreparation(..)
        | Msg::ApproveWorktreeScript(..)
        | Msg::ProviderWaitCheck
        | Msg::AutoResumeUsageLimited { .. }
        | Msg::IdleCheck(..) => 4,
        #[cfg(test)]
        Msg::InspectPreparation(..) => 4,
    }
}

pub(crate) fn spawn(host: Host, card: ThreadCard) -> mpsc::UnboundedSender<Msg> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let parent = card.parent.as_ref().map(|p| p.thread_id.clone());
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(card.kind.clone());
        rt.parent = parent.clone();
    });
    let tracker = host.clone();
    // Only keep a persisted Stop hold when the thread actually has queued inputs waiting across
    // the restart; a Stop pressed on an empty queue leaves no held queue behind.
    let held = if host.is_queue_held(&card.id) {
        let has_queued = host
            .inner
            .store
            .fold(&card.id)
            .is_some_and(|f| !pending_in(&f).is_empty());
        if !has_queued {
            host.set_queue_held(&card.id, false);
        }
        has_queued
    } else {
        false
    };
    let deferred_bot_switch = crate::bot::registry::persisted_pending_deferred_switch(&host, &card);
    // An actor evicted while idle (P4-D) left its process generation in the runtime row: the
    // next session's generation continues from it.
    let pgen = host
        .runtime_of(&card.id)
        .map_or(0, |rt| rt.process_generation);
    let mut actor = Actor {
        host,
        id: card.id.clone(),
        parent,
        preparing: false,
        preparation_gen: 0,
        preparation_cancel: None,
        phase: Phase::Idle,
        session: None,
        permit_wait: None,
        plan_probe_wait: None,
        permit_generation: 0,
        pgen,
        held,
        auth_held: false,
        fork_holds: std::collections::HashSet::new(),
        stopped_wait_children: std::collections::HashMap::new(),
        workspace_hold: None,
        portable_delivered: false,
        start_only: None,
        start_reply: None,
        pending_goal_control: None,
        starts_admitted: false,
        start_admitted: false,
        pending_starts: 0,
        tui_check_needed: true,
        tui_wait_armed: false,
        abandoned_checkpoint: None,
        not_before: None,
        disk_retry_until: None,
        disk_retry_wait: None,
        workspace_restoring: false,
        restore_failure: None,
        idle_gen: 0,
        idle_since: Instant::now(),
        wait_timer_at: None,
        usage_limit_snooze: None,
        usage_limit_snooze_attempted_until: None,
        usage_limit_recheck_streak: 0,
        auth_reprobed_at: None,
        session_signins: Vec::new(),
        preserved_signins: Vec::new(),
        signin_keys: Vec::new(),
        undeclined_signin_keys: Vec::new(),
        settled_signin_keys: std::collections::HashSet::new(),
        memory_reset_pending: false,
        fenced: std::sync::atomic::AtomicBool::new(false),
        turn_runs: std::collections::VecDeque::new(),
        cut_items: std::collections::HashMap::new(),
        live_subagents: std::collections::HashMap::new(),
        session_requests: Vec::new(),
        settled_session_keys: std::collections::HashSet::new(),
        settle_after: None,
        last_run_end: None,
        deleted: false,
        forgotten: false,
        continuations: Vec::new(),
        progress_wake_inputs: std::collections::HashSet::new(),
        carried_cua_answers: Vec::new(),
        watch_updates_held: false,
        steering_watch_wake: false,
        tx: tx.clone(),
        brief_due: None,
        deferred_bot_switch,
        deferred_switch_refusal: None,
    };
    let task = tokio::spawn(async move {
        actor.settle_interrupted_preparation();
        actor.close_stale_session_signins();
        actor.close_stale_session_work().await;
        if actor.deferred_bot_switch.is_some() && matches!(actor.phase, Phase::Idle) {
            actor.apply_deferred_bot_switch().await;
        }
        // P4-D: an actor that never starts an engine still leaves after its retention.
        if let Some(after) = actor.host.inner.opts.actor_idle_retention {
            actor.arm_idle_in(after);
        }
        while let Some(msg) = rx.recv().await {
            let started = Instant::now();
            // The Pool's main bot (GOAT2_POOL=1): a message taken after its brain deadline is
            // dropped unanswered (the asker refuses it as fenced); else it runs inside the
            // deadline, whose effects check it right before they commit. Unwrapped here so the
            // large handle future is never nested.
            let (deadline, msg) = match msg {
                Msg::Fenced(deadline, inner) => (Some(deadline), *inner),
                msg => (None, msg),
            };
            if deadline.is_some_and(|d| d.passed()) {
                continue;
            }
            // Another machine's write (owner directive 2026-12-09): refused here, in the same step
            // as its effect, when this thread's live runtime mode is above the caller's.
            let msg = match msg {
                Msg::Ceiling(ceiling, inner) => match actor.ceiling_refusal(&ceiling) {
                    Some(refusal) => {
                        refuse(*inner, &|| refusal.clone());
                        continue;
                    }
                    None => *inner,
                },
                msg => msg,
            };
            let label = format!("{msg:?}");
            // P4-D: an idle timer of the current generation with no engine may end this actor.
            let idle_check = matches!(&msg, Msg::IdleCheck(g) if *g == actor.idle_gen)
                && actor.session.is_none();
            let trace = match &msg {
                Msg::TracedInput(_, _, trace) => Some(trace.clone()),
                _ => None,
            };
            if let Some(trace) = &trace {
                trace.mark("mailbox_dequeue");
            }
            // `Actor::handle` is a `#[inline(never)]` dispatcher returning a boxed per-partition
            // future, so neither this loop task nor `tokio::spawn`'s caller stack ever holds the
            // combined debug state machine of every `Msg` arm.
            let handled = actor.handle(msg);
            let brain = &goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE;
            match (trace, deadline) {
                (Some(trace), Some(d)) => {
                    brain
                        .scope(d, crate::send_trace::ACTIVE.scope(trace, handled))
                        .await
                }
                (Some(trace), None) => crate::send_trace::ACTIVE.scope(trace, handled).await,
                (None, Some(d)) => brain.scope(d, handled).await,
                (None, None) => handled.await,
            }
            // A start that did not become a run (an engine start error, an unstarted run) lets its
            // workspace hold go here, whatever path set the phase back (lane E P3).
            if matches!(actor.phase, Phase::Idle | Phase::WaitingPermit) {
                actor.workspace_hold = None;
            }
            if !matches!(actor.phase, Phase::WaitingPermit)
                && let Some(wait) = actor.plan_probe_wait.take()
            {
                wait.abort();
            }
            if !matches!(actor.phase, Phase::WaitingPermit)
                && let Some(wait) = actor.permit_wait.take()
            {
                wait.abort();
            }
            if (actor.deleted || actor.is_fenced() || (actor.held && actor.start_only.is_none()))
                && let Some(wait) = actor.disk_retry_wait.take()
            {
                wait.abort();
                actor.disk_retry_until = None;
            }
            // A deleted thread's actor stays (refusing everything) until the host has deleted the
            // store thread and forgotten it, so no command can find a closed mailbox while the card
            // still exists and spawn a replacement; then it ends once no engine start is still to
            // be answered.
            if actor.deleted {
                if actor.forgotten && actor.pending_starts == 0 {
                    break;
                }
                continue;
            }
            actor.withdraw_stale_starts();
            // Watch updates held during a turn go now, together, once nothing runs.
            if actor.watch_updates_held && matches!(actor.phase, Phase::Idle) {
                actor.watch_updates_held = false;
                crate::core::pr_watch::flush_soon(&actor.host, &actor.id);
            }
            if actor.deferred_bot_switch.is_some()
                && matches!(actor.phase, Phase::Idle)
                && actor.apply_deferred_bot_switch().await
            {
                actor.maybe_start();
            }
            if actor.is_fenced() {
                actor.settle_fenced().await;
                if let Some(wait) = actor.permit_wait.take() {
                    wait.abort();
                }
            }
            actor.answer_queued_start();
            actor.sync_runtime();
            let took = started.elapsed();
            if took >= crate::stall::STALL_THRESHOLD {
                actor.host.inner.stall.record(
                    "actor",
                    took.as_millis() as u64,
                    serde_json::json!({ "thread": actor.id, "msg": label }),
                );
            }
            if idle_check && actor.evict(&mut rx) {
                break;
            }
        }
    });
    tracker.track(&task);
    tx
}

/// After [Msg::Delete]: every request is answered "thread not found"; engine and timer messages
/// are dropped.
/// Inside a fenced message (the Pool's main bot, GOAT2_POOL=1): refused once its brain deadline
/// has passed; checked right before a thread effect, after the waits before it.
fn brain_refusal() -> Option<Refusal> {
    goat2_host_ports::brain_deadline::call_brain_deadline_passed().then(|| {
        Refusal::new(
            Reason::BrainFenced,
            crate::core::commands::BRAIN_PERMIT_RAN_OUT,
        )
    })
}

fn refuse_deleted(msg: Msg) {
    refuse(msg, &|| {
        Refusal::new(Reason::ThreadNotFound, "thread not found")
    });
}

impl Actor {
    /// Why a write of another machine's caller under `ceiling` is refused here: this thread's live
    /// runtime mode is above it ([Msg::Ceiling]). Nothing was done, so a repeat may run again.
    fn ceiling_refusal(&self, ceiling: &goat2_contracts::RuntimeMode) -> Option<Refusal> {
        let card = self.host.inner.store.card(&self.id)?;
        crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode).then(|| {
            Refusal::passing(
                Reason::RuntimeModeEscalationDenied,
                format!(
                    "Thread {} runs in {} mode, above the caller's {} mode; nothing was changed.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    ceiling.as_str()
                ),
            )
        })
    }
}

/// Answers the request in `msg` with `gone`; engine and timer messages are dropped.
fn refuse(msg: Msg, gone: &dyn Fn() -> Refusal) {
    match msg {
        Msg::Fenced(_, inner) | Msg::Ceiling(_, inner) => refuse(*inner, gone),
        Msg::Input(_, reply)
        | Msg::InputWithCeiling(_, _, reply)
        | Msg::ApprovedInput(_, reply)
        | Msg::TracedInput(_, reply, _) => drop(reply.send(Err(gone()))),
        Msg::Interrupt { reply, .. } | Msg::InterruptWithCeiling { reply, .. } => {
            drop(reply.send(Err(gone())))
        }
        Msg::StopStalled { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::SwitchProvider { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::ReconcileBotProvider { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Stop {
            reply: Some(reply), ..
        } => drop(reply.send(Err(gone()))),
        Msg::GoalControl { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::CancelTask { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::ResumeQueue(reply) => drop(reply.send(Err(gone()))),
        Msg::Resolve(_, reply) => drop(reply.send(Err(gone()))),
        Msg::ResolveEscalation(_, reply) => drop(reply.send(Err(gone()))),
        Msg::ResolveWithCeiling(_, _, reply) => drop(reply.send(Err(gone()))),
        Msg::Queue(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Organize(_, reply) | Msg::OrganizeWithCeiling(_, _, reply) => {
            drop(reply.send(Err(gone())))
        }
        Msg::ChangeThread(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Promote(reply) => drop(reply.send(Err(gone()))),
        Msg::ArmSettleAfter { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Delete(reply) => drop(reply.send(Err(gone()))),
        Msg::StopForProviderLogout(reply) | Msg::StopForProviderAuthChange { reply, .. } => {
            let _ = reply.send(false);
        }
        Msg::StopForCapabilityChange(_, reply) => drop(reply.send(Err(gone()))),
        Msg::StartQueued(_, reply) => drop(reply.send(Err(gone()))),
        Msg::AutoResumeUsageLimited { reply, .. } => {
            let _ = reply.send(AutoResumeOutcome::Done);
        }
        _ => {}
    }
}

/// The refusal a fenced thread answers every write with (shown to the person as a command error).
fn fenced_refusal() -> Refusal {
    Refusal::new(
        Reason::RestartRequired,
        "this thread could not save its log; restart GOAT to continue",
    )
}

/// The refusal for a write the store refused before touching the log
/// ([crate::store::StoreError::is_refused_write]): the command fails, the thread stays writable.
fn refused_write(err: &crate::store::StoreError) -> Refusal {
    let code = match err {
        crate::store::StoreError::PayloadTooLarge(_) => Reason::PayloadTooLarge,
        _ => Reason::InvalidRequest,
    };
    // Nothing was written: the command dedupe runs a repeat again (it gets the same answer), and
    // uploads a send marked are released (commands.rs send_with_attachments).
    Refusal::passing(code, format!("this thread's log refused the write: {err}"))
}

/// What a write does when the store refuses its line before touching the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnRefused {
    /// Fence the thread (something outside the log may already have happened).
    Fence,
    /// Fail the command only (nothing outside the log happened before the write).
    Refuse,
}

/// `invalid_params` for a send mode this build does not know (P0 2026-12-03: `mode: "queue"`).
pub(crate) fn unknown_send_mode() -> Refusal {
    Refusal::passing(
        Reason::InvalidParams,
        "mode must be one of steer, followup, collect or interrupt",
    )
}

/// `not_allowed` while the session's terminal UI holds the thread, before anything is written.
/// It passes when the terminal exits, so it is a [Refusal::passing] (P3-T).
pub(crate) const TUI_HOLDS: &str =
    "This session is open in the terminal. Close it or send from there.";
/// `not_allowed` from `open_tui` while a run or queued/background work is going, before
/// anything is done. It passes when that work ends, so it is a [Refusal::passing].
pub(crate) const TUI_WAITS_FOR_WORK: &str = "Wait for the current run and queued or background work to finish before opening the session in the terminal.";
/// `not_available` from `open_tui` after the engine session was stopped (its sign-ins declined):
/// given after something was done, so it is an unmarked [Refusal::new] and the command dedupe
/// replays it.
pub(crate) const TUI_OPEN_FAILED: &str = "Could not open the session's terminal UI.";

/// Whose run waits for a slot: a person's input goes first, a child's result next, the rest last.
fn priority_of(source: &InputSource) -> Priority {
    match source {
        InputSource::User
        | InputSource::Slack { .. }
        | InputSource::Discord { .. }
        | InputSource::Telegram { .. } => Priority::Human,
        InputSource::Child { .. } => Priority::Child,
        InputSource::System => Priority::Background,
    }
}

fn input_mode_for(mode: FollowUpMode) -> InputMode {
    match mode {
        FollowUpMode::Steer => InputMode::Steer,
        FollowUpMode::Followup | FollowUpMode::Unknown(_) => InputMode::Followup,
        FollowUpMode::Collect => InputMode::Collect,
    }
}

impl Actor {
    fn engine_steers_now(&self, card: &ThreadCard) -> bool {
        self.session
            .as_ref()
            .and_then(|s| s.session.live_capabilities())
            .map_or_else(
                || crate::bot::engine_steers(&self.host, card),
                |caps| caps.turns.supports_active_steering,
            )
    }
    /// Whether a host wake (a pull request watch update) can be steered into the running turn
    /// now: a started, unstopped turn on an engine that steers, on a thread that is not a bot.
    fn wake_steers_now(&self) -> bool {
        matches!(&self.phase, Phase::Running(run) if !run.stopping && !run.turn_id.is_empty())
            && self.session.is_some()
            && !self.resend_blocked()
            && (self.host.inner.store.card(&self.id))
                .is_some_and(|card| card.kind != ThreadKind::Bot && self.engine_steers_now(&card))
    }
    fn append(&self, events: Vec<LogEvent>) -> Option<crate::store::Appended> {
        // Host-built lines with no caller to answer: the actor's own state has already moved on
        // (an engine event taken, a run ended), so a refused line leaves the log disagreeing with
        // it, and the fence is the safe stop for that as for a failed write.
        match self.host.append(&self.id, events) {
            Ok(a) => Some(a),
            Err(err) => {
                tracing::error!(thread = %self.id, %err, "append failed: fencing the thread");
                self.trip_fence();
                None
            }
        }
    }

    /// A write a command or the run depends on: refused while the thread is fenced, and any
    /// failure fences it (every actor write goes through [Self::append], this, or
    /// [Self::write_durable]). Many of these follow an engine side effect (a steer the engine
    /// took, an answer it received), so even a line the store refused leaves the log disagreeing
    /// with the engine: the fence stops the thread until a restart settles it.
    fn write(&self, events: Vec<LogEvent>) -> Result<crate::store::Appended, Refusal> {
        self.write_with(events, false, OnRefused::Fence)
    }

    /// [Self::write] flushed to disk before it returns (the send boundary `run.started`).
    fn write_durable(&self, events: Vec<LogEvent>) -> Result<crate::store::Appended, Refusal> {
        self.write_with(events, true, OnRefused::Fence)
    }

    /// A command's own write with nothing done outside the log before it (queue edits): a line
    /// the store refuses before touching the log ([crate::store::StoreError::is_refused_write])
    /// fails the command and leaves the thread writable; a failed write still fences.
    fn write_command(&self, events: Vec<LogEvent>) -> Result<crate::store::Appended, Refusal> {
        self.write_with(events, false, OnRefused::Refuse)
    }

    /// A write built from the thread's current card and committed only on that card (another
    /// task may write between the read and the write: the auto-settle sweep, a pin, a rename);
    /// built again on the newer card otherwise. Fails like [Self::write].
    fn write_on_card(
        &self,
        build: impl Fn(&ThreadCard) -> Vec<LogEvent>,
    ) -> Result<crate::store::Appended, Refusal> {
        self.write_on_card_with(build, OnRefused::Fence)
    }

    fn write_on_card_with(
        &self,
        build: impl Fn(&ThreadCard) -> Vec<LogEvent>,
        on_refused: OnRefused,
    ) -> Result<crate::store::Appended, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        // The read and the append are one step under the thread's write lock: never retried,
        // never lost to another writer (the auto-settle sweep, a pin, a rename).
        match self.host.append_decided(&self.id, |card| build(card)) {
            Ok(Some(appended)) => Ok(appended),
            Ok(None) => Err(Refusal::new(Reason::Internal, "nothing to write")),
            Err(err) => Err(self.write_failed(&err, on_refused)),
        }
    }

    fn write_with(
        &self,
        events: Vec<LogEvent>,
        durable: bool,
        on_refused: OnRefused,
    ) -> Result<crate::store::Appended, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let written = if durable {
            self.host.append_durable(&self.id, events)
        } else {
            self.host.append(&self.id, events)
        };
        written.map_err(|err| self.write_failed(&err, on_refused))
    }

    /// The refusal for a failed write: the fence, unless the store refused the line before
    /// touching the log and the caller did nothing outside the log before it.
    fn write_failed(&self, err: &crate::store::StoreError, on_refused: OnRefused) -> Refusal {
        if on_refused == OnRefused::Refuse && err.is_refused_write() {
            tracing::warn!(thread = %self.id, %err, "write refused by the store");
            return refused_write(err);
        }
        tracing::error!(thread = %self.id, %err, "write failed: fencing the thread");
        self.trip_fence();
        fenced_refusal()
    }

    /// Persist and update the Stop-held queue flag so queued messages stay held across restarts
    /// until explicitly resumed, superseded by a new send, or emptied.
    fn set_held(&mut self, held: bool) {
        // A Stop ends the start a failed restore belonged to: the next start restores again.
        if held {
            self.restore_failure = None;
        }
        if self.held == held {
            return;
        }
        self.held = held;
        self.host.set_queue_held(&self.id, held);
    }

    /// Fence the thread: no further write or run until the host restarts. Shown to callers
    /// through the runtime snapshot; the actor loop stops the engine and settles the phase.
    /// Every caller is a failed log write. Tripping writes nothing, so the card is republished
    /// at the same cardSeq with `fenced` set (C5-3); the first trip's time and reason stay.
    fn trip_fence(&self) {
        self.fenced.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut first = false;
        self.host.runtime_update(&self.id, |rt| {
            if rt.fenced.is_none() {
                first = true;
                rt.fenced = Some(goat2_contracts::ThreadFence {
                    at: goat2_contracts::IsoDateTime(crate::util::now_rfc3339()),
                    reason: goat2_contracts::FenceReason::LogWriteFailed,
                });
            }
            rt.start_hold = None;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            rt.run_stop = None;
        });
        // Read after the fence is recorded: a card published meanwhile is served with it too.
        if first && let Some(card) = self.host.inner.store.card(&self.id) {
            let _ = self
                .host
                .inner
                .cards_tx
                .send(crate::api::CardUpdate::Refreshed(Arc::new(
                    self.host.with_fence(card),
                )));
        }
    }

    fn active_run_id(&self) -> Option<RunId> {
        match &self.phase {
            Phase::Running(run) => Some(run.run_id.clone()),
            _ => None,
        }
    }

    /// Queued inputs not carried by the active run, in order.
    fn pending(&self) -> Vec<QueuedInput> {
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return Vec::new();
        };
        pending_in(&fold)
    }

    /// Does this input start the thread's next run right away (`input.accepted startsRun`)? Only a
    /// person's or a parent's send, outside a collect window, with no Stop hold, resend hold or
    /// fence, with nothing older waiting, when no run is active (or the active one already has a
    /// Stop sent) and a new run would be admitted now. A child's result waits for its coalesce window, so it is queued.
    /// v1 decided the same from its run state (Orchestrator.ts:5680-5694 @916b5ccc1b2).
    /// On a bot thread the person's message goes before queued child reports and routines
    /// ([super::queue_policy::take_batch]), so only an older message of the person keeps it waiting.
    fn admits_start(
        &self,
        from: &InputSource,
        mode: &InputMode,
        held: bool,
        person_on_bot: bool,
    ) -> bool {
        if !(from.is_human() || matches!(from, InputSource::System))
            || matches!(mode, InputMode::Collect)
            || held
            || !self.fork_holds.is_empty()
            || self.is_fenced()
            || self.not_before.is_some_and(|t| Instant::now() < t)
            || self.disk_retry_until.is_some_and(|t| Instant::now() < t)
            || self.resend_blocked()
            || self.usage_limit_retry_pending()
            || self.preparation_failed()
        {
            return false;
        }
        // A person's input runs alone (take_batch): it starts the next run only when nothing
        // older is waiting for it, or as the first interrupt, which goes first.
        let pending = self.pending();
        let first = match mode {
            InputMode::Interrupt => !pending.iter().any(|q| q.mode == InputMode::Interrupt),
            _ if person_on_bot => !pending
                .iter()
                .any(|q| q.mode == InputMode::Interrupt || crate::bot::from_person(q)),
            _ => pending.is_empty(),
        };
        if !first {
            return false;
        }
        match &self.phase {
            // A thread without a live engine also needs a process-start slot now. Under critical
            // pressure a send heads the next run when the one critical slot is free for it, and
            // otherwise waits queued (G15): its start is withdrawn, the input never cancelled.
            Phase::Idle => {
                self.host.inner.sched.admits_new_run(priority_of(from))
                    && (self.session.is_some() || self.host.inner.sched.start_slot_free())
            }
            Phase::WaitingPermit => {
                self.start_admitted
                    && (self.session.is_some() || self.host.inner.sched.start_slot_free())
            }
            Phase::Starting(_) => self.start_admitted,
            Phase::Running(run) => run.stopping || matches!(mode, InputMode::Interrupt),
        }
    }

    /// Withdraw every admission to start that is still waiting (`input.changed startsRun: false`):
    /// the start does not happen now, the inputs wait in the queue.
    fn withdraw_starts(&mut self) {
        self.withdraw_starts_except(&[]);
    }

    /// The inputs the next run would carry, as begin_run takes them (take_batch; a continuation
    /// runs alone).
    fn next_batch_ids(&self, fold: &goat2_contracts::Fold) -> Vec<InputId> {
        let mut batch = self.batch_from(&pending_in(fold));
        if let Some(at) = batch
            .iter()
            .position(|q| self.continuations.iter().any(|(id, _)| *id == q.input_id))
        {
            batch.truncate(at.max(1));
        }
        batch.into_iter().map(|q| q.input_id).collect()
    }

    /// The next run's inputs before the continuation rule: the input a queued start picked,
    /// alone, else [take_batch].
    fn batch_from(&self, pending: &[QueuedInput]) -> Vec<QueuedInput> {
        alone_with_override(self.policy_batch(pending))
    }

    fn policy_batch(&self, pending: &[QueuedInput]) -> Vec<QueuedInput> {
        match &self.start_only {
            Some(only) => pending
                .iter()
                .filter(|q| q.input_id == *only)
                .cloned()
                .collect(),
            None => {
                let card = self.host.inner.store.card(&self.id);
                let bot = card.as_ref().is_some_and(|c| c.kind == ThreadKind::Bot);
                let batch = super::queue_policy::take_batch(pending, bot);
                let driver = card
                    .and_then(|card| {
                        self.host
                            .inner
                            .providers
                            .instance(card.engine.provider_instance_id.as_str())
                    })
                    .and_then(|instance| match instance.driver.as_str() {
                        "codex" => Some(goat2_contracts::EngineDriver::Codex),
                        "pi" => Some(goat2_contracts::EngineDriver::Pi),
                        "omo" => Some(goat2_contracts::EngineDriver::Omo),
                        _ => None,
                    });
                match driver {
                    Some(driver) => super::queue_policy::split_compact_controls(batch, &driver),
                    None => batch,
                }
            }
        }
    }

    /// `queued_run.start` (v1 Orchestrator.ts:12370-12400, :12573-12580 @916b5ccc1b2): start one
    /// queued input now, alone, through the normal start path; the other inputs stay queued
    /// under the Stop hold. Every refusal comes before any effect.
    async fn start_queued(&mut self, input_id: InputId, reply: Reply<Option<RunId>>) {
        if let Err(refusal) = self.check_queued_start(&input_id).await {
            let _ = reply.send(Err(refusal));
            return;
        }
        self.start_only = Some(input_id);
        self.start_reply = Some(reply);
        self.maybe_start();
    }

    async fn check_queued_start(&mut self, input_id: &InputId) -> Result<(), Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        // Stopped: the Stop hold is set and no run is active, starting or picked already.
        if !self.held || !matches!(self.phase, Phase::Idle) || self.start_only.is_some() {
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "A queued user message can only be sent now while the thread is stopped.",
            ));
        }
        let fold = self
            .host
            .inner
            .store
            .fold(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        // Still waiting in the queue, and a message: v1 refuses a child's result (a delegated
        // completion); an engine continuation runs only through its own start.
        let queued = pending_in(&fold)
            .iter()
            .any(|q| q.input_id == *input_id && !matches!(q.source, InputSource::Child { .. }))
            && !fold.starting_input_ids.contains(input_id)
            && !self.continuations.iter().any(|(id, _)| id == input_id);
        if !queued {
            return Err(Refusal::new(
                Reason::NotQueued,
                "the input is no longer queued",
            ));
        }
        if resend_blocked_in(&fold) {
            return Err(Refusal::new(
                Reason::ResendHeld,
                "an earlier run waits for resend or drop",
            ));
        }
        let card = self
            .host
            .inner
            .store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if let Some(reason) = unsupported_plan_reason_now(&self.host, &card) {
            return Err(Refusal::passing(Reason::NotAllowed, reason));
        }
        self.check_tui_free().await
    }

    /// After every message: a queued start whose run is not written yet answers accepted
    /// without a run id once it waits (for a run or process-start slot, or the session's
    /// terminal UI) or did not happen (a Stop, the fence, shutdown); its input stays queued.
    /// begin_run and fail_before_send answer with the run they wrote.
    fn answer_queued_start(&mut self) {
        let deciding =
            matches!(self.phase, Phase::WaitingPermit | Phase::Starting(_)) && self.start_admitted;
        if !deciding && let Some(reply) = self.start_reply.take() {
            let _ = reply.send(Ok(None));
        }
    }

    /// Withdraw the admissions to start of every starting input not in `keep`.
    fn withdraw_starts_except(&mut self, keep: &[InputId]) {
        if !self.starts_admitted {
            return;
        }
        let ids = self
            .host
            .inner
            .store
            .fold(&self.id)
            .map(|f| f.starting_input_ids)
            .unwrap_or_default();
        self.withdraw_from(ids, keep);
    }

    /// Withdraw the inputs of `starting` (the fold's startingInputIds) not in `keep`.
    fn withdraw_from(&mut self, ids: Vec<InputId>, keep: &[InputId]) {
        // A fenced thread's log takes no writes until the host restarts; the store's restart
        // settlement withdraws these starts then.
        if self.is_fenced() {
            self.starts_admitted = false;
            return;
        }
        if ids.is_empty() {
            self.starts_admitted = false;
            return;
        }
        let stale: Vec<InputId> = ids.into_iter().filter(|id| !keep.contains(id)).collect();
        if stale.is_empty() {
            return;
        }
        let events = stale
            .into_iter()
            .map(|input_id| {
                LogEvent::InputChanged(InputChanged {
                    input_id,
                    text: None,
                    mode: None,
                    cancelled: None,
                    position: None,
                    starts_run: Some(false),
                })
            })
            .collect();
        if self.append(events).is_none() {
            tracing::warn!(thread = %self.id, "could not withdraw a start");
        }
    }

    /// After every message: an input stays starting only while it is in the batch the next run
    /// will carry and that run can start by itself; anything else (a hold, a resend request, a
    /// fence, a run that started without it, a start waiting for a slot, a reorder or a second
    /// interrupt that put another input first) is withdrawn.
    fn withdraw_stale_starts(&mut self) {
        if !self.starts_admitted {
            return;
        }
        // One snapshot for every decision below.
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        // A collect window (or a child's coalesce window) keeps maybe_start from starting until
        // it ends; a start already admitted (WaitingPermit, Starting) still begins.
        let window = self.not_before.is_some_and(|t| Instant::now() < t)
            && matches!(self.phase, Phase::Idle | Phase::Running(_));
        // A failed workspace preparation waits for Retry: its queued input is not starting.
        let keep = if self.held
            || self.is_fenced()
            || resend_blocked_in(&fold)
            || window
            || self.preparation_failed()
        {
            Vec::new()
        } else {
            match &self.phase {
                Phase::Running(run) if !run.stopping => Vec::new(),
                Phase::WaitingPermit | Phase::Starting(_) if !self.start_admitted => Vec::new(),
                _ => self.next_batch_ids(&fold),
            }
        };
        self.withdraw_from(fold.starting_input_ids, &keep);
    }

    fn resend_blocked(&self) -> bool {
        self.host
            .inner
            .store
            .fold(&self.id)
            .is_some_and(|f| resend_blocked_in(&f))
    }

    fn sync_runtime(&self) {
        let promote = match &self.phase {
            Phase::Running(run) => Some(
                !run.stopping
                    && !self.resend_blocked()
                    && !run.turn_id.is_empty()
                    && self.session.is_some()
                    && self
                        .host
                        .inner
                        .store
                        .card(&self.id)
                        .is_some_and(|card| self.engine_steers_now(&card)),
            ),
            _ => None,
        };
        let mut promote_changed = false;
        // A queue that cannot start on its own (Stop hold, resend hold, failed preparation) is
        // idle; a preparation in progress is busy.
        let busy = !matches!(self.phase, Phase::Idle)
            || self.preparing
            || (!self.held
                && !self.preparation_failed()
                && !self.resend_blocked()
                && !self.pending().is_empty());
        let running = self.active_run_id();
        let stopping = matches!(&self.phase, Phase::Running(run) if run.stopping);
        let run_slot = match &self.phase {
            Phase::Running(run) => Some(run.permit.slot()),
            _ => None,
        };
        let alive = self.session.is_some();
        let pgen = self.pgen;
        let live_subagents = self
            .live_subagents
            .values()
            .filter(|s| s.ended.is_none())
            .count();
        self.host.runtime_update(&self.id, |rt| {
            if rt.can_promote_to_steer != promote {
                rt.can_promote_to_steer = promote;
                promote_changed = true;
            }
            rt.busy = busy;
            // A run whose start gate is not bound yet (engine reports TurnStarted) is not the
            // active run for GOAT calls; once no run is running, a leftover gate is refused.
            let active = match (&running, &rt.start_gate) {
                (Some(run), Some(gate)) if gate.run_id == *run => {
                    (gate.current() == super::GateState::Bound).then(|| run.clone())
                }
                (Some(run), _) => Some(run.clone()),
                (None, _) => {
                    if let Some(gate) = rt.start_gate.take() {
                        gate.state.send_if_modified(super::refuse);
                    }
                    None
                }
            };
            if rt.active_run != active {
                rt.report = None;
                rt.notified.clear();
                rt.last_answer.clear();
            }
            let bound = active.is_some();
            if let Some(turn) = match &self.phase {
                Phase::Running(run) if bound && !run.turn_id.is_empty() => {
                    Some(run.turn_id.clone())
                }
                _ => None,
            } {
                rt.screen_turn_id = Some(turn);
            }
            if !bound {
                rt.screen_turn_id = None;
            }
            rt.active_run = active;
            rt.stopping = stopping;
            rt.run_slot = if bound { run_slot } else { None };
            rt.session_alive = alive;
            rt.process_generation = pgen;
            rt.live_subagents = live_subagents;
        });
        if promote_changed && let Some(card) = self.host.inner.store.card(&self.id) {
            self.host.note_read_refreshed(&self.id);
            let _ = self
                .host
                .inner
                .cards_tx
                .send(crate::api::CardUpdate::Refreshed(Arc::new(
                    self.host.with_fence(card),
                )));
        }
    }
}

// The rest of the actor's methods, by topic: one more impl Actor block in each module.
mod accept;
mod begin_run;
mod clear_session;
mod engine_events;
mod finish;
mod handle;
mod handle_permits;
mod permit;
mod preparation;
mod resolve;
mod session;
mod started;
mod steer;
mod stop;
mod switch;
pub mod usage_limit;
pub use usage_limit::AutoResumeOutcome;
mod waits;

/// The persisted `request.opened` summary of a sign-in. It is constant: an engine message can
/// carry codes or tokens in forms no redaction reliably finds (URL paths, `mailto:`, brackets in
/// a path, bare codes), so none of it goes to `goat.jsonl`. The message and link stay in memory
/// only ([crate::core::SigninLink]).
const SIGNIN_SUMMARY: &str = "Sign in to continue";
/// Least time between two provider re-probes an engine's AuthRequired triggers on one thread.
const AUTH_REPROBE_EVERY: std::time::Duration = std::time::Duration::from_secs(5);
/// P0-01.8 (v1 #3973): the engine half. An engine passes its real provider write of memory it
/// was handed (a recalled block, a session's frozen memory) through this gate: under the memory
/// send fence (shared; a memory-off change holds it exclusively around storing the change) it
/// checks [memory_send_allowed] again, so no memory gathered before a change reaches the
/// provider after it. A turn on a session that carries frozen memory checks that session's
/// policy too: the engine may send the session's instructions with the turn.
/// Whether `now` differs from the refusal reported last (and remember it): a retry that is
/// refused the same way is reported once.
fn first_report<T: PartialEq>(last: &mut Option<T>, now: T) -> bool {
    if last.as_ref() == Some(&now) {
        return false;
    }
    *last = Some(now);
    true
}

#[cfg(test)]
mod first_report_tests;

/// A one-reply model override runs alone: the batch is that input alone when it comes first, or
/// stops before it (as a continuation does).
fn alone_with_override(mut batch: Vec<QueuedInput>) -> Vec<QueuedInput> {
    if let Some(at) = batch.iter().position(|q| q.model_override.is_some()) {
        batch.truncate(at.max(1));
    }
    batch
}

struct MemorySendGate {
    /// Weak: a provider session keeps its gate, and must not keep a shut-down host (and its
    /// store) alive through it.
    host: std::sync::Weak<super::Inner>,
    thread: ThreadId,
    /// Every policy the write's memory was gathered under (the turn's, the session's).
    policies: Vec<MemoryPolicy>,
    capability_policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
}

#[async_trait::async_trait]
impl crate::engine::SendGate for MemorySendGate {
    async fn acquire(&self) -> Result<crate::engine::SendPermit, crate::engine::SendRefused> {
        let Some(inner) = self.host.upgrade() else {
            return Err(crate::engine::SendRefused);
        };
        let host = Host { inner };
        let fence = host.inner.secrets.memory().send_fence_read().await;
        if capability_policy_current(&host, &self.thread, self.capability_policy)
            && self.policies.iter().all(|&(generation, ceiling)| {
                memory_send_allowed(&host, &self.thread, generation, ceiling)
            })
        {
            Ok(crate::engine::SendPermit::new(fence))
        } else {
            Err(crate::engine::SendRefused)
        }
    }
}

fn capability_policy_current(
    host: &Host,
    thread: &ThreadId,
    policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
) -> bool {
    policy.is_none_or(|(generation, caps)| {
        host.inner.secrets.memory().policy_generation_for(thread) == generation
            && crate::bot::capabilities::effective_thread_capabilities(host, thread) == caps
    })
}

/// P0-01.8: the memory policy (generation, ceiling) some memory was gathered under.
type MemoryPolicy = (u64, crate::memory::LaunchMemoryCeiling);

/// P0-01.8: a session's [EngineSession::withdraw_memory] call, running on its own task.
#[derive(Clone)]
struct SessionWithdrawal {
    /// Turns true once the call has answered (or failed, or reached its bound) and its result is
    /// recorded in [crate::core::memory_withdraw::MemoryWithdrawals].
    ended: tokio::sync::watch::Receiver<bool>,
    /// Set when a stop sent the engine's shutdown while the call still ran: its failure is then
    /// the stop's doing and is not counted.
    host_stopped: Arc<std::sync::atomic::AtomicBool>,
}

/// P0-01.8: why a session whose frozen memory was withdrawn stops, and why a run that found it
/// out in its send window ends without sending (its inputs go back to the queue and run on the
/// fresh session).
const MEMORY_WITHDRAWN_RESTART: &str =
    "memory was turned off: the engine session restarts without its memory before the next turn";
/// P0-01.8: why a session whose memory withdrawal failed or timed out is stopped (and a run on it
/// ends).
const MEMORY_WITHDRAWAL_FAILED: &str =
    "memory was turned off and the engine session could not drop it: the session stopped";

/// P0-01.8 (v1 #3973): whether memory gathered under `generation` and `ceiling` may still go to
/// the provider: memory is on, the thread's ceiling is the one it was gathered under, and no
/// memory-off or ceiling change happened in between (the policy generation did not move).
fn memory_send_allowed(
    host: &Host,
    thread: &ThreadId,
    generation: u64,
    ceiling: crate::memory::LaunchMemoryCeiling,
) -> bool {
    let memory = host.inner.secrets.memory();
    memory.policy_generation_for(thread) == generation
        && memory.is_enabled()
        && host.inner.settings.get().memory_enabled
        && crate::bot::capabilities::personal_memory_access(host, thread)
        && memory.thread_ceiling(thread) == ceiling
}

/// Queued work held by the session's terminal UI looks again this often when no terminal event
/// arrives (core offline or an event missed); normally a `finished` event wakes it at once.
const TUI_RECHECK: std::time::Duration = std::time::Duration::from_secs(30);
/// Item id prefix of a runless engine request (`SessionRequestOpened`): marks it across a
/// restart, when the session that raised it is gone.
pub(crate) const SESSION_REQUEST_ITEM_PREFIX: &str = "engine-session:";
/// `clientRequestId` prefix of an engine continuation input (`continuation:<key>`).
const CONTINUATION_PREFIX: &str = "continuation:";
/// Key prefix of a peer thread's send to a thread it did not launch (`mcp/remote_dispatch.rs`).
pub(crate) const FOREIGN_PEER_SEND: &str = "remote-other";

/// Turns of one engine session remembered for late items.
const TURN_RUNS_KEPT: usize = 64;

/// An engine-native subagent of the session: the turn it came from (unknown = `None`) and
/// when it reported its end, if it did.
struct LiveSubagent {
    origin: Option<String>,
    ended: Option<Instant>,
}

/// A subagent status after which nothing more happens.
fn is_terminal(status: goat2_contracts::TurnItemStatus) -> bool {
    use goat2_contracts::TurnItemStatus as S;
    matches!(
        status,
        S::Completed | S::Failed | S::Cancelled | S::Interrupted
    )
}

/// The parent's wake input for a child result. The clientRequestId names (child, child run).
pub(crate) fn wake_input(outcome: &ChildOutcome, child_title: &str) -> NewInput {
    let status = serde_json::to_value(&outcome.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let text = format!(
        "[child thread {} \"{}\" finished: {}]\n{}",
        outcome.child_thread_id, child_title, status, outcome.summary
    );
    NewInput {
        caller_run: None,
        from: InputSource::Child {
            thread_id: outcome.child_thread_id.clone(),
        },
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text,
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: None,
        client_request_id: format!(
            "child:{}:{}",
            outcome.child_thread_id,
            outcome
                .child_run_id
                .as_ref()
                .map_or("restart", |r| r.as_str())
        ),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
    }
}

/// The reason a failed engine start records: one "engine start failed:" prefix whatever the
/// error (a StartFailed error already names it in its Display).
fn start_failure(error: &crate::engine::EngineError) -> String {
    match error {
        crate::engine::EngineError::StartFailed(reason) => format!("engine start failed: {reason}"),
        other => format!("engine start failed: {other}"),
    }
}

/// The summary of the hold a run whose engine could not start opens: an agent may answer this
/// one over MCP (`thread.resend`), since nothing reached the engine (the screens match it too,
/// apps/web/src/host/cardSelectors.ts FAILED_START_SUMMARY).
pub(crate) const START_FAILED_SUMMARY: &str = "The engine could not start. Retry or drop?";

/// The resend request a run that never reached the engine opens (an engine start that failed
/// or was declined). Written before that run's run.finished in the same append: the store then
/// holds the run's still-queued inputs behind it (structure: Fold resend rule), and the person
/// chooses resend (safe, nothing was sent) or drop.
fn model_refused_hold(run_id: &RunId) -> LogEvent {
    let mut hold = start_failed_hold(run_id, None);
    if let LogEvent::RequestOpened(request) = &mut hold {
        request.summary =
            "The model could not run here, so nothing was sent. Retry or drop?".to_owned();
    }
    hold
}

/// `context` says why when the start failed after its missing worktree could not be restored.
fn start_failed_hold(run_id: &RunId, context: Option<String>) -> LogEvent {
    LogEvent::RequestOpened(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: crate::store::resend_request_id(run_id),
        run_id: Some(run_id.clone()),
        item_id: None,
        kind: RequestKind::Resend,
        summary: START_FAILED_SUMMARY.to_owned(),
        context,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    })
}

/// The item a stream the ending run cut off becomes: the streamed item's id, the text streamed so
/// far, status interrupted. Assistant text, reasoning and plan streams only: command and
/// file-change output belong to their tool's item, and an unknown kind has no body to fill. Ids
/// follow the drivers (Codex and ACP use the item id as message and plan id). The engine's ordinal
/// is unknown here: the item's place is its log line, just before the run's run.finished. Text over
/// the line limit moves to a blob in the store, as for any item.
fn cut_off_item(
    thread: &ThreadId,
    run: &ActiveRun,
    stream: super::StreamingText,
    now: &str,
) -> Option<ItemCompleted> {
    if stream.text.trim().is_empty() {
        return None;
    }
    let id = stream.item_id;
    let body = match stream.kind {
        ContentStreamKind::AssistantText => TurnItemBody::AssistantMessage {
            phase: None,
            delivery: None,
            message_id: MessageId::new(id.as_str()),
            text: stream.text,
            attachments: None,
            streaming: false,
        },
        ContentStreamKind::ReasoningText | ContentStreamKind::ReasoningSummaryText => {
            TurnItemBody::Reasoning {
                text: stream.text,
                streaming: false,
            }
        }
        ContentStreamKind::PlanText => TurnItemBody::ProposedPlan {
            plan_id: PlanId::new(id.as_str()),
            markdown: stream.text,
            streaming: false,
        },
        ContentStreamKind::CommandOutput
        | ContentStreamKind::FileChangeOutput
        | ContentStreamKind::WidgetHtml
        | ContentStreamKind::Unknown => return None,
    };
    Some(ItemCompleted {
        run_id: run.run_id.clone(),
        item: TurnItem {
            id,
            thread_id: thread.clone(),
            run_id: Some(run.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: (!run.turn_id.is_empty()).then(|| run.turn_id.clone()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Interrupted,
            title: None,
            started_at: (!stream.at.is_empty()).then_some(stream.at),
            completed_at: Some(now.to_owned()),
            updated_at: now.to_owned(),
            body,
        },
        engine_locator: None,
        blob: None,
    })
}

/// v1's worker profile `maxLanes` (packages/contracts/src/permissionProfiles.ts:43 @ 916b5ccc1b2):
/// a worker's native subagents may research and review (RoleTemplates.ts:64), although it cannot
/// start GOAT children.
const WORKER_NATIVE_SUBAGENTS: u32 = 3;

/// The most engine-native subagents a thread's engine may run (GOAT v1 goatclaw `maxLanes` as
/// `nativeSubagentLimit`, apps/server/src/orchestration-v2/goatSessionConfig.ts:10-26 @
/// 916b5ccc1b2), as v1 with goatclaw on (lane E): a person's thread gets its child budget
/// (`max_children`, default `DEFAULT_MAX_CHILDREN_PER_PARENT` = 32); a worker gets v1's worker
/// profile ([WORKER_NATIVE_SUBAGENTS]); a bot thread none, as v1's bot session
/// (`sessionNativeSubagentLimit` 0), and delegates through workers; a kind this build does not
/// know none (fail closed).
fn native_subagent_limit(kind: &goat2_contracts::ThreadKind, max_children: usize) -> u32 {
    match kind {
        goat2_contracts::ThreadKind::User => u32::try_from(max_children).unwrap_or(u32::MAX),
        goat2_contracts::ThreadKind::Worker => WORKER_NATIVE_SUBAGENTS,
        _ => 0,
    }
}

/// Resolves the per-worktree scratch directory (`GOAT_SCRATCH`) consistently with
/// `crate::worktree::directory::resolve_worktree_scratch_dir`.
///
/// Scoped to threads with an explicit `worktree_path` so non-worktree threads (e.g. `$HOME`) do
/// not create unmanaged scratch directories that worktree cleanup would never reclaim.
pub fn resolve_thread_scratch_dir(
    workspace: Option<&goat2_contracts::ThreadWorkspace>,
    _cwd: &str,
    home: Option<&std::path::Path>,
    data_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let target = workspace
        .and_then(|w| w.worktree_path.as_deref())
        .map(str::trim)
        .filter(|p| !p.is_empty())?;
    crate::worktree::directory::resolve_worktree_scratch_dir(
        home,
        &data_dir.join("worktrees"),
        std::path::Path::new(target),
    )
    .ok()
}

/// Injects `GOAT_SCRATCH` into an engine provider target's launch environment without overriding
/// an explicitly configured value.
pub(crate) fn inject_engine_workspace_env(
    target: &mut crate::engine::ProviderTarget,
    workspace: Option<&goat2_contracts::ThreadWorkspace>,
    cwd: &str,
    home: Option<&std::path::Path>,
    data_dir: &std::path::Path,
) {
    let Some(scratch_dir) = resolve_thread_scratch_dir(workspace, cwd, home, data_dir) else {
        return;
    };
    let _ = std::fs::create_dir_all(&scratch_dir);
    let launch = target.launch.get_or_insert_with(Default::default);
    launch
        .env
        .entry("GOAT_SCRATCH".to_owned())
        .or_insert_with(|| scratch_dir.to_string_lossy().into_owned());
}

/// Queued inputs no run carries yet.
fn pending_in(fold: &goat2_contracts::Fold) -> Vec<QueuedInput> {
    fold.queued_inputs
        .iter()
        .filter(|q| !fold.active_run_input_ids.contains(&q.input_id))
        .cloned()
        .collect()
}

/// Ambiguous deliveries wait for a person (a resend request or held inputs).
fn resend_blocked_in(fold: &goat2_contracts::Fold) -> bool {
    !fold.held_inputs.is_empty()
        || fold
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend)
}

#[cfg(test)]
mod authored_input_tests;

#[cfg(test)]
mod preparation_fence_tests;

#[cfg(test)]
mod native_subagent_limit_tests;

#[cfg(test)]
mod fork_guard_tests;

#[cfg(test)]
mod external_mcp_session_tests;

#[cfg(test)]
mod channel_priority_tests {
    use super::*;

    #[test]
    fn discord_and_telegram_sources_map_to_human_priority() {
        let discord = InputSource::Discord {
            connection_id: "d1".into(),
            guild_id: Some("g1".into()),
            channel_id: "c1".into(),
            thread_id: None,
            user_id: "u1".into(),
            message_id: "m1".into(),
        };
        let telegram = InputSource::Telegram {
            connection_id: "t1".into(),
            chat_id: "c1".into(),
            message_thread_id: None,
            user_id: "u1".into(),
            message_id: "m1".into(),
        };
        assert!(discord.is_human());
        assert!(telegram.is_human());
        assert_eq!(priority_of(&discord), Priority::Human);
        assert_eq!(priority_of(&telegram), Priority::Human);
        assert_eq!(priority_of(&InputSource::System), Priority::Background);
    }
}
