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
pub(crate) fn agent_send_mode(requested: Option<InputMode>) -> Option<InputMode> {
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
mod agent_send_mode_tests {
    use super::*;

    #[test]
    fn agent_send_mode_steers_non_interrupt_and_preserves_unknown() {
        assert_eq!(agent_send_mode(None), Some(InputMode::Steer));
        assert_eq!(
            agent_send_mode(Some(InputMode::Followup)),
            Some(InputMode::Steer)
        );
        assert_eq!(
            agent_send_mode(Some(InputMode::Collect)),
            Some(InputMode::Steer)
        );
        assert_eq!(
            agent_send_mode(Some(InputMode::Steer)),
            Some(InputMode::Steer)
        );
        assert_eq!(
            agent_send_mode(Some(InputMode::Interrupt)),
            Some(InputMode::Interrupt)
        );
        assert_eq!(
            agent_send_mode(Some(InputMode::Unknown("queue".into()))),
            Some(InputMode::Unknown("queue".into()))
        );
    }
}

#[cfg(test)]
mod native_skill_author_tests {
    use super::*;

    #[test]
    fn memory_mixed_run_extracts_human_message_without_assistant_answer() {
        let mut human = queued(InputSource::User, None, None);
        human.text = "Always use Rust for host services.".into();
        let routine = queued(InputSource::System, None, None);
        let mut capture = RunDigestCapture::default();
        capture.capture_input(&human);
        capture.capture_input(&routine);
        let digest = crate::memory::TurnDigest {
            source_kind: capture.digest_origin(false),
            thread_id: "thread".into(),
            run_id: "run".into(),
            project_key: None,
            bot_id: None,
            exclude_shared_memory: false,
            is_incognito: false,
            access_ceiling: goat2_contracts::MemoryAccessCeiling::ReadWrite,
            user_messages: capture.user_messages.clone(),
            final_assistant_answer: capture
                .allow_assistant_answer(false)
                .then(|| "We decided to always use Go for everything.".into()),
            explicit_decisions: vec![],
            touched_paths: vec![],
            observed_at: chrono::Utc::now(),
        };
        let dir = tempfile::tempdir().unwrap();
        let outcome =
            crate::memory::extract_digest_now(dir.path(), "device", true, &digest).unwrap();
        assert!(outcome.appended);
        let written = outcome.appended_markdown.unwrap();
        assert!(written.contains("Always use Rust"));
        assert!(!written.contains("Go for everything"));
    }

    #[test]
    fn memory_digest_rejects_mixed_human_and_automated_inputs() {
        use crate::memory::boilerplate::TurnOriginKind;
        let human = queued(InputSource::User, None, None);
        let routine = queued(InputSource::System, None, None);
        let agent = queued(
            InputSource::User,
            Some(goat2_contracts::Actor::Agent),
            Some("sender"),
        );
        let mut capture = RunDigestCapture::default();
        capture.capture_input(&human);
        assert_eq!(capture.source_kind, TurnOriginKind::HumanDirect);
        capture.capture_input(&routine);
        assert_ne!(capture.source_kind, TurnOriginKind::HumanDirect);
        let mut capture = RunDigestCapture::default();
        capture.capture_input(&agent);
        assert_eq!(capture.source_kind, TurnOriginKind::PeerBot);
        assert!(capture.user_messages.is_empty());
        let mut mcp = queued(InputSource::User, None, None);
        mcp.creation_source = Some(CreationSource::Mcp);
        let mut capture = RunDigestCapture::default();
        capture.capture_input(&mcp);
        assert_eq!(capture.source_kind, TurnOriginKind::BotApi);
        assert!(capture.user_messages.is_empty());
        let child = queued(
            InputSource::Child {
                thread_id: ThreadId::new("child"),
            },
            None,
            None,
        );
        let mut capture = RunDigestCapture::default();
        capture.capture_input(&child);
        assert_eq!(capture.digest_origin(false), TurnOriginKind::SubagentWorker);
        assert!(!capture.allow_assistant_answer(false));
    }

    fn queued(
        source: InputSource,
        created_by: Option<goat2_contracts::Actor>,
        sender: Option<&str>,
    ) -> QueuedInput {
        QueuedInput {
            input_id: InputId::new("input"),
            text: "check with $review".into(),
            mode: InputMode::Followup,
            source,
            attachments: vec![],
            context_records: vec![],
            created_by,
            sender_thread_id: sender.map(ThreadId::from),
            creation_source: None,
            model_override: None,
        }
    }

    #[test]
    fn only_local_people_and_local_agents_author_native_skill_mentions() {
        use goat2_contracts::Actor;
        let authored = |q: &QueuedInput| {
            super::super::side_chat::queued_engine_input(q, "")
                .authored_text
                .is_some()
        };
        // A person typing in this host's composer.
        assert!(authored(&queued(InputSource::User, None, None)));
        // A local agent's thread.start / thread.send names its own thread.
        assert!(authored(&queued(
            InputSource::User,
            Some(Actor::Agent),
            Some("thr_local")
        )));
        assert!(authored(&queued(
            InputSource::System,
            Some(Actor::Agent),
            Some("thr_local")
        )));
        // A peer's remote launch (remote_dispatch.rs: User + Agent, no local sender) and a
        // peer's remote send (System + Agent, no local sender, sender note in the text).
        assert!(!authored(&queued(
            InputSource::User,
            Some(Actor::Agent),
            None
        )));
        assert!(!authored(&queued(
            InputSource::System,
            Some(Actor::Agent),
            None
        )));
    }
}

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
fn compute_live_capability_mask(
    host: &Host,
    has_goat_tools: bool,
    screen_capable_driver: bool,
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
    let browser_capable = screen_base
        && host.inner.screen_relay.serves()
        && host.inner.screen_relay.is_attached()
        && !disabled_set.contains("browser");
    let computer_use_enabled = screen_base
        && host.inner.opts.app_engine.is_some()
        && settings.computer_use_enabled
        && !disabled_set.contains("computer-use");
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
        && host.inner.sandbox_probe.gate_reason().is_none()
        && crate::mcp::code_mode::static_native_code_mode(resolved_driver) == Some(false)
        && !disabled_set.contains("code-mode");
    crate::skills::builtin::SessionCapabilityMask {
        screen_capable,
        browser_capable,
        computer_use_enabled,
        code_mode_listed,
    }
}

pub(super) fn redact_approval_item(host: &Host, item: &mut goat2_contracts::TurnItem) {
    let values = &host.inner.approval_values;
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
    let values = &host.inner.approval_values;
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
mod screen_driver_tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use goat2_contracts::ProviderCapabilities;

    use crate::engine::{EngineError, EngineFactory, EngineHandle, SessionSpec, fake::FakeEngine};

    struct BareCustomFactory;

    #[async_trait]
    impl EngineFactory for BareCustomFactory {
        async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
            Err(EngineError::Unsupported("start".into()))
        }

        fn capabilities(&self) -> ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }
    }

    #[test]
    fn only_engines_with_trustworthy_approval_identity_get_screen() {
        // Fail-closed default for any custom/third-party factory that does not opt in.
        assert!(!BareCustomFactory.screen_approval_identity());

        // FakeEngine defaults to true and respects builder/setter overrides.
        let fake = FakeEngine::default();
        assert!(fake.screen_approval_identity());
        fake.set_screen_approval_identity(false);
        assert!(!fake.screen_approval_identity());
        fake.set_screen_approval_identity(true);
        assert!(fake.screen_approval_identity());
        let untrusted_fake = FakeEngine::default().with_screen_approval_identity(false);
        assert!(!untrusted_fake.screen_approval_identity());

        // Every built-in engine factory across all 11 drivers reports screen_approval_identity() == true.
        let dir = tempfile::tempdir().unwrap();
        let registry = crate::engine::acp::RegistrySource::new(dir.path()).unwrap();
        let sdk = crate::engine::sdk::sdk_factories(
            dir.path(),
            Some(goat2_engine_sdk::HelperLaunch::new(
                "node",
                "/opt/engine-helper/dist/main.js",
            )),
        );
        let built_ins: Vec<(&str, Arc<dyn EngineFactory>)> = vec![
            (
                "codex",
                Arc::new(crate::engine::codex::codex_factory(dir.path(), None)),
            ),
            (
                "claudeAgent",
                Arc::new(crate::engine::claude::claude_factory(dir.path(), None)),
            ),
            (
                "antigravity",
                Arc::new(crate::engine::acp::antigravity_factory(dir.path(), None)),
            ),
            (
                "grok",
                Arc::new(crate::engine::acp::grok_factory(dir.path(), None)),
            ),
            (
                "fx",
                Arc::new(crate::engine::acp::fx_factory(dir.path(), None)),
            ),
            ("acpRegistry", registry.factory("test-agent")),
            ("pi", sdk["pi"].clone()),
            ("omo", sdk["omo"].clone()),
            ("cursor", sdk["cursor"].clone()),
            ("opencode", sdk["opencode"].clone()),
            ("muse", sdk["muse"].clone()),
        ];
        for (driver, factory) in built_ins {
            assert!(
                factory.screen_approval_identity(),
                "{driver} must report screen_approval_identity() == true"
            );
        }
    }

    /// P0-01.8: which production engines pass memory-bearing writes through the host's send gate
    /// (EngineFactory::send_gate_support). A driver without it relies on the actor's own check
    /// right before the call (a window remains inside the engine). Each per-engine slice flips its
    /// entry here, red-first, together with its override; an entry that turns false again fails.
    #[test]
    fn production_engines_declare_their_send_gate_support() {
        let dir = tempfile::tempdir().unwrap();
        let registry = crate::engine::acp::RegistrySource::new(dir.path()).unwrap();
        let sdk = crate::engine::sdk::sdk_factories(
            dir.path(),
            Some(goat2_engine_sdk::HelperLaunch::new(
                "node",
                "/opt/engine-helper/dist/main.js",
            )),
        );
        let built_ins: Vec<(&str, Arc<dyn EngineFactory>, bool)> = vec![
            (
                "codex",
                Arc::new(crate::engine::codex::codex_factory(dir.path(), None)),
                true,
            ),
            (
                "claudeAgent",
                Arc::new(crate::engine::claude::claude_factory(dir.path(), None)),
                true,
            ),
            (
                "antigravity",
                Arc::new(crate::engine::acp::antigravity_factory(dir.path(), None)),
                true,
            ),
            (
                "grok",
                Arc::new(crate::engine::acp::grok_factory(dir.path(), None)),
                true,
            ),
            (
                "fx",
                Arc::new(crate::engine::acp::fx_factory(dir.path(), None)),
                true,
            ),
            ("acpRegistry", registry.factory("test-agent"), true),
            ("pi", sdk["pi"].clone(), true),
            ("omo", sdk["omo"].clone(), true),
            ("cursor", sdk["cursor"].clone(), true),
            // OpenCode is gated since the host withdraws the memory a live session keeps in the
            // OpenCode 2 server's 'goat' instructions entry (EngineSession::withdraw_memory).
            ("opencode", sdk["opencode"].clone(), true),
            ("muse", sdk["muse"].clone(), true),
        ];
        for (driver, factory, gated) in built_ins {
            assert_eq!(factory.send_gate_support(), gated, "{driver}");
        }
    }
}

/// A new input for a thread.
#[derive(Debug, Clone)]
pub struct NewInput {
    pub(crate) caller_run: Option<super::commands::CallerRun>,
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
    pub(crate) input: NewInput,
    pub(crate) pending: Box<crate::bot::escalation::Pending>,
    pub(crate) grant: crate::bot::escalation::Grant,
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
            Msg::RestartIfStale(_) => "restart_if_stale",
            Msg::StopIdleForWorkspace(_, _) => "stop_idle_for_workspace",
            Msg::StopForProviderLogout(_) => "stop_for_provider_logout",
            Msg::StopForCapabilityChange(..) => "stop_for_capability_change",
            Msg::Settled => "settled",
            Msg::MemoryLimit { .. } => "memory_limit",
            Msg::WithdrawMemory => "withdraw_memory",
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
fn switch_blocker(fold: &goat2_contracts::Fold, runless: bool) -> Option<&'static str> {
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
        || target_lines
            .iter()
            .any(|line| matches!(line.event, LogEvent::RunAccepted(_)))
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
mod compact_input_classification_tests {
    use super::*;
    use goat2_engine_api::EngineInputKind;

    fn queued() -> QueuedInput {
        QueuedInput {
            input_id: InputId::new("compact"),
            text: "/compact".into(),
            mode: InputMode::Followup,
            source: InputSource::User,
            attachments: vec![],
            context_records: vec![],
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            model_override: None,
        }
    }
    fn engine(q: &QueuedInput) -> crate::engine::EngineInput {
        crate::engine::EngineInput {
            kind: EngineInputKind::Prompt,
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            input_id: q.input_id.clone(),
            text: q.text.clone(),
            attachments: q.attachments.clone(),
        }
    }
    #[test]
    fn classifies_raw_queued_input_before_rendering_for_both_drivers() {
        for driver in [
            goat2_contracts::EngineDriver::Codex,
            goat2_contracts::EngineDriver::Pi,
            goat2_contracts::EngineDriver::Omo,
        ] {
            let plain = queued();
            let mut context = queued();
            context
                .context_records
                .push(goat2_contracts::ComposerContextRecord::App {
                    mention_id: "m".into(),
                    app_bundle_id: "test.app".into(),
                    name: None,
                });
            let mut attachment = queued();
            attachment
                .attachments
                .push(goat2_contracts::ChatAttachment {
                    kind: goat2_contracts::ChatAttachmentType::Image,
                    id: "a".into(),
                    name: "a.png".into(),
                    mime_type: "image/png".into(),
                    size_bytes: 3,
                    blob: None,
                });
            let batch = [plain, context, attachment];
            let mut inputs: Vec<_> = batch.iter().map(engine).collect();
            classify_engine_inputs(&driver, &batch, &mut inputs);
            assert!(matches!(inputs[0].kind, EngineInputKind::Compact { .. }));
            assert_eq!(inputs[1].kind, EngineInputKind::Prompt);
            assert_eq!(inputs[2].kind, EngineInputKind::Prompt);
            inputs[1].text.push_str("\n\nrendered context");
            assert_eq!(inputs[1].kind, EngineInputKind::Prompt);
            assert!(is_native_compaction(&driver, &batch[..1], false));
            assert!(!is_native_compaction(&driver, &batch[..1], true));
            assert!(!is_native_compaction(&driver, &batch[1..2], false));
            assert!(!is_native_compaction(&driver, &batch[2..3], false));
        }
    }

    #[test]
    fn leading_space_is_native_for_pi_and_omo_but_literal_for_codex() {
        let mut input = queued();
        input.text = "  /compact keep details".into();
        for driver in [
            goat2_contracts::EngineDriver::Pi,
            goat2_contracts::EngineDriver::Omo,
        ] {
            assert!(is_native_compaction(
                &driver,
                std::slice::from_ref(&input),
                false
            ));
        }
        assert!(!is_native_compaction(
            &goat2_contracts::EngineDriver::Codex,
            &[input],
            false
        ));
    }
}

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
mod stall_stop_fence_tests {
    use super::*;

    #[test]
    fn synthetic_actor_run_state_must_still_match_after_screen_fence() {
        let old = RunId::new("old");
        let replacement = RunId::new("replacement");
        assert!(stop_fence_matches(Some(&old), Some(&old)));
        assert!(!stop_fence_matches(Some(&old), None));
        assert!(!stop_fence_matches(Some(&old), Some(&replacement)));
        assert!(stop_fence_matches(None, Some(&replacement)));
    }
}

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
pub(crate) enum OwningBotResolution {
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
pub(crate) fn resolve_owning_bot_status(host: &Host, card: &ThreadCard) -> OwningBotResolution {
    let lookup_by_bot_id = |bot_id: &goat2_contracts::BotId| {
        host.inner
            .bots
            .lock()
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
pub(crate) fn resolve_owning_bot(
    host: &Host,
    card: &ThreadCard,
) -> Option<goat2_contracts::BotProfile> {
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
    /// When the armed provider-wait timer fires (one at a time; see [Self::arm_wait_check]).
    wait_timer_at: Option<Instant>,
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
    /// Set when a write to this thread's log fails. A failed write can leave the store refusing
    /// writes until restart, and an engine request nobody can see must not wait: the fenced
    /// thread stops its engine session and starts no run until the host restarts.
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
            self.host.inner.memory.on_session_ended();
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
        | Msg::StopForCapabilityChange(..)
        | Msg::RestartIfStale(..)
        | Msg::MemoryLimit { .. }
        | Msg::WithdrawMemory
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
        pgen: 0,
        held,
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
        not_before: None,
        disk_retry_until: None,
        disk_retry_wait: None,
        workspace_restoring: false,
        restore_failure: None,
        idle_gen: 0,
        wait_timer_at: None,
        auth_reprobed_at: None,
        session_signins: Vec::new(),
        preserved_signins: Vec::new(),
        signin_keys: Vec::new(),
        undeclined_signin_keys: Vec::new(),
        settled_signin_keys: std::collections::HashSet::new(),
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
            let label = format!("{msg:?}");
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
    let gone = || Refusal::new(Reason::ThreadNotFound, "thread not found");
    match msg {
        Msg::Fenced(_, inner) => refuse_deleted(*inner),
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
        Msg::StopForProviderLogout(reply) => drop(reply.send(false)),
        Msg::StopForCapabilityChange(_, reply) => drop(reply.send(Err(gone()))),
        Msg::StartQueued(_, reply) => drop(reply.send(Err(gone()))),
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
        InputSource::User | InputSource::Slack { .. } => Priority::Human,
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

    #[inline(never)]
    fn handle(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        if self.deleted {
            return self.handle_deleted(msg);
        }
        match msg_part(&msg) {
            0 => self.handle_lifecycle(msg),
            1 => self.handle_inputs(msg),
            2 => self.handle_controls(msg),
            3 => self.handle_permits(msg),
            _ => self.handle_engine_and_workspace(msg),
        }
    }

    #[inline(never)]
    fn handle_deleted(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                // A start answered after the delete: on_started sees the old pgen, shuts the engine
                // down and settles the host's start record (never left holding a process group).
                Msg::Started {
                    pgen,
                    start,
                    cwd,
                    result,
                    usage_epoch,
                    capabilities,
                    approval_guards,
                    frozen_l1,
                    resumed_memory_state,
                    memory_policy,
                    memory_free_instructions,
                } => {
                    self.on_started(StartedPayload {
                        pgen,
                        start,
                        cwd,
                        result,
                        usage_epoch,
                        capabilities,
                        approval_guards,
                        frozen_l1,
                        resumed_memory_state,
                        memory_policy,
                        memory_free_instructions,
                    })
                    .await;
                    self.pending_starts -= 1;
                }
                Msg::Forget => self.forgotten = true,
                other => refuse_deleted(other),
            }
        })
    }

    #[inline(never)]
    fn handle_lifecycle(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                // The mailbox loop unwraps the one wrapper `ask` adds; a nested one is never sent. It
                // is dropped unanswered (fail closed) rather than handled here: a recursive
                // `self.handle(..)` would keep a whole handle future on the stack in debug builds.
                Msg::Fenced(_, inner) => drop(inner),
                Msg::Delete(reply) => {
                    // v1 cancels queued, starting and active runs (ThreadDeletion.ts:70-88). A run
                    // going ends as interrupted, so a waiting parent hears the child ended
                    // (after_run); a slot wait is withdrawn and a start in progress is fenced, as
                    // stop() does.
                    self.settle_after = None;
                    match self.phase {
                        Phase::Running(_) => {
                            self.finish_run(
                                RunOutcome::Interrupted,
                                Some("the thread was deleted".to_owned()),
                            )
                            .await;
                        }
                        Phase::WaitingPermit | Phase::Starting(_) => {
                            let _ = self.stop(true).await;
                        }
                        Phase::Idle => {}
                    }
                    self.stop_session("deleted").await;
                    self.host.inner.memory_withdrawals.forget(&self.id);
                    self.set_held(false);
                    // A queued start still deciding (its engine start admitted) never starts now:
                    // answer it here, since a deleted actor answers nothing else until it ends, which
                    // waits for that engine start.
                    self.start_only = None;
                    if let Some(reply) = self.start_reply.take() {
                        let _ = reply.send(Err(Refusal::new(
                            Reason::ThreadNotFound,
                            "the thread was deleted",
                        )));
                    }
                    self.deleted = true;
                    let _ = reply.send(Ok(()));
                }
                // Only sent after Msg::Delete (handled above for a deleted actor).
                Msg::Forget => {}
                Msg::AcquireForkHead {
                    id,
                    expected_engine_ref,
                    expected_seq,
                    reply,
                } => {
                    let valid = matches!(self.phase, Phase::Idle)
                            && !self.held
                            && !self.is_fenced()
                            && !self.resend_blocked()
                            && self.fork_holds.is_empty()
                            // Queued input could otherwise advance the native head while it is held.
                            && self.pending().is_empty()
                            && self.host.inner.store.card(&self.id).is_some_and(|card| {
                                card.engine_ref.as_ref() == Some(&expected_engine_ref)
                            })
                            && self.host.inner.store.last_seq(&self.id) == Some(expected_seq);
                    if valid {
                        self.fork_holds.insert(id.clone());
                        if reply.send(Ok(())).is_err() {
                            self.fork_holds.remove(&id);
                            self.maybe_start();
                        }
                    } else {
                        let _ = reply.send(Err(Refusal::new(
                            Reason::NotAvailable,
                            "source head is busy or changed",
                        )));
                    }
                }
                Msg::ReleaseForkHead { id } => {
                    if self.fork_holds.remove(&id) {
                        self.apply_deferred_bot_switch().await;
                        self.maybe_start();
                    }
                }
                Msg::Interrupt {
                    run_id,
                    hold,
                    reason,
                    stopped_by,
                    cascade,
                    reply,
                } => {
                    if let Some(refused) = brain_refusal() {
                        let _ = reply.send(Err(refused));
                        return;
                    }
                    // Refused (nothing interrupted) when the fence wait outlasted the brain permit.
                    let outcome = self
                        .interrupt(run_id, hold, reason, stopped_by, cascade)
                        .await;
                    let _ = reply.send(outcome);
                }
                Msg::StopStalled {
                    run_id,
                    last_activity_at,
                    reply,
                } => {
                    let matches_run =
                        matches!(&self.phase, Phase::Running(run) if run.run_id == run_id);
                    let result = if matches_run
                        && crate::bot::watchdog::stall_can_stop(
                            &self.host,
                            &self.id,
                            &run_id,
                            &last_activity_at,
                        ) {
                        self.stop_inner_fenced(true, true, false, Some(&run_id))
                            .await
                    } else {
                        Ok(None)
                    };
                    let _ = reply.send(result);
                }
                Msg::InterruptWithCeiling {
                    run_id,
                    hold,
                    reason,
                    stopped_by,
                    ceiling,
                    reply,
                } => {
                    if let Some(refused) = brain_refusal() {
                        let _ = reply.send(Err(refused));
                        return;
                    }
                    let result = self
                        .interrupt_with_ceiling(run_id, hold, reason, stopped_by, ceiling)
                        .await;
                    let _ = reply.send(result);
                }
                Msg::Stop { hold, reply } => {
                    if let Some(refused) = brain_refusal() {
                        if let Some(reply) = reply {
                            let _ = reply.send(Err(refused));
                        }
                        return;
                    }
                    // Refused (nothing stopped) when the fence wait outlasted the brain permit.
                    let stopped = match self.stop(hold).await {
                        Ok(stopped) => stopped,
                        Err(refused) => {
                            if let Some(reply) = reply {
                                let _ = reply.send(Err(refused));
                            }
                            return;
                        }
                    };
                    if let Err(error) = super::pr_watch::end_thread(&self.host, &self.id).await {
                        tracing::warn!(thread = %self.id, %error, "could not stop pull request watches");
                    }
                    if let Err(error) = self.cancel_watch_wakes(None) {
                        tracing::warn!(thread = %self.id, error = %error.message, "could not cancel pull request wakes");
                    }
                    if let Some(reply) = reply {
                        let _ = reply.send(Ok(stopped));
                    }
                }
                Msg::StopCascade { hold } => {
                    let _ = self.stop_inner(hold, false, hold).await;
                    if let Err(error) = super::pr_watch::end_thread(&self.host, &self.id).await {
                        tracing::warn!(thread = %self.id, %error, "could not stop pull request watches");
                    }
                    if let Err(error) = self.cancel_watch_wakes(None) {
                        tracing::warn!(thread = %self.id, error = %error.message, "could not cancel pull request wakes");
                    }
                }
                Msg::CancelTask {
                    reason,
                    stopped_by,
                    reply,
                } => {
                    // Refused (nothing cancelled) when the fence wait outlasted the brain permit.
                    let outcome = self.cancel_task(reason, stopped_by).await;
                    let _ = reply.send(outcome);
                }
                Msg::StopIdleForWorkspace(expected_generation, reply) => {
                    // A cleanup of the Pool's main bot whose brain permit ran out: nothing is stopped.
                    if let Some(refused) = brain_refusal() {
                        let _ = reply.send(Err(refused));
                        return;
                    }
                    self.prune_ended_subagents();
                    let busy = expected_generation.is_some_and(|generation| {
                        self.session.as_ref().is_none_or(|s| s.pgen != generation)
                    }) || !matches!(self.phase, Phase::Idle)
                        || self.pending_starts > 0
                        || !self.pending().is_empty()
                        || !self.session_requests.is_empty()
                        || !self.live_subagents.is_empty();
                    if busy {
                        let _ = reply.send(Err(Refusal::new(Reason::NotAllowed, "thread is busy")));
                    } else {
                        let cwd_changed = self.session.as_ref().is_some_and(|s| {
                            self.host.inner.store.card(&self.id).is_some_and(|c| {
                                s.cwd != crate::worktree::wiring::engine_in_workspace(&c).cwd
                            })
                        });
                        if self.session.is_some() {
                            self.stop_session(if cwd_changed {
                                "workspace changed"
                            } else {
                                "workspace restored"
                            })
                            .await;
                        }
                        let _ = reply.send(Ok(()));
                    }
                }
                Msg::StopForProviderLogout(reply) => {
                    let had_active = !matches!(self.phase, Phase::Idle);
                    let had_session = self.session.is_some() || had_active;
                    let had_queued = !self.pending().is_empty();
                    // Hold the queue before ending the active run so `finish_run`'s `maybe_start()`
                    // cannot immediately admit a queued follow-up and respawn the provider session.
                    if had_active || had_queued {
                        self.set_held(true);
                    }
                    match self.phase {
                        Phase::Running(_) => {
                            self.finish_run(
                                RunOutcome::Interrupted,
                                Some("provider signed out".to_owned()),
                            )
                            .await;
                        }
                        Phase::WaitingPermit | Phase::Starting(_) => {
                            let _ = self.stop(true).await;
                        }
                        Phase::Idle => {}
                    }
                    if self.session.is_some() {
                        self.stop_session("provider signed out").await;
                    }
                    let _ = reply.send(had_session);
                }
                Msg::StopForCapabilityChange(reason, reply) => {
                    let result = self
                        .cancel_task(
                            Some(reason.clone()),
                            Some(goat2_contracts::StoppedBy::CapabilitiesChanged),
                        )
                        .await;
                    if result.is_ok() {
                        if matches!(self.phase, Phase::Running(_)) {
                            self.finish_run(RunOutcome::Interrupted, Some(reason)).await;
                        }
                        if self.session.is_some() {
                            self.stop_session("bot capabilities changed").await;
                        }
                    }
                    let _ = reply.send(result.map(|_| ()));
                }
                Msg::RestartIfStale(reply) => {
                    // Busy threads are skipped: the check in on_permit catches them before their
                    // next turn. An ask read after its deadline (the asker gave up and counted it
                    // as not stopped) is skipped too.
                    let stop = !reply.is_closed()
                        && matches!(self.phase, Phase::Idle)
                        && self.pending_starts == 0
                        && self.stale_session_restartable();
                    if stop {
                        tracing::info!(thread = %self.id, "the provider program changed: stopping the idle engine session");
                        self.stop_session("the provider program changed").await;
                    }
                    let _ = reply.send(Ok(stop));
                }
                Msg::MemoryLimit { pgen, bytes } => {
                    if pgen == self.pgen && self.session.is_some() {
                        self.host.inner.stall.note(
                            "memory_limit",
                            serde_json::json!({ "thread": self.id, "rssBytes": bytes }),
                        );
                        self.stop_session("memory_limit").await;
                        if matches!(self.phase, Phase::Running(_)) {
                            self.finish_run(RunOutcome::Failed, Some("memory_limit".to_owned()))
                                .await;
                        }
                    }
                }
                Msg::WithdrawMemory => self.withdraw_session_memory(),
                Msg::MemoryWithdrawalFailed { pgen } => {
                    if pgen == self.pgen && self.session.is_some() {
                        self.stop_session(MEMORY_WITHDRAWAL_FAILED).await;
                        if matches!(self.phase, Phase::Running(_)) {
                            self.finish_run(
                                RunOutcome::Failed,
                                Some(MEMORY_WITHDRAWAL_FAILED.to_owned()),
                            )
                            .await;
                        }
                    }
                }
                _ => unreachable!("msg_part routed non-lifecycle message to handle_lifecycle"),
            }
        })
    }

    #[inline(never)]
    fn handle_inputs(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                Msg::Input(input, reply) | Msg::TracedInput(input, reply, _) => {
                    let wait_wake = matches!(input.from, InputSource::System)
                        && input.client_request_id.starts_with("bot-wait:");
                    let _wake_fence = if wait_wake {
                        match crate::bot::waits::claim_wake_fence(
                            &self.host,
                            &self.id,
                            &input.client_request_id,
                        ) {
                            Some(guard) => Some(guard),
                            None => {
                                let _ = reply.send(Err(Refusal::new(
                                    Reason::NotAvailable,
                                    "wait wake fence expired",
                                )));
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    // The wait outbox may replay after acceptance but before its removal is durable.
                    // This check runs in the actor, serialized with input acceptance.
                    let prior = if wait_wake {
                        let store = self.host.store().clone();
                        let thread = self.id.clone();
                        let request = input.client_request_id.clone();
                        tokio::task::spawn_blocking(move || {
                            store.read_after(&thread, 0).map(|lines| {
                                lines.into_iter().find_map(|line| match line.event {
                                    LogEvent::InputAccepted(accepted)
                                        if accepted.client_request_id == request
                                            && matches!(accepted.from, InputSource::System) =>
                                    {
                                        Some(InputAck {
                                            input_id: accepted.input_id,
                                            run_id: None,
                                        })
                                    }
                                    _ => None,
                                })
                            })
                        })
                        .await
                        .map_err(|_| Refusal::new(Reason::Internal, "failed to check wait wake"))
                        .and_then(|result| {
                            result.map_err(|_| {
                                Refusal::new(Reason::Internal, "failed to read wait wake")
                            })
                        })
                    } else {
                        Ok(None)
                    };
                    let result = if wait_wake
                        && !crate::bot::waits::wake_fence_valid(&self.host, &self.id)
                    {
                        Err(Refusal::new(
                            Reason::NotAvailable,
                            "wait wake brain fence expired",
                        ))
                    } else {
                        match prior {
                            Ok(Some(ack)) => Ok(ack),
                            Ok(None) => match self.check_tui_free().await {
                                Ok(())
                                    if wait_wake
                                        && !crate::bot::waits::wake_fence_valid(
                                            &self.host, &self.id,
                                        ) =>
                                {
                                    Err(Refusal::new(
                                        Reason::NotAvailable,
                                        "wait wake brain fence expired",
                                    ))
                                }
                                Ok(()) => self.accept(input).await,
                                Err(refusal) => Err(refusal),
                            },
                            Err(refusal) => Err(refusal),
                        }
                    };
                    let _ = reply.send(result);
                }
                Msg::InputWithCeiling(input, ceiling, reply) => {
                    let result = match self.check_tui_free().await {
                        Ok(()) => {
                            self.accept_with_ceiling(
                                input,
                                Vec::new(),
                                false,
                                Some(ceiling),
                                None,
                                None,
                            )
                            .await
                        }
                        Err(refusal) => Err(refusal),
                    };
                    let _ = reply.send(result);
                }
                Msg::ApprovedInput(delivery, reply) => {
                    let result = self.accept_approved(delivery).await;
                    let _ = reply.send(result);
                }
                Msg::Wake(input, reply) => {
                    let automatic = input.client_request_id.starts_with("pr-watch:");
                    let is_progress_wake =
                        input.client_request_id.starts_with("pr-watch:progress:");
                    // Concurrent sweeps can both find the same persisted pending wake. The actor
                    // serializes this check with admission, so replay never appends it twice.
                    let prior = if automatic {
                        let store = self.host.store().clone();
                        let thread = self.id.clone();
                        let request = input.client_request_id.clone();
                        tokio::task::spawn_blocking(move || {
                            store.read_after(&thread, 0).map(|lines| {
                                lines.into_iter().find_map(|line| match line.event {
                                    LogEvent::InputAccepted(accepted)
                                        if accepted.client_request_id == request =>
                                    {
                                        Some(InputAck {
                                            input_id: accepted.input_id,
                                            run_id: None,
                                        })
                                    }
                                    _ => None,
                                })
                            })
                        })
                        .await
                        .map_err(|_| Refusal::new(Reason::Internal, "failed to check watch wake"))
                        .and_then(|result| {
                            result.map_err(|_| {
                                Refusal::new(Reason::Internal, "failed to read watch wake")
                            })
                        })
                    } else {
                        Ok(None)
                    };
                    let result = match prior {
                        Ok(Some(ack)) => Ok(ack),
                        Ok(None) => self.accept_with(input, Vec::new(), automatic).await,
                        Err(error) => Err(error),
                    };
                    if is_progress_wake && let Ok(ref ack) = result {
                        self.progress_wake_inputs.insert(ack.input_id.clone());
                    }
                    let _ = reply.send(result);
                }
                Msg::CancelWatchWakes(ids, reply) => {
                    let _ = reply.send(self.cancel_watch_wakes(Some(&ids)));
                }
                Msg::TuiReleased => {
                    self.tui_wait_armed = false;
                    self.maybe_start();
                }
                Msg::OpenTui(size, reply) => {
                    let result = self.open_tui(size).await;
                    let _ = reply.send(result);
                }
                Msg::ResumeQueue(reply) => {
                    let result = self.check_tui_free().await;
                    if result.is_ok() {
                        self.set_held(false);
                        self.apply_deferred_bot_switch().await;
                        self.maybe_start();
                    }
                    let _ = reply.send(result);
                }
                Msg::StartQueued(input_id, reply) => self.start_queued(input_id, reply).await,
                Msg::Queue(edit, reply) => {
                    let result = self.edit_queue(edit).await;
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::Promote(reply) => {
                    let result = self.promote().await;
                    let _ = reply.send(result);
                }
                Msg::ChildResult {
                    outcome,
                    delivered_in_wait,
                } => self.child_result(outcome, delivered_in_wait).await,
                _ => unreachable!("msg_part routed non-input message to handle_inputs"),
            }
        })
    }

    #[inline(never)]
    fn handle_controls(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                Msg::SwitchProvider {
                    selection,
                    defer_if_busy,
                    runtime_mode,
                    follow_up_mode,
                    reply,
                } => {
                    #[cfg(test)]
                    super::commands::pause_test_memory(&format!("switch-pause:{}", self.id)).await;
                    let result = self
                        .switch_provider(selection, defer_if_busy, runtime_mode, follow_up_mode)
                        .await;
                    let _ = reply.send(result);
                }
                Msg::ReconcileBotProvider {
                    bot_id,
                    selection,
                    expected_profile,
                    expected,
                    reply,
                } => {
                    #[cfg(test)]
                    super::commands::pause_test_memory(&format!("switch-pause:{}", self.id)).await;
                    let providers = &self.host.inner.providers;
                    let still_wanted = !self.host.is_shutting_down()
                        && self.host.bot(&bot_id).is_some_and(|bot| {
                            bot.archived_at.is_none()
                                && bot.session_thread_id == self.id
                                && bot.default_model_selection == expected_profile
                        })
                        && self.host.inner.store.card(&self.id).is_some_and(|card| {
                            crate::bot::registry::thread_selection(&card) == expected
                        })
                        && providers
                            .instance(selection.instance_id.as_str())
                            .is_some_and(|instance| instance.enabled)
                        && providers
                            .model_elsewhere(selection.instance_id.as_str(), &selection.model)
                            .is_none()
                        // The catalog may have changed since the pass checked it: the selection must
                        // still run as chosen (no stripped options, no other model).
                        && matches!(
                            crate::bot::models::deferred_selection(&self.host, &selection),
                            Ok(Some(ref valid)) if *valid == selection
                        );
                    let result = if still_wanted {
                        self.switch_provider(selection, true, None, None).await
                    } else {
                        Ok(())
                    };
                    let _ = reply.send(result);
                }
                Msg::ChangeThread(changed, reply) => {
                    let result = if self.host.inner.store.card(&self.id).is_none() {
                        Err(Refusal::new(Reason::ThreadNotFound, "thread not found"))
                    } else {
                        self.host
                            .append(&self.id, vec![LogEvent::ThreadChanged(changed)])
                            .map(|_| ())
                            .map_err(|e| match e {
                                crate::store::StoreError::ThreadMissing(id) => Refusal::new(
                                    Reason::ThreadNotFound,
                                    format!("thread {id} not found"),
                                ),
                                other => Refusal::new(Reason::Internal, other.to_string()),
                            })
                    };
                    let _ = reply.send(result);
                }
                Msg::GoalControl { action, reply } => {
                    if let Some(fut) = self.on_goal_control(action, reply) {
                        fut.await;
                    }
                }
                Msg::Resolve(resolution, reply) => {
                    let result = if crate::bot::escalation::is_request(&resolution.request_id) {
                        Err(Refusal::new(
                            Reason::NotAllowed,
                            "this approval requires a person in the local app",
                        ))
                    } else {
                        self.resolve(resolution).await
                    };
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::ResolveEscalation(resolution, reply) => {
                    let result = if crate::bot::escalation::is_request(&resolution.request_id) {
                        self.resolve(resolution).await
                    } else {
                        Err(Refusal::new(
                            Reason::NotAllowed,
                            "invalid escalation approval",
                        ))
                    };
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::ResolveWithCeiling(resolution, ceiling, reply) => {
                    let result = if crate::bot::escalation::is_request(&resolution.request_id) {
                        Err(Refusal::new(
                            Reason::NotAllowed,
                            "this approval requires a person in the local app",
                        ))
                    } else {
                        match self.host.inner.store.card(&self.id) {
                            None => Err(Refusal::new(Reason::ThreadNotFound, "thread not found")),
                            Some(card)
                                if crate::bot::routing::exceeds(
                                    &ceiling,
                                    &card.engine.runtime_mode,
                                ) =>
                            {
                                Err(Refusal::new(
                                    Reason::RuntimeModeEscalationDenied,
                                    format!(
                                        "Thread {} runs in {} mode, above the caller's {} mode; nothing was changed.",
                                        card.id,
                                        card.engine.runtime_mode.as_str(),
                                        ceiling.as_str()
                                    ),
                                ))
                            }
                            Some(_) => self.resolve(resolution).await,
                        }
                    };
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::Organize(op, reply) => {
                    let result = self.organize(op).await;
                    if result
                        .as_ref()
                        .is_ok_and(|card| !super::pr_watch::eligible(Some(card)))
                    {
                        match super::pr_watch::end_thread(&self.host, &self.id).await {
                            Ok(ids) => {
                                if let Err(error) = self.cancel_watch_wakes(Some(&ids)) {
                                    tracing::warn!(thread = %self.id, error = %error.message, "could not cancel pull request wakes");
                                }
                            }
                            Err(error) => {
                                tracing::warn!(thread = %self.id, %error, "could not stop pull request watches")
                            }
                        }
                    }
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::OrganizeWithCeiling(op, ceiling, reply) => {
                    let result = self.organize_with_ceiling(op, Some(ceiling)).await;
                    if result
                        .as_ref()
                        .is_ok_and(|card| !super::pr_watch::eligible(Some(card)))
                    {
                        match super::pr_watch::end_thread(&self.host, &self.id).await {
                            Ok(ids) => {
                                if let Err(error) = self.cancel_watch_wakes(Some(&ids)) {
                                    tracing::warn!(thread = %self.id, error = %error.message, "could not cancel pull request wakes");
                                }
                            }
                            Err(error) => {
                                tracing::warn!(thread = %self.id, %error, "could not stop pull request watches")
                            }
                        }
                    }
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::ArmSettleAfter { run_id, reply } => {
                    // The run is going (or published and still starting: no steer yet). A repeat
                    // re-arms the same run (v1: it settles that run once however often it is
                    // armed); steers count from the newest request.
                    let steers = match &self.phase {
                        Phase::Running(run) if run.run_id == run_id => {
                            Some((run.steers.accepted, run.steered.clone()))
                        }
                        _ if self
                            .host
                            .runtime_of(&self.id)
                            .and_then(|rt| rt.active_run)
                            .as_ref()
                            == Some(&run_id) =>
                        {
                            Some((0, Vec::new()))
                        }
                        _ => None,
                    };
                    let ended = self
                        .last_run_end
                        .clone()
                        .filter(|(ended, ..)| *ended == run_id);
                    let armed = if let Some((steers, unread)) = steers {
                        self.settle_after = Some(SettleAfter {
                            run_id,
                            steers,
                            unread,
                            run_done: false,
                            deadline: Instant::now() + SETTLE_AFTER_RUN_WAIT,
                        });
                        true
                    } else if let Some((ended, outcome, steers)) = ended {
                        // The run ended just before this reached the actor: decide as at its end
                        // (no steer can follow the request).
                        self.settle_after = Some(SettleAfter {
                            run_id: ended.clone(),
                            steers: steers.accepted,
                            unread: Vec::new(),
                            run_done: false,
                            deadline: Instant::now() + SETTLE_AFTER_RUN_WAIT,
                        });
                        self.settle_after_run_ended(&ended, &outcome, &steers);
                        self.try_settle_after().await;
                        true
                    } else {
                        false
                    };
                    let _ = reply.send(Ok(armed));
                }
                Msg::Settled => {
                    let settled = self.host.inner.store.card(&self.id).is_some_and(|c| {
                        c.settled_override == Some(goat2_contracts::SettledOverride::Settled)
                    });
                    if settled {
                        match super::pr_watch::end_thread(&self.host, &self.id).await {
                            Ok(ids) => {
                                if let Err(error) = self.cancel_watch_wakes(Some(&ids)) {
                                    tracing::warn!(thread = %self.id, error = %error.message, "could not cancel pull request wakes");
                                }
                            }
                            Err(error) => {
                                tracing::warn!(thread = %self.id, %error, "could not stop pull request watches")
                            }
                        }
                    }
                    if settled && matches!(self.phase, Phase::Idle) && self.session.is_some() {
                        self.stop_session("settled").await;
                    }
                }
                _ => unreachable!("msg_part routed non-control message to handle_controls"),
            }
        })
    }

    #[inline(never)]
    fn handle_permits(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                Msg::Permit(permit) => {
                    if let Some(card) = self
                        .host
                        .inner
                        .store
                        .card(&self.id)
                        .filter(|c| effective_card_plan(&self.host, c))
                    {
                        let host = self.host.clone();
                        let tx = self.tx.clone();
                        let generation = self.permit_generation;
                        let task = tokio::spawn(async move {
                            let reason = unsupported_plan_reason(&host, &card).await;
                            let _ = tx.send(Msg::PlanPermit {
                                generation,
                                permit,
                                engine: card.engine,
                                reason,
                            });
                        });
                        self.plan_probe_wait = Some(task.abort_handle());
                        self.host.track(&task);
                    } else {
                        self.on_permit(permit).await;
                    }
                }
                Msg::DiskPermit {
                    generation,
                    permit,
                    inputs,
                    cwd,
                    fresh,
                } => {
                    if generation == self.permit_generation
                        && matches!(self.phase, Phase::WaitingPermit)
                    {
                        self.permit_wait = None;
                        let for_goal = self.pending_goal_control.is_some();
                        let current = self.host.inner.store.card(&self.id);
                        let same_cwd = current.as_ref().is_some_and(|card| {
                            crate::worktree::wiring::engine_in_workspace(card).cwd == cwd
                        });
                        let current_inputs: Vec<_> = self
                            .batch_from(&self.pending())
                            .iter()
                            .map(|input| input.input_id.clone())
                            .collect();
                        if self.host.new_run_pressure_held() {
                            if for_goal {
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                                drop(permit);
                                self.fail_pending_goal_control(
                                    Reason::NotAvailable,
                                    "resource pressure held this start",
                                );
                            } else {
                                self.requeue_overflow(permit);
                            }
                        } else if !fresh {
                            self.delay_disk_retry();
                            if for_goal {
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                                drop(permit);
                                self.fail_pending_goal_control(
                                    Reason::NotAvailable,
                                    "disk space preflight refused this start",
                                );
                            } else {
                                self.requeue_overflow(permit);
                            }
                        } else if same_cwd
                            && (for_goal || inputs == current_inputs)
                            && !self.host.is_shutting_down()
                        {
                            self.on_checked_permit(permit).await;
                        } else {
                            self.phase = Phase::Idle;
                            self.workspace_hold = None;
                            drop(permit);
                            self.fail_pending_goal_control(
                                Reason::NotAvailable,
                                "goal control cannot start right now",
                            );
                            self.maybe_start();
                        }
                    }
                }
                Msg::DiskStartSlot {
                    pgen,
                    inputs,
                    cwd,
                    fresh,
                    reply,
                } => {
                    let for_goal = self.pending_goal_control.is_some();
                    let current_inputs: Vec<_> = self
                        .batch_from(&self.pending())
                        .iter()
                        .map(|input| input.input_id.clone())
                        .collect();
                    let same_cwd = self.host.inner.store.card(&self.id).is_some_and(|card| {
                        crate::worktree::wiring::engine_in_workspace(&card).cwd == cwd
                    });
                    let current = pgen == self.pgen && matches!(self.phase, Phase::Starting(_));
                    let overflow = self.host.new_run_pressure_held();
                    let valid = current
                        && (for_goal || inputs == current_inputs)
                        && same_cwd
                        && fresh
                        && !overflow
                        && !self.is_fenced()
                        && (for_goal || !(self.held && self.start_only.is_none()))
                        && (for_goal || !self.resend_blocked())
                        && !self.host.is_shutting_down();
                    if current && !valid {
                        if !fresh && !overflow {
                            self.delay_disk_retry();
                        }
                        self.pgen = self.pgen.wrapping_add(1);
                        self.phase = Phase::Idle;
                        self.workspace_hold = None;
                        self.fail_pending_goal_control(
                            Reason::NotAvailable,
                            "goal control cannot start right now",
                        );
                        self.withdraw_starts();
                        self.maybe_start();
                    }
                    let _ = reply.send(valid);
                }
                Msg::OverflowDuringStart { pgen } => {
                    if pgen == self.pgen && matches!(self.phase, Phase::Starting(_)) {
                        self.pgen = self.pgen.wrapping_add(1);
                        self.phase = Phase::Idle;
                        self.workspace_hold = None;
                        self.fail_pending_goal_control(
                            Reason::NotAvailable,
                            "resource pressure held this start",
                        );
                        self.withdraw_starts();
                        self.maybe_start();
                    }
                }
                Msg::PlanPermit {
                    generation,
                    permit,
                    engine,
                    reason,
                } => {
                    if generation == self.permit_generation
                        && matches!(self.phase, Phase::WaitingPermit)
                    {
                        let current = self.host.inner.store.card(&self.id);
                        let reason = reason.or_else(|| {
                            (!current.as_ref().is_some_and(|card| {
                                card.engine == engine && effective_card_plan(&self.host, card)
                            }))
                            .then(|| {
                                "thread configuration changed while checking Plan mode; retry the input"
                                    .to_owned()
                            })
                        });
                        if let Some(reason) = reason {
                            if self.pending_goal_control.is_some() {
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                                drop(permit);
                                self.fail_pending_goal_control(Reason::NotAvailable, reason);
                            } else {
                                self.fail_before_send(permit, &reason).await;
                            }
                        } else {
                            self.on_permit(permit).await;
                        }
                    }
                }
                _ => unreachable!("msg_part routed non-permit message to handle_permits"),
            }
        })
    }

    #[inline(never)]
    fn handle_engine_and_workspace(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                Msg::Started {
                    pgen,
                    start,
                    cwd,
                    result,
                    usage_epoch,
                    capabilities,
                    approval_guards,
                    frozen_l1,
                    resumed_memory_state,
                    memory_policy,
                    memory_free_instructions,
                } => {
                    self.on_started(StartedPayload {
                        pgen,
                        start,
                        cwd,
                        result,
                        usage_epoch,
                        capabilities,
                        approval_guards,
                        frozen_l1,
                        resumed_memory_state,
                        memory_policy,
                        memory_free_instructions,
                    })
                    .await;
                    self.pending_starts -= 1;
                }
                Msg::Engine { pgen, event } => {
                    if pgen == self.pgen {
                        self.on_engine(event).await;
                    }
                }
                Msg::Tick => self.maybe_start(),
                Msg::WorkspaceRecreated(result) => {
                    self.workspace_restoring = false;
                    // A session left from before the folder went runs in a deleted folder: it never
                    // takes the next turn, whether the restore worked or not (a failed one must end
                    // in Retry or drop, never in that process).
                    if matches!(self.phase, Phase::Idle) && self.session.is_some() {
                        self.stop_session("the worktree folder was removed").await;
                    }
                    match result {
                        // A restore that reports success while the folder is still missing (never
                        // expected) counts as failed, so the start never loops on it.
                        Ok(_)
                            if self.host.inner.store.card(&self.id).is_some_and(|card| {
                                let cwd = card.resolved_cwd();
                                !cwd.is_empty() && !std::path::Path::new(cwd).exists()
                            }) =>
                        {
                            self.restore_failure =
                                Some("the restored worktree folder is still missing".to_owned());
                        }
                        Ok(notice) => {
                            self.append(vec![LogEvent::UserNotified(
                                goat2_contracts::UserNotified {
                                    run_id: None,
                                    kind: goat2_contracts::NotifyKind::Result,
                                    text: notice,
                                    source: Some(goat2_contracts::NotificationSource::Fixed),
                                    stall: None,
                                },
                            )]);
                        }
                        Err(why) => {
                            tracing::info!(thread = %self.id, why = %why, "the missing worktree could not be restored");
                            // Stopped meanwhile: that start is over, the next one restores again.
                            if !self.held {
                                self.restore_failure = Some(why);
                            }
                        }
                    }
                    self.maybe_start();
                }
                Msg::Prepared(generation, result) if generation == self.preparation_gen => {
                    self.on_prepared(result);
                }
                Msg::PreparationCreated(generation, created)
                    if generation == self.preparation_gen =>
                {
                    self.on_preparation_created(&created);
                }
                // From an earlier, stopped attempt: the current one owns the card.
                Msg::Prepared(..) | Msg::PreparationCreated(..) => {}
                #[cfg(test)]
                Msg::InspectPreparation(f) => f(self),
                Msg::RetryPreparation(skip_setup, expected_run_id, reply) => {
                    // A run the host gave up on (its provider did not recover) is retried by sending
                    // its messages again; otherwise only a failed workspace preparation is retried.
                    let stalled = self.exhausted_run().filter(|run| {
                        !skip_setup
                            && expected_run_id
                                .as_ref()
                                .is_none_or(|expected| expected == run)
                    });
                    let result = match stalled {
                        Some(run_id) => self.retry_stalled_run(run_id).await,
                        None => self.retry_preparation(skip_setup, expected_run_id),
                    };
                    let _ = reply.send(result);
                }
                Msg::ApproveWorktreeScript(expected_run_id, expected_digest, reply) => {
                    let result = self
                        .approve_worktree_script(expected_run_id, expected_digest)
                        .await;
                    let _ = reply.send(result);
                }
                Msg::ProviderWaitCheck => self.on_wait_check().await,
                Msg::IdleCheck(gen_) => {
                    if gen_ == self.idle_gen
                        && matches!(self.phase, Phase::Idle)
                        && self.session.is_some()
                    {
                        self.prune_ended_subagents();
                        if !self.session_requests.is_empty() {
                            // An open runless request lives as long as its session: the person may
                            // still answer it, so the engine keeps running. Look again later.
                            self.arm_idle();
                        } else if self.live_subagents.is_empty() {
                            self.stop_session("idle").await;
                        } else if self.live_subagents.values().all(|s| s.ended.is_some()) {
                            // Only finished items are still on the way: look again later.
                            self.arm_idle();
                        }
                    }
                }
                _ => unreachable!(
                    "msg_part routed non-engine/workspace message to handle_engine_and_workspace"
                ),
            }
        })
    }

    /// Try the queue again when one of this host's terminals finishes, or after
    /// [TUI_RECHECK] when the core is offline or an event was missed. One waiter per thread.
    fn arm_tui_wait(&mut self, mut released: tokio::sync::watch::Receiver<u64>) {
        if self.tui_wait_armed {
            return;
        }
        self.tui_wait_armed = true;
        // The waiter holds only a weak mailbox sender, never the actor or the host. The actor
        // keeps its own strong sender, so this does not decide when the actor ends (shutdown
        // aborts it); once the actor is dropped the upgrade fails and the waiter just ends.
        let tx = self.tx.downgrade();
        tokio::spawn(async move {
            let finished = async {
                if released.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            let _ = tokio::time::timeout(TUI_RECHECK, finished).await;
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Msg::TuiReleased);
            }
        });
    }

    async fn check_tui_free(&mut self) -> Result<(), Refusal> {
        if !self.tui_check_needed {
            return Ok(());
        }
        match self.host.inner.terminals.tui_holds(self.id.as_str()).await {
            Ok(false) => {
                self.tui_check_needed = false;
                Ok(())
            }
            Ok(true) => Err(Refusal::passing(Reason::NotAllowed, TUI_HOLDS)),
            Err(_) => Err(Refusal::passing(
                Reason::NotAvailable,
                "Could not verify that the session's terminal UI has closed. Try again when the terminal core is available.",
            )),
        }
    }

    #[inline(never)]
    fn open_tui(&mut self, size: (u16, u16)) -> BoxFuture<'_, Result<TerminalInfo, Refusal>> {
        Box::pin(self.open_tui_inner(size))
    }

    async fn open_tui_inner(&mut self, size: (u16, u16)) -> Result<TerminalInfo, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        self.prune_ended_subagents();
        if !matches!(self.phase, Phase::Idle)
            || self.pending_starts != 0
            || !self.pending().is_empty()
            || !self.live_subagents.is_empty()
            || !self.session_requests.is_empty()
        {
            return Err(Refusal::passing(Reason::NotAllowed, TUI_WAITS_FOR_WORK));
        }
        self.check_tui_free().await?;
        let card = self
            .host
            .inner
            .store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let native = card.engine_ref.clone().ok_or_else(|| {
            Refusal::new(
                Reason::NotAllowed,
                "Send a message in this thread to create an engine session first.",
            )
        })?;
        // Until stop_session below nothing was sent or written, so the not_available refusals
        // up to there are passing (P3-T). terminal_resume may lay out the instance's home and
        // read launch-argument files first: repeating that is harmless. Whether an engine has a
        // terminal UI is its factory's answer (Unsupported), not a list kept here.
        let unsupported = || {
            Refusal::passing(
                Reason::NotAvailable,
                "This engine has no terminal UI to resume",
            )
        };
        if native.id.is_empty() || native.id.starts_with('-') || native.id.contains('\0') {
            return Err(Refusal::passing(
                Reason::NotAvailable,
                "The engine session has no usable native ID.",
            ));
        }
        if !tokio::fs::metadata(card.resolved_cwd())
            .await
            .is_ok_and(|meta| meta.is_dir())
        {
            return Err(Refusal::passing(
                Reason::NotAvailable,
                "The thread's working directory is unavailable.",
            ));
        }
        let (factory, target, _) = self
            .host
            .inner
            .providers
            .factory_for_start(card.engine.provider_instance_id.as_str())
            .map_err(|message| Refusal::passing(Reason::NotAvailable, message))?;
        // An instance home may be materialized and launch-argument files read: off the runtime.
        let engine = crate::worktree::wiring::engine_in_workspace(&card);
        let mut launch =
            tokio::task::spawn_blocking(move || factory.terminal_resume(&target, &native, &engine))
                .await
                .map_err(|_| {
                    Refusal::passing(
                        Reason::NotAvailable,
                        "Could not prepare the provider instance's terminal UI.",
                    )
                })?
                .map_err(|err| match err {
                    EngineError::Unsupported(_) => unsupported(),
                    // The engine's fixed text for the person (Pi off full access).
                    EngineError::NotAllowed(message) => {
                        Refusal::passing(Reason::NotAllowed, message)
                    }
                    _ => Refusal::passing(
                        Reason::NotAvailable,
                        "Could not prepare the provider instance's terminal UI.",
                    ),
                })?;
        let home = self.host.inner.opts.skills_home_dir.clone().or_else(|| {
            std::env::var_os("HOME")
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from)
        });
        let tui_cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
            .await
            .map_err(|err| Refusal::new(Reason::NotAvailable, err.to_string()))?;
        if let Some(scratch_dir) = resolve_thread_scratch_dir(
            card.workspace.as_ref(),
            &tui_cwd,
            home.as_deref(),
            &self.host.inner.opts.data_dir,
        ) {
            let _ = std::fs::create_dir_all(&scratch_dir);
            launch
                .env
                .entry(std::ffi::OsString::from("GOAT_SCRATCH"))
                .or_insert_with(|| scratch_dir.into_os_string());
        }
        self.stop_session("handing off to terminal UI").await;
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        self.tui_check_needed = true;
        self.host
            .inner
            .terminals
            .open_tui(self.id.as_str(), &tui_cwd, size, launch)
            .await
            .map_err(|_| Refusal::new(Reason::NotAvailable, TUI_OPEN_FAILED))
    }

    // ------------------------------------------------------------------ inputs

    #[inline(never)]
    async fn accept_approved(
        &mut self,
        delivery: Box<ApprovedDelivery>,
    ) -> Result<InputAck, Refusal> {
        let ApprovedDelivery {
            input,
            pending,
            grant,
        } = *delivery;
        if !crate::bot::escalation::consume_grant(&grant, &pending.digest) {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "the approval grant is invalid or already consumed",
            ));
        }
        let prior =
            self.host.inner.store.read_after(&self.id, 0).map_err(|_| {
                Refusal::new(Reason::Internal, "cannot verify approved input history")
            })?;
        if let Some(ack) = prior.into_iter().find_map(|line| match line.event {
            LogEvent::InputAccepted(accepted)
                if accepted.client_request_id == input.client_request_id =>
            {
                Some(InputAck {
                    input_id: accepted.input_id,
                    run_id: None,
                })
            }
            _ => None,
        }) {
            return Ok(ack);
        }
        self.check_tui_free().await?;
        self.accept_with_ceiling(
            input,
            Vec::new(),
            false,
            Some(pending.recipient_mode()),
            None,
            Some(pending.as_ref()),
        )
        .await
    }

    #[inline(never)]
    fn validate_message_policy(
        &self,
        input: &NewInput,
        card: &ThreadCard,
        sender_id: &ThreadId,
        approved: Option<&crate::bot::escalation::Pending>,
    ) -> Result<(), Refusal> {
        let sender = self
            .host
            .inner
            .store
            .card(sender_id)
            .ok_or_else(|| Refusal::new(Reason::NotAllowed, "calling thread not found"))?;
        let sender_caps =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, sender_id);
        let recipient_caps =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id);
        let sender_bot = resolve_owning_bot(&self.host, &sender);
        let recipient_bot = resolve_owning_bot(&self.host, card);
        let run_id = approved
            .map(|p| p.run.clone())
            .or_else(|| {
                input
                    .caller_run
                    .as_ref()
                    .map(|run| run.run_id.clone())
                    .or_else(|| self.host.runtime_of(sender_id).and_then(|rt| rt.active_run))
            })
            .unwrap_or_else(|| RunId::new("admission"));
        let verdict = crate::bot::capabilities::evaluate_message_escalation(
            &sender,
            card,
            &run_id,
            &input.text,
            sender_caps,
            recipient_caps,
            sender_bot.as_ref().and_then(|bot| bot.tools.as_ref()),
            recipient_bot.as_ref().and_then(|bot| bot.tools.as_ref()),
            self.host.supplied_card_in_plan_mode(&sender),
            approved.is_some(),
        );
        let runtime_escalated =
            crate::bot::routing::exceeds(&sender.engine.runtime_mode, &card.engine.runtime_mode);
        if approved.is_some_and(|pending| {
            !crate::bot::escalation::approval_matches(
                &self.host,
                pending,
                sender_id,
                &self.id,
                &input.text,
                &verdict,
            )
        }) {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "approved message or policy has changed",
            ));
        }
        if runtime_escalated && approved.is_none() {
            return Err(Refusal::new(
                Reason::RuntimeModeEscalationDenied,
                "recipient runtime mode exceeds the sender's current mode",
            ));
        }
        match verdict {
            crate::bot::capabilities::EscalationVerdict::Allow => {}
            crate::bot::capabilities::EscalationVerdict::HardBlock { reason, message } => {
                let code = if reason == "read_only_worker_parent_only" {
                    Reason::ReadOnlyWorkerParentOnly
                } else {
                    Reason::CrossContextCapabilityDenied
                };
                return Err(Refusal::new(code, message));
            }
            crate::bot::capabilities::EscalationVerdict::NeedsHumanApproval(_)
                if approved.is_some() => {}
            crate::bot::capabilities::EscalationVerdict::NeedsHumanApproval(_) => {
                return Err(Refusal::new(
                    Reason::CrossContextCapabilityDenied,
                    "message escalation requires human approval",
                ));
            }
        }
        let direct_parent = sender.kind == ThreadKind::Worker
            && sender
                .parent
                .as_ref()
                .is_some_and(|parent| parent.thread_id == card.id);
        if !sender_caps.chats && !direct_parent {
            return Err(Refusal::new(
                Reason::CapabilityDenied,
                "message capability was denied at admission",
            ));
        }
        Ok(())
    }

    #[inline(never)]
    fn accept(&mut self, input: NewInput) -> BoxFuture<'_, Result<InputAck, Refusal>> {
        self.accept_with(input, Vec::new(), false)
    }

    /// Writes an accepted input in one append on the current card: v1 dispatchMessage's leaving
    /// Done and (for a non-automatic input) the snooze, decided on the card the batch commits on
    /// (the auto-settle sweep or a pin may write in between), and with `title_candidate` a person's
    /// first message's title request, whose job starts once the append is on disk. The title
    /// running set is held across the write, as a regeneration holds it, so the two never both
    /// start.
    fn write_accepted(
        &self,
        pre: &[LogEvent],
        accepted: &InputAccepted,
        automatic: bool,
        title_candidate: bool,
        runtime_mode_ceiling: Option<&goat2_contracts::RuntimeMode>,
        on_refused: OnRefused,
    ) -> Result<(), Refusal> {
        // No await while holding this lock. Contention leaves the persisted wake pending for a
        // later sweep; successful admission and unwatch are serialized around the log append.
        let _watch_guard = if automatic && accepted.client_request_id.starts_with("pr-watch:") {
            let guard =
                self.host.inner.pr_watch_lock.try_lock().map_err(|_| {
                    Refusal::new(Reason::NotAvailable, "pull request watch is busy")
                })?;
            if !super::pr_watch::pending_wake(&self.host, &self.id, &accepted.client_request_id)
                .map_err(|_| {
                    Refusal::new(Reason::Internal, "could not read pull request watches")
                })?
            {
                return Err(Refusal::new(
                    Reason::NotAllowed,
                    "pull request watch has ended",
                ));
            }
            Some(guard)
        } else {
            None
        };
        let title_request = title_candidate.then(|| {
            (
                RequestId::new(format!("title_{}", uuid::Uuid::new_v4().simple())),
                crate::thread_actions::format_ms(crate::thread_actions::now_ms()),
            )
        });
        let mut title_jobs = title_request
            .as_ref()
            .map(|_| self.host.inner.title_running.lock().expect("title jobs"))
            .filter(|running| !running.contains(&self.id));
        let title_started: std::cell::RefCell<Option<String>> = Default::default();
        let refused_watch = std::cell::Cell::new(false);
        let refused_archived = std::cell::Cell::new(false);
        let refused_ceiling: std::cell::RefCell<Option<goat2_contracts::RuntimeMode>> =
            Default::default();
        let appended = self
            .write_on_card_with(
                |card| {
                    // This check and the input append share the card's write lock. A sweep's earlier
                    // snapshot cannot protect against an archive, settle, or runtime-mode raise racing
                    // with this admission.
                    if let Some(ceiling) = runtime_mode_ceiling
                        && crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
                    {
                        *refused_ceiling.borrow_mut() = Some(card.engine.runtime_mode.clone());
                        return Vec::new();
                    }
                    // An agent's send (every ceiling admission) never reaches an archived thread
                    // (GOAT 1 ThreadManagementService.ts:1320, docs/lanes/MCP-T3.md section 1).
                    if runtime_mode_ceiling.is_some() && card.archived_at.is_some() {
                        refused_archived.set(true);
                        return Vec::new();
                    }
                    if automatic
                        && accepted.client_request_id.starts_with("pr-watch:")
                        && !super::pr_watch::eligible(Some(card))
                    {
                        refused_watch.set(true);
                        return Vec::new();
                    }
                    let mut events = pre.to_vec();
                    if let Some(change) = crate::thread_actions::on_input_accepted(
                        card,
                        automatic,
                        crate::thread_actions::now_ms(),
                    ) {
                        events.push(LogEvent::ThreadChanged(Box::new(change)));
                    }
                    events.push(LogEvent::InputAccepted(accepted.clone()));
                    *title_started.borrow_mut() = None;
                    if let (Some(_), Some((request_id, now))) = (&title_jobs, &title_request)
                        && let Some(change) = crate::thread_actions::title::initial_title_request(
                            card,
                            &accepted.text,
                            request_id,
                            now,
                        )
                    {
                        *title_started.borrow_mut() = Some(card.title.clone());
                        events.push(LogEvent::ThreadChanged(Box::new(change)));
                    }
                    events
                },
                on_refused,
            )
            .map_err(|error| {
                if let Some(actual) = refused_ceiling.into_inner() {
                    let ceiling_str = runtime_mode_ceiling.map_or("unknown", |c| c.as_str());
                    Refusal::new(
                        Reason::RuntimeModeEscalationDenied,
                        format!(
                            "Thread {} runs in {} mode, above caller ceiling {}.",
                            self.id,
                            actual.as_str(),
                            ceiling_str
                        ),
                    )
                } else if refused_archived.get() {
                    Refusal::new(Reason::NotAllowed, "the thread is archived")
                } else if refused_watch.get() {
                    Refusal::new(
                        Reason::NotAllowed,
                        "pull request watch target is archived or done",
                    )
                } else {
                    error
                }
            })?;
        if let (Some(mut running), Some((request_id, _)), Some(start_title)) =
            (title_jobs.take(), title_request, title_started.into_inner())
        {
            running.insert(self.id.clone());
            drop(running);
            let start_seq = appended.lines.last().map_or(0, |l| l.seq);
            self.host.spawn_initial_title(
                &self.id,
                request_id,
                start_title,
                accepted.text.clone(),
                start_seq,
            );
        }
        Ok(())
    }

    /// Accept an input, writing `pre` in the same append (a child's `child.reported` and its
    /// wake input land together, so a crash cannot keep one without the other).
    /// `automatic`: an engine continuation (set by the actor itself, never from a client's
    /// request id); a child's result is automatic by its source. Automatic inputs keep a snooze.
    #[inline(never)]
    fn accept_with(
        &mut self,
        input: NewInput,
        pre: Vec<LogEvent>,
        automatic: bool,
    ) -> BoxFuture<'_, Result<InputAck, Refusal>> {
        self.accept_with_ceiling(input, pre, automatic, None, None, None)
    }

    #[inline(never)]
    fn accept_with_ceiling<'a>(
        &'a mut self,
        input: NewInput,
        pre: Vec<LogEvent>,
        automatic: bool,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
        child_report: Option<(&'a ChildOutcome, &'a str)>,
        approved: Option<&'a crate::bot::escalation::Pending>,
    ) -> BoxFuture<'a, Result<InputAck, Refusal>> {
        Box::pin(self.accept_with_ceiling_inner(
            input,
            pre,
            automatic,
            runtime_mode_ceiling,
            child_report,
            approved,
        ))
    }

    async fn accept_with_ceiling_inner(
        &mut self,
        input: NewInput,
        pre: Vec<LogEvent>,
        automatic: bool,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
        child_report: Option<(&ChildOutcome, &str)>,
        approved: Option<&crate::bot::escalation::Pending>,
    ) -> Result<InputAck, Refusal> {
        if matches!(input.from, InputSource::System)
            && let Some(origin) = input
                .client_request_id
                .strip_prefix("guard:fake-async-promise:")
            && crate::bot::guards::nudge_is_stale(&self.host, &self.id, &RunId::new(origin))
        {
            return Err(Refusal::passing(
                Reason::NotAllowed,
                "promise guard superseded by a human message",
            ));
        }
        // A mode this build does not know never reaches the log, from any sender.
        if matches!(input.mode, Some(InputMode::Unknown(_))) {
            return Err(unknown_send_mode());
        }
        // A fenced thread would never run it: refused, never accepted silently.
        if self.is_fenced() {
            if input
                .caller_run
                .as_ref()
                .is_some_and(|caller| caller.thread_id == self.id)
            {
                return Err(Refusal::passing(
                    Reason::NoActiveRun,
                    "the calling run is no longer active, so nothing was written",
                ));
            }
            return Err(fenced_refusal());
        }
        if matches!(self.phase, Phase::Idle) && self.deferred_bot_switch.is_some() {
            self.apply_deferred_bot_switch().await;
        }
        // Capability and tool profile writes hold this fence exclusively. Keep it through the
        // admission write so a policy cannot change after the recheck but before the input lands.
        let capability_fence = if runtime_mode_ceiling.is_some()
            && matches!(input.created_by, Some(goat2_contracts::Actor::Agent))
            && input.sender_thread_id.is_some()
            && matches!(
                input.creation_source,
                Some(goat2_contracts::CreationSource::Mcp)
            ) {
            Some(self.host.inner.memory.send_fence_read().await)
        } else {
            None
        };
        let card = self
            .host
            .inner
            .store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if capability_fence.is_some()
            && let Some(sender_id) = input.sender_thread_id.as_ref()
        {
            self.validate_message_policy(&input, &card, sender_id, approved)?;
        }
        // After the last wait before the input is written: inside a fenced message, the Pool
        // brain deadline still holds.
        if let Some(refused) = brain_refusal() {
            return Err(refused);
        }
        if let Some(ref ceiling) = runtime_mode_ceiling
            && let Some(above) = [Some(&card.engine.runtime_mode), self.turn_runtime_mode()]
                .into_iter()
                .flatten()
                .find(|mode| crate::bot::routing::exceeds(ceiling, mode))
        {
            return Err(Refusal::new(
                Reason::RuntimeModeEscalationDenied,
                format!(
                    "Thread {} runs in {} mode, above caller ceiling {}.",
                    self.id,
                    above.as_str(),
                    ceiling.as_str()
                ),
            ));
        }
        // A Plan thread hands instructions only to threads in Plan (GOAT 1 resolveInteractionMode on
        // thread.send, OrchestratorMcpService.ts:3427). Checked under this thread's own admission, so
        // a sender or target whose mode changed after the router's Plan fence cannot slip through.
        if matches!(input.created_by, Some(goat2_contracts::Actor::Agent))
            && let Some(sender) = input.sender_thread_id.as_ref()
            && sender != &self.id
            && self.host.is_thread_in_plan_mode(sender)
            && !self.host.is_thread_in_plan_mode(&self.id)
            && !self.host.inner.store.card(sender).is_some_and(|card| {
                card.kind == goat2_contracts::ThreadKind::Worker
                    && card
                        .parent
                        .as_ref()
                        .is_some_and(|parent| parent.thread_id == self.id)
            })
        {
            return Err(Refusal::new(
                Reason::InteractionModeEscalationDenied,
                format!(
                    "Thread {} is not in Plan mode, so a thread in Plan mode cannot send it instructions.",
                    self.id
                ),
            ));
        }
        // Only a parent, launcher or person undoes a person's Stop (GOAT 1
        // ThreadManagementService.ts:1261, docs/lanes/MCP-T3.md section 1).
        // The prefix counts only on the host's own agent input (a person's id is taken as sent).
        let peer_foreign = matches!(input.from, InputSource::System)
            && input.client_request_id.starts_with(FOREIGN_PEER_SEND);
        let foreign = peer_foreign
            || (input.sender_thread_id.as_ref())
                .is_some_and(|sender| !self.host.is_owned_child_or_launch(sender, &card));
        if foreign && (self.held || matches!(&self.phase, Phase::Running(run) if run.stopping)) {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "a person stopped this thread",
            ));
        }
        if input.from.is_human()
            && let Some(reason) = unsupported_plan_reason_now(&self.host, &card)
        {
            return Err(Refusal::passing(Reason::NotAllowed, reason));
        }
        if !input.context_records.is_empty()
            && !crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
                .context_awareness
        {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "This thread cannot receive personal context.",
            ));
        }
        let mut mode = if is_agent_or_mcp_input(&input) {
            match input.mode {
                Some(InputMode::Interrupt) => InputMode::Interrupt,
                _ if self.engine_steers_now(&card) => InputMode::Steer,
                _ => InputMode::Followup,
            }
        } else {
            crate::bot::input_mode(
                self.engine_steers_now(&card),
                &card,
                &input.from,
                input.mode,
            )
            .unwrap_or_else(|| input_mode_for(card.follow_up_mode.clone()))
        };
        // Native Codex compaction runs as its own turn (v1 Orchestrator.ts:4192-4202).
        // Record the follow-up mode before admission so it survives restarts and queue edits.
        if mode == InputMode::Steer
            && matches!(self.phase, Phase::Running(_))
            && self.is_codex_compact(
                &input.text,
                input.attachments.is_empty(),
                input.context_records.is_empty(),
            )
        {
            mode = InputMode::Followup;
        }
        // When a bot provider switch is queued behind an active run, queue new user messages
        // as follow-ups rather than steering them into the old provider's finishing turn.
        if self.deferred_bot_switch.is_some()
            && matches!(input.from, InputSource::User)
            && mode == InputMode::Steer
        {
            mode = InputMode::Followup;
        }
        // A one-reply model override starts its own run on that model: never steered into a
        // running turn, which runs on the thread's model.
        if input.model_override.is_some() && mode == InputMode::Steer {
            mode = InputMode::Followup;
        }
        // A person's input or a parent's `thread.send` releases a Stop hold (v1: the next send
        // releases it); child results and answers do not.
        let releases_hold = !automatic
            && (input.from.is_human() || matches!(input.from, InputSource::System))
            && !input.client_request_id.starts_with(CONTINUATION_PREFIX)
            && input.kind != Some(InputKind::MergeBack);
        let input_id = InputId::new(new_id("in"));
        let automatic = automatic || matches!(input.from, InputSource::Child { .. });
        let person_on_bot = card.kind == ThreadKind::Bot
            && input.from.is_human()
            && input.created_by != Some(goat2_contracts::Actor::Agent);
        let starts_run = self.admits_start(
            &input.from,
            &mode,
            self.held && !releases_hold,
            person_on_bot,
        );
        let accepted = InputAccepted {
            created_by: input.created_by,
            sender_thread_id: input.sender_thread_id,
            creation_source: input.creation_source,
            input_id: input_id.clone(),
            from: input.from.clone(),
            mode: mode.clone(),
            text: input.text.clone(),
            attachments: input.attachments.clone(),
            context_records: input.context_records.clone(),
            client_request_id: input.client_request_id,
            kind: input.kind,
            source: input.source,
            request_hash: input.request_hash,
            starts_run,
            model_override: input.model_override.clone(),
        };
        if accepted.kind == Some(InputKind::MergeBack)
            && (input.target_boundary.is_none()
                || accepted.from != InputSource::System
                || accepted.mode != InputMode::Followup
                || accepted.source.is_none()
                || accepted.request_hash.is_none()
                || serde_json::to_value(&accepted)
                    .and_then(serde_json::from_value::<InputAccepted>)
                    .is_err())
        {
            return Err(Refusal::new(
                Reason::UnknownOutcome,
                "invalid checked merge input",
            ));
        }
        // The log takes no line over its limit: refused here, before the child registration below
        // touches the child's report or the parent's log (the same check as the store's).
        if serde_json::to_vec(&LogEvent::InputAccepted(accepted.clone())).map_or(true, |line| {
            line.len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES
        }) {
            return Err(Refusal::passing(
                Reason::PayloadTooLarge,
                "the message with its attachments and context is larger than 64 KB",
            ));
        }
        // Set once this admission changed a log before its own line (the child registration
        // below): a refusal of that line then fences, as any write after an outside effect does.
        let mut wrote_before = false;
        // A human can resume a completed child directly from its thread. Register the new
        // round before admitting the input so restart settlement can find the child.
        if accepted.from.is_human()
            && matches!(self.phase, Phase::Idle)
            && let Some(parent) = &card.parent
        {
            let _registration = self
                .host
                .inner
                .child_registrations
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(parent_fold) = self.host.inner.store.fold(&parent.thread_id)
                && !parent_fold.running_child_ids.contains(&self.id)
            {
                wrote_before = true;
                let child_fold = self.host.inner.store.fold(&self.id);
                let accepted_inputs_before = child_fold.as_ref().map(|fold| fold.counters.inputs);
                if child_fold.is_some_and(|fold| fold.report.is_some()) {
                    self.write(vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            report: Some(None),
                            ..Default::default()
                        },
                    ))])?;
                }
                self.host
                    .append(
                        &parent.thread_id,
                        vec![
                            LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                                child_registration: Some(goat2_contracts::ChildRegistration {
                                    child_thread_id: self.id.clone(),
                                    accepted_inputs_before,
                                }),
                                ..Default::default()
                            })),
                            LogEvent::ChildStarted(goat2_contracts::ChildStarted {
                                child_thread_id: self.id.clone(),
                                task: accepted.text.clone(),
                                by_item_id: ItemId::new(format!(
                                    "human:{}:{}",
                                    self.id, accepted.input_id
                                )),
                            }),
                        ],
                    )
                    .map_err(|_| {
                        Refusal::new(Reason::Internal, "cannot register child follow-up")
                    })?;
            }
        }
        // v1 dispatchMessage: an accepted message leaves Done, and a non-automatic one its
        // snooze, decided on the card the batch commits on (the auto-settle sweep or a pin may
        // write in between).
        let build = |card: &ThreadCard| {
            let mut events = pre.clone();
            if let Some(change) = crate::thread_actions::on_input_accepted(
                card,
                automatic,
                crate::thread_actions::now_ms(),
            ) {
                events.push(LogEvent::ThreadChanged(Box::new(change)));
            }
            events.push(LogEvent::InputAccepted(accepted.clone()));
            events
        };
        if let Some(boundary) = &input.target_boundary {
            let order = self.host.publish_order(&self.id);
            let _ordered = order.lock().expect("publish order");
            let mut archived = false;
            let mut caller_ended = false;
            let appended = self
                .host
                .inner
                .store
                .append_recovery_decided(&self.id, boundary, &mut |card| {
                    // Store slot -> runtime mutex; runtime_update closures do not take store locks.
                    // For another thread its run can end after this snapshot and before the append.
                    let caller_live = input
                        .caller_run
                        .as_ref()
                        .is_none_or(|caller| self.caller_live(caller));
                    if !caller_live {
                        caller_ended = true;
                        Vec::new()
                    } else if accepted.kind == Some(InputKind::MergeBack)
                        && card.archived_at.is_some()
                    {
                        archived = true;
                        Vec::new()
                    } else {
                        build(card)
                    }
                })
                .map_err(|err| {
                    tracing::error!(thread = %self.id, %err, "checked admission failed");
                    self.trip_fence();
                    Refusal::new(
                        Reason::UnknownOutcome,
                        "checked input admission has an unknown outcome",
                    )
                })?
                .ok_or_else(|| {
                    if caller_ended {
                        return Refusal::passing(
                            Reason::NoActiveRun,
                            "the calling run is no longer active, so nothing was written",
                        );
                    }
                    if archived {
                        return Refusal::new(Reason::NotAllowed, "merge target is archived");
                    }
                    self.trip_fence();
                    Refusal::new(
                        Reason::UnknownOutcome,
                        "checked input admission returned no events",
                    )
                })?;
            self.host.publish(&self.id, &appended);
            if appended
                .lines
                .iter()
                .filter(|line| matches!(&line.event, LogEvent::InputAccepted(a) if a == &accepted))
                .count()
                != 1
            {
                self.trip_fence();
                return Err(Refusal::new(
                    Reason::UnknownOutcome,
                    "checked input admission returned inconsistent metadata",
                ));
            }
        } else {
            if accepted.kind == Some(InputKind::MergeBack) {
                return Err(Refusal::new(
                    Reason::UnknownOutcome,
                    "merge input requires a checked target boundary",
                ));
            }
            // Only a person's first message triggers an automatic title; merge-back is System.
            let title_candidate = accepted.from.is_human()
                && !automatic
                && !accepted.client_request_id.starts_with(CONTINUATION_PREFIX)
                && crate::thread_actions::title::never_used(&card);
            // An agent run's send to its own thread (MCP thread.send_attachments): this actor ends
            // that run, so checking it here, before the write, is exact.
            if input
                .caller_run
                .as_ref()
                .is_some_and(|caller| !self.caller_live(caller))
            {
                return Err(Refusal::passing(
                    Reason::NoActiveRun,
                    "the calling run is no longer active, so nothing was written",
                ));
            }
            // A plain input's line is the command's first effect: a line the store refuses fails
            // the send and leaves the thread writable. Lines written with it (a child's report, a
            // request's resolution) or after the child registration above may follow effects
            // outside this log, so a refusal there still fences.
            let on_refused = if pre.is_empty() && !wrote_before {
                OnRefused::Refuse
            } else {
                OnRefused::Fence
            };
            if matches!(accepted.from, InputSource::System)
                && accepted.client_request_id.starts_with("bot-wait:")
                && !crate::bot::waits::wake_fence_valid(&self.host, &self.id)
            {
                return Err(Refusal::new(
                    Reason::NotAvailable,
                    "wait wake brain fence expired",
                ));
            }
            self.write_accepted(
                &pre,
                &accepted,
                automatic,
                title_candidate,
                runtime_mode_ceiling.as_ref(),
                on_refused,
            )?;
            crate::send_trace::mark("write_accepted_done");
        }
        // Install before steering: the engine may send a result before steer() answers.
        if card.kind == ThreadKind::Bot
            && let Some((outcome, title)) = child_report
        {
            crate::bot::guards::watch_child_report(
                &self.host, &self.id, outcome, title, &input_id, None,
            );
        }
        drop(capability_fence);
        // A message reached the thread while a run waits on its model (a child's report, a
        // person's or agent's follow-up): thread activity, as any thread event is in v1's stall
        // watch (ProviderRetryStallWatch.ts:34-53).
        self.note_run_activity();
        if releases_hold {
            self.set_held(false);
        }
        self.starts_admitted |= starts_run;
        crate::bot::input_accepted(&self.host, &card, &input_id, &input.from);
        if card.kind == ThreadKind::Bot
            && input.from.is_human()
            && accepted.created_by != Some(goat2_contracts::Actor::Agent)
            && matches!(mode, InputMode::Steer | InputMode::Followup)
            && let Phase::Running(run) = &self.phase
            && !run.stopping
        {
            self.host
                .promote_inflight_waits(&self.id, &run.run_id, input_id.clone());
        }
        self.host.runtime_update(&self.id, |rt| rt.busy = true);
        let queued = QueuedInput {
            created_by: accepted.created_by.clone(),
            sender_thread_id: accepted.sender_thread_id.clone(),
            creation_source: accepted.creation_source.clone(),
            input_id: input_id.clone(),
            text: input.text,
            mode: mode.clone(),
            source: input.from.clone(),
            attachments: input.attachments,
            context_records: input.context_records,
            model_override: input.model_override,
        };
        let mut run_id = None;
        match mode {
            InputMode::Steer => {
                run_id = self.steer_now(&queued).await?;
            }
            InputMode::Interrupt => {
                if let Phase::Running(run) = &mut self.phase {
                    run.stopping = true;
                    let (turn, run_id) = (run.turn_id.clone(), run.run_id.clone());
                    self.host.runtime_update(&self.id, |rt| rt.stopping = true);
                    // A person's interrupting message redirects the run; it is not Stop. Waits an
                    // earlier follow-up promoted to the background become plain background
                    // children here and keep running (SOTA-1); only Stop or a failed run stops them.
                    self.host.take_promoted_waits(&run_id);
                    self.stop_wait_children(&run_id);
                    if !turn.is_empty() {
                        self.host.set_run_stop(&self.id, &run_id, false);
                    }
                    self.interrupt_or_fence(&turn).await;
                }
            }
            InputMode::Collect => {
                self.not_before = Some(Instant::now() + self.host.inner.opts.collect_window);
                self.arm_tick();
            }
            InputMode::Followup | InputMode::Unknown(_) => {}
        }
        if matches!(input.from, InputSource::Child { .. }) && matches!(self.phase, Phase::Idle) {
            let until = Instant::now() + self.host.inner.opts.child_coalesce;
            self.not_before = Some(self.not_before.map_or(until, |t| t.max(until)));
            self.arm_tick();
        }
        self.maybe_start();
        Ok(InputAck { input_id, run_id })
    }

    fn is_codex_compact(&self, text: &str, no_attachments: bool, no_context: bool) -> bool {
        no_attachments
            && no_context
            && goat2_engine_api::codex_compact_arguments(text).is_some()
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.driver == goat2_contracts::EngineDriver::Codex)
    }

    /// Steer a queued input into the running turn. `Ok(Some(run))` = joined that run;
    /// `Ok(None)` = stays queued for the next turn (not running, or declined after admission,
    /// v1 `EffectWorker.ts:310-360`); `Err` = refused, fails closed (v1
    /// `CodexTurnStartGuard.ts:113-172`).
    async fn steer_now(&mut self, q: &QueuedInput) -> Result<Option<RunId>, Refusal> {
        let Phase::Running(run) = &self.phase else {
            return Ok(None); // Not running: it starts the next turn.
        };
        if self.is_codex_compact(
            &q.text,
            q.attachments.is_empty(),
            q.context_records.is_empty(),
        ) {
            return Err(Refusal::new(
                Reason::SteerRefused,
                "Context compaction must run as a separate turn. Queue it or wait for the active turn to finish.",
            ));
        }
        // A Stop reached this turn: it starts the next run once the engine answers.
        if run.stopping || self.resend_blocked() || run.turn_id.is_empty() {
            return Ok(None);
        }
        let (run_id, turn_id) = (run.run_id.clone(), run.turn_id.clone());
        let Some(session) = self.session.as_ref().map(|s| s.session.clone()) else {
            return Ok(None);
        };
        let delivered = |outcome: DeliveryOutcome| {
            LogEvent::InputDelivered(InputDelivered {
                input_id: q.input_id.clone(),
                run_id: run_id.clone(),
                delivered_as: DeliveredAs::Steer,
                outcome,
            })
        };
        // The steer's send boundary, on disk before anything goes to the engine: if this write
        // fails nothing is sent (the thread fences); if the host dies after the engine may have
        // taken the steer, the store holds it for resend or drop when the run settles, so it is
        // never delivered a second time by itself.
        self.write_durable(vec![LogEvent::InputSteering(InputSteering {
            input_id: q.input_id.clone(),
            run_id: run_id.clone(),
        })])?;
        let store = &self.host.inner.store;
        let card = store.card(&self.id);
        let parent = card.as_ref().and_then(|c| c.side_chat_of.clone());
        let cwd = card
            .as_ref()
            .map(|c| crate::worktree::wiring::engine_in_workspace(c).cwd)
            .unwrap_or_default();
        let host = &self.host;
        let mut inputs = engine_inputs(store, parent.as_ref(), std::slice::from_ref(q), |parent| {
            live_answers(host, parent)
        })
        .await;
        if let Some(session) = &self.session {
            classify_engine_inputs(&session.driver, std::slice::from_ref(q), &mut inputs);
        }
        self.apply_turn_skills_and_sender(&cwd, std::slice::from_ref(q), &mut inputs)
            .await;
        if q.source.is_human() {
            crate::bot::frame_steer(&self.host, &self.id, &mut inputs);
        }
        // Bound before the engine can answer for it (the steer window).
        let one = std::slice::from_ref(&q.input_id);
        crate::bot::inputs_bound(&self.host, &run_id, one);
        // Merge trusted steer hints before calling `session.steer` so the engine cannot observe
        // a race where `screen.tab({ mentionId })` arrives before `SteerResult::Accepted` returns.
        if crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
            .context_awareness
            && is_trusted_context_input(q)
            && !q.context_records.is_empty()
        {
            let steer_hints =
                crate::screen::ScreenBindingHints::from_context_records(&q.context_records);
            if !steer_hints.is_empty() {
                self.host.runtime_update(&self.id, |rt| {
                    if rt.active_run.as_ref() == Some(&run_id) {
                        rt.screen_binding_hints.merge(steer_hints);
                    }
                });
            }
        }
        match session.steer(&turn_id, inputs).await {
            SteerResult::Accepted => {
                // If an early `SteerUpdated(Completed)` already recorded this input as read while
                // the steer call was in flight, append `input.steer_read` in the same validated
                // and published store batch as `input.delivered(accepted)`. On disk,
                // `append_locked` writes newline-delimited records and tail recovery truncates an
                // incomplete trailing line (`log.rs:263-325`), so a torn trailing
                // `input.steer_read` conservatively leaves the steer accepted-but-unread to be
                // held rather than lost.
                let already_read = matches!(
                    &self.phase,
                    Phase::Running(run) if run.run_id == run_id && run.steers.read.contains(&q.input_id)
                );
                let mut accepted_events = vec![delivered(DeliveryOutcome::Accepted)];
                if already_read {
                    accepted_events.push(LogEvent::InputSteerRead(InputSteerRead {
                        input_id: q.input_id.clone(),
                        run_id: run_id.clone(),
                    }));
                }
                // Persisted before the input is acknowledged as steered.
                self.write_durable(accepted_events)?;
                if let Phase::Running(run) = &mut self.phase
                    && run.run_id == run_id
                {
                    if !already_read {
                        run.steered.push(q.input_id.clone());
                    }
                    run.steers.accepted += 1;
                    run.digest_capture.capture_input(q);
                    if q.source.is_human() {
                        self.host.runtime_update(&self.id, |rt| {
                            rt.latest_run_background_wake = false;
                        });
                    }
                }
                Ok(Some(run_id))
            }
            SteerResult::Declined { .. } => {
                // Queued again: its guard goes on as queued.
                crate::bot::inputs_unbound(&self.host, &run_id, one);
                // Back in the queue only once that is on disk.
                self.write_durable(vec![delivered(DeliveryOutcome::Declined)])?;
                Ok(None)
            }
            SteerResult::RefusedUnowned { reason } => {
                crate::bot::inputs_dropped(&self.host, &run_id, one);
                // Fails closed: the input leaves the queue and is never retried.
                self.append(vec![delivered(DeliveryOutcome::Refused)]);
                Err(Refusal::new(Reason::SteerRefused, reason))
            }
            SteerResult::Unknown { .. } => {
                // Maybe delivered: held for a person to resend or drop, never re-sent by itself.
                let request_id = crate::store::resend_request_id(&run_id);
                let mut events = vec![delivered(DeliveryOutcome::KnownUnknown)];
                if !self.is_open(&request_id) {
                    events.push(LogEvent::RequestOpened(RequestOpened {
                        response_mode: None,
                        restart_questions: None,
                        resumed_after_restart: None,
                        computer_use_app: None,
                        opened_at: None,
                        request_id,
                        run_id: Some(run_id.clone()),
                        item_id: None,
                        kind: RequestKind::Resend,
                        summary: "Not sure a message reached the agent. Resend or drop it?"
                            .to_owned(),
                        context: None,
                        options: None,
                        recommended: None,
                        item: None,
                        origin: None,
                        expires_at: None,
                        secret: None,
                        handoff: None,
                        code_cell_approval: None,
                    }));
                }
                self.append(events);
                Ok(None)
            }
        }
    }

    /// Interrupt the running turn; if the engine cannot, stop its process so the old turn
    /// cannot keep running, and end the run.
    async fn interrupt_or_fence(&mut self, turn_id: &str) {
        self.host.running_items_clear(&self.id);
        let ok = match &self.session {
            Some(s) => s.session.interrupt(turn_id).await.is_ok(),
            None => false,
        };
        if !ok {
            self.stop_session("interrupt failed").await;
            self.finish_run(
                RunOutcome::Interrupted,
                Some("interrupt failed; engine stopped".to_owned()),
            )
            .await;
        }
    }

    // ------------------------------------------------------------------ scheduling

    fn arm_tick(&self) {
        if let Some(at) = self.not_before {
            let tx = self.tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep_until(at.into()).await;
                let _ = tx.send(Msg::Tick);
            });
        }
    }

    fn is_fenced(&self) -> bool {
        self.fenced.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether the MCP caller's run may still write: for this thread, its running run, not
    /// stopping, same process generation, not fenced; for another thread, the published active
    /// run (which can end right after this read).
    fn caller_live(&self, caller: &super::commands::CallerRun) -> bool {
        let runtime = self.host.runtime_of(&caller.thread_id);
        if caller.thread_id == self.id {
            !self.is_fenced()
                && matches!(&self.phase, Phase::Running(run) if run.run_id == caller.run_id && !run.stopping)
                && runtime.is_some_and(|rt| {
                    rt.process_generation == caller.process_generation && rt.fenced.is_none()
                })
        } else {
            caller.published_live(runtime.as_ref())
        }
    }

    /// Re-probe this thread's provider instance in a task, at most once per
    /// [AUTH_REPROBE_EVERY]: a probe can start the provider's CLI, and an engine may repeat
    /// AuthRequired.
    fn reprobe_provider(&mut self) {
        if self
            .auth_reprobed_at
            .is_some_and(|at| at.elapsed() < AUTH_REPROBE_EVERY)
        {
            return;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return;
        };
        self.auth_reprobed_at = Some(Instant::now());
        let instance = card.engine.provider_instance_id.to_string();
        let host = self.host.clone();
        let task = tokio::spawn(async move {
            let _ = host.inner.providers.refresh(&host, Some(&instance)).await;
        });
        self.host.track(&task);
    }

    /// Sign-ins left open by an engine session that no longer exists (a host restart, or a fenced
    /// write): the engine that asked is gone, so they close (both runless session sign-ins and
    /// preserved failed-turn sign-ins).
    fn close_stale_session_signins(&self) {
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        let stale: Vec<RequestId> = fold
            .open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Signin)
            .map(|r| r.request_id.clone())
            .collect();
        let events = self.close_signins(&stale, "the engine that asked has stopped");
        if !events.is_empty() {
            self.append(events);
        }
    }

    /// Runless engine requests and queued continuations left by an engine session that no
    /// longer exists (a host restart): the engine that held them is gone. Requests close; the
    /// continuations are dropped, never sent as a fresh prompt.
    #[inline(never)]
    fn close_stale_session_work(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.close_stale_session_work_inner())
    }

    async fn close_stale_session_work_inner(&mut self) {
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        let stale: Vec<RequestId> = fold
            .open_requests
            .iter()
            .filter(|r| {
                r.run_id.is_none()
                    && r.item_id
                        .as_ref()
                        .is_some_and(|i| i.as_str().starts_with(SESSION_REQUEST_ITEM_PREFIX))
            })
            .map(|r| r.request_id.clone())
            .collect();
        let events = self.close_signins(&stale, "the engine that asked has stopped");
        if !events.is_empty() {
            self.append(events);
        }
        // System inputs still queued, or held behind a resend request (a continuation run cut
        // off between run.started and the engine's answer): a continuation among them must
        // never run, since a resend or a start would send it as a fresh prompt.
        let system: Vec<InputId> = fold
            .queued_inputs
            .iter()
            .chain(fold.held_inputs.iter().flat_map(|h| h.inputs.iter()))
            .filter(|q| q.source == InputSource::System)
            .map(|q| q.input_id.clone())
            .collect();
        if system.is_empty() {
            return;
        }
        // Queued inputs do not keep their clientRequestId: read it from the log once.
        let store = self.host.inner.store.clone();
        let id = self.id.clone();
        let read = tokio::task::spawn_blocking(move || store.read_after(&id, 0)).await;
        let Ok(Ok(lines)) = read else {
            // Unknown which system inputs are continuations: hold the queue so none runs as a
            // prompt; the person's next message releases it.
            tracing::error!(thread = %self.id, "could not read the log to find stale continuations: queue held");
            self.set_held(true);
            return;
        };
        let continuations: Vec<InputId> = lines
            .iter()
            .filter_map(|l| match &l.event {
                LogEvent::InputAccepted(a)
                    if a.client_request_id.starts_with(CONTINUATION_PREFIX)
                        && system.contains(&a.input_id) =>
                {
                    Some(a.input_id.clone())
                }
                _ => None,
            })
            .collect();
        for held in &fold.held_inputs {
            if !held.inputs.is_empty()
                && held
                    .inputs
                    .iter()
                    .all(|q| continuations.contains(&q.input_id))
            {
                self.drop_resend(&held.run_id, "an engine continuation is never resent");
            }
        }
        self.cancel_queued(&continuations);
    }

    /// Resolve an unknown run's resend request as dropped: its held inputs are discarded.
    fn drop_resend(&self, run_id: &RunId, why: &str) {
        let request_id = crate::store::resend_request_id(run_id);
        if self.is_open(&request_id) {
            self.append(vec![LogEvent::RequestResolved(RequestResolved {
                request_id,
                outcome: RequestOutcome::Dropped,
                option_id: None,
                text: Some(why.to_owned()),
                answers: None,
            })]);
        }
    }

    /// Decline an in-turn engine request the host will not file. The engine's error text can
    /// name the key: not logged.
    async fn decline_engine_request(&self, key: &str, why: &str) {
        tracing::debug!(thread = %self.id, why, "an engine request was declined");
        if let Some(s) = &self.session {
            let answer = RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            };
            if s.session.answer_request(key, answer).await.is_err() {
                tracing::warn!(thread = %self.id, "failed to decline an engine request");
            }
        }
    }

    /// Cancel the inputs among `ids` that are still queued (not carried by a run).
    fn cancel_queued(&self, ids: &[InputId]) {
        if ids.is_empty() {
            return;
        }
        let pending = self.pending();
        let events: Vec<LogEvent> = ids
            .iter()
            .filter(|id| pending.iter().any(|q| &q.input_id == *id))
            .map(|id| {
                LogEvent::InputChanged(InputChanged {
                    input_id: id.clone(),
                    text: None,
                    mode: None,
                    cancelled: Some(true),
                    position: None,
                    starts_run: None,
                })
            })
            .collect();
        if !events.is_empty() {
            self.append(events);
        }
    }

    fn cancel_watch_wakes(&self, wake_ids: Option<&[String]>) -> Result<(), Refusal> {
        if wake_ids.is_some_and(|ids| ids.is_empty()) {
            return Ok(());
        }
        let lines = self
            .host
            .store()
            .read_after(&self.id, 0)
            .map_err(|_| Refusal::new(Reason::Internal, "could not read pull request wakes"))?;
        let pending = self.pending();
        let events: Vec<_> = lines
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::InputAccepted(input)
                    if input.client_request_id.starts_with("pr-watch:")
                        && wake_ids.is_none_or(|ids| ids.contains(&input.client_request_id))
                        && pending.iter().any(|q| q.input_id == input.input_id) =>
                {
                    Some(LogEvent::InputChanged(InputChanged {
                        input_id: input.input_id,
                        text: None,
                        mode: None,
                        cancelled: Some(true),
                        position: None,
                        starts_run: None,
                    }))
                }
                _ => None,
            })
            .collect();
        if !events.is_empty() {
            self.write_durable(events)?;
        }
        Ok(())
    }

    fn superseded_message_questions(&self) -> Vec<LogEvent> {
        let open = self
            .host
            .inner
            .store
            .fold(&self.id)
            .map(|fold| fold.open_requests)
            .unwrap_or_default();
        super::restart_recovery_helpers::supersede_message_questions(&open)
    }

    /// `SessionRequestOpened`: a request the engine raised outside any GOAT turn, filed with no
    /// run. It counts in openAsks and the inbox like any open request, and is answered through
    /// the session. One request per key; each key is settled at most once per session.
    async fn on_session_request(
        &mut self,
        key: String,
        kind: RequestKind,
        summary: String,
        item: Option<Box<goat2_contracts::TurnItem>>,
    ) {
        if self.settled_session_keys.contains(&key)
            || self.session_requests.iter().any(|(k, _)| *k == key)
        {
            tracing::debug!(thread = %self.id, "a runless request for a key already seen: ignored");
            return;
        }
        let request_id = RequestId::new(new_id("req"));
        // The synthetic item id marks the request as a runless engine request across a restart.
        let item_id =
            goat2_contracts::ItemId::new(format!("{SESSION_REQUEST_ITEM_PREFIX}{request_id}"));
        // A runless request carries its waiting card (approval, question with its choices)
        // inline: there is no run for an item.completed.
        let item = item.map(|mut item| {
            item.thread_id = self.id.clone();
            item.run_id = None;
            if kind == RequestKind::Approval {
                redact_approval_item(&self.host, &mut item);
            }
            item
        });
        let restart_questions =
            super::restart_recovery_helpers::restart_questions(item.as_ref().map(Box::as_ref));
        let summary = if kind == RequestKind::Approval {
            self.host.inner.approval_values.redact(&summary)
        } else {
            summary
        };
        let mut opened = RequestOpened {
            response_mode: None,
            restart_questions,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: request_id.clone(),
            run_id: None,
            item_id: Some(item_id),
            kind,
            summary: goat2_contracts::text::clamp_chars(
                &summary,
                goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS,
            ),
            context: None,
            options: None,
            recommended: None,
            item,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        // The store refuses a request.opened over the line limit, and a refused write fences
        // the thread: a card that large is left out and the summary alone is filed.
        let too_large = |o: &RequestOpened| {
            serde_json::to_vec(&LogEvent::RequestOpened(o.clone())).map_or(true, |b| {
                b.len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES
            })
        };
        if opened.item.is_some() && too_large(&opened) {
            tracing::warn!(thread = %self.id, "a runless request card is too large to store: filed with its summary only");
            opened.item = None;
        }
        let mut events = if opened.kind == RequestKind::Question {
            self.superseded_message_questions()
        } else {
            Vec::new()
        };
        events.push(LogEvent::RequestOpened(opened));
        let recorded = self.append(events);
        if recorded.is_none() {
            // Nobody can see or answer an unrecorded request: decline it now so the engine does
            // not wait forever. The engine's error text can name the key: not logged.
            self.settled_session_keys.insert(key.clone());
            if let Some(s) = &self.session {
                let answer = RequestAnswer {
                    outcome: RequestOutcome::Decline,
                    text: None,
                    answers: None,
                };
                if s.session.answer_request(&key, answer).await.is_err() {
                    tracing::warn!(thread = %self.id, "failed to decline an unrecorded runless request");
                }
            }
            return;
        }
        self.session_requests.push((key, request_id));
    }

    /// `ContinuationRequested`: recorded like a child wake, as a quiet system input that runs
    /// through the normal queue and starts with start_continuation. A later offer replaces a
    /// pending one (cancelled while still queued).
    async fn on_continuation(&mut self, key: String, text: String) {
        let replaced: Vec<InputId> = self.continuations.drain(..).map(|(id, _)| id).collect();
        self.cancel_queued(&replaced);
        match self
            .accept_with(
                NewInput {
                    caller_run: None,
                    from: InputSource::System,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text,
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    mode: Some(InputMode::Followup),
                    client_request_id: format!("{CONTINUATION_PREFIX}{key}"),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    model_override: None,
                },
                Vec::new(),
                true,
            )
            .await
        {
            Ok(ack) => self.continuations.push((ack.input_id, key)),
            Err(refusal) => {
                tracing::warn!(thread = %self.id, code = ?refusal.code, "an engine continuation was not recorded");
            }
        }
    }

    /// Asks the running preparation to stop (cooperative; it settles through `Msg::Prepared`).
    fn cancel_preparation(&self) {
        if let Some(cancel) = &self.preparation_cancel {
            cancel.send_replace(true);
        }
    }

    /// Whether this thread's workspace preparation failed and waits for Retry.
    fn preparation_failed(&self) -> bool {
        self.host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
            .is_some_and(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed))
    }

    /// Whether the workspace keeps the queue from starting: it is being prepared (a task is
    /// started when none runs) or its preparation failed and waits for Retry.
    fn preparation_blocks(&mut self) -> bool {
        let Some(workspace) = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
        else {
            return false;
        };
        match workspace.preparation {
            Some(goat2_contracts::WorktreePreparation::Preparing) => {
                if !self.preparing {
                    self.start_preparation(&workspace);
                }
                true
            }
            Some(goat2_contracts::WorktreePreparation::Failed) => true,
            _ => false,
        }
    }

    fn on_prepared(
        &mut self,
        result: Result<
            crate::worktree::prepare::Prepared,
            crate::worktree::prepare::PreparationFailure,
        >,
    ) {
        // A successful preparation stays ready even after a late Stop: an async setup may
        // already run, and a Retry could launch a second copy. The Stop's hold keeps the input.
        self.preparation_cancel = None;
        self.preparing = false;
        self.host
            .inner
            .preparations
            .lock()
            .unwrap()
            .remove(&self.id);
        let ready = result.is_ok();
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return;
        };
        let events = crate::worktree::wiring::prepared_events(&self.id, card.workspace, result);
        // A delegated child's failed preparation ends no run: its parent hears it here (P1-01.7).
        let parent_notice =
            super::child_preparation::notice(&self.id, self.parent.as_ref(), &events);
        // The saved launch goes only once the ready workspace is in the log.
        if self.append(events).is_some() {
            if ready {
                crate::worktree::wiring::forget_launch(&self.host.inner.opts.data_dir, &self.id);
            }
            if let Some(notice) = parent_notice {
                notice.send(&self.host);
            }
        }
        self.maybe_start();
    }

    /// Starts the preparation task. Admission and registration happen under the registry lock
    /// that shutdown drains after it set `shutting_down`, so a task either is refused here or is
    /// in the registry shutdown aborts and awaits.
    fn start_preparation(&mut self, workspace: &goat2_contracts::ThreadWorkspace) {
        let data_dir = self.host.inner.opts.data_dir.clone();
        let saved = crate::worktree::wiring::load_launch(&data_dir, &self.id);
        let strategy = self
            .host
            .inner
            .workspace_strategies
            .lock()
            .unwrap()
            .get(&self.id)
            .cloned();
        let extras = {
            let mut extras = self.host.inner.workspace_extras.lock().unwrap();
            let current = extras.get(&self.id).cloned();
            if let Some(entry) = extras.get_mut(&self.id) {
                entry.skip_setup = false;
            }
            current
        };
        let request = match &saved {
            Err(detail) => Err(crate::worktree::prepare::PreparationFailure {
                error: format!("This thread's saved worktree launch cannot be read: {detail}"),
                can_retry: true,
                reason: goat2_contracts::PreparationFailureReason::InvalidInput,
                log: None,
                created: None,
                setup_script_approval: None,
            }),
            Ok(None) if self.host.inner.store.card(&self.id).is_some_and(|card| card.forked_from.is_some()) => {
                Err(crate::worktree::prepare::PreparationFailure {
                    error: "This fork's saved worktree launch is missing; its uncommitted changes cannot be recovered.".into(),
                    can_retry: false,
                    reason: goat2_contracts::PreparationFailureReason::InvalidInput,
                    log: None,
                    created: None,
                    setup_script_approval: None,
                })
            }
            Ok(saved) => {
                let saved_ref = saved.as_ref();
                let request = crate::worktree::wiring::request(
                    &self.host.inner.opts,
                    workspace,
                    strategy.or_else(|| saved_ref.map(|s| s.strategy.clone())),
                    extras
                        .or_else(|| saved_ref.map(|s| s.extras.clone()))
                        .unwrap_or_default(),
                    saved_ref,
                );
                // A thread without a saved launch (started before launches were saved) gets one
                // now, so this attempt can record its branch and checkout like any other.
                match request {
                    Ok(req) if saved.is_none() => crate::worktree::wiring::save_launch(
                        &data_dir,
                        &self.id,
                        &crate::worktree::wiring::StoredLaunch {
                            strategy: req.strategy.clone(),
                            extras: req.extras.clone(),
                            planned_branch: None,
                            created: None,
                            fork_admission: None,
                        },
                    )
                    .map(|()| req)
                    .map_err(|e| {
                        crate::worktree::prepare::PreparationFailure {
                            error: format!("Could not save this thread's worktree launch: {e}"),
                            can_retry: true,
                            reason: goat2_contracts::PreparationFailureReason::Add,
                            log: None,
                            created: None,
                            setup_script_approval: None,
                        }
                    }),
                    other => other,
                }
            }
        };
        let mut registry = self.host.inner.preparations.lock().unwrap();
        if self.host.is_shutting_down() {
            return;
        }
        self.preparing = true;
        self.preparation_gen += 1;
        let generation = self.preparation_gen;
        let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
        self.preparation_cancel = Some(cancel);
        let activity = self.host.inner.sched.preparation_activity();
        let tx = self.tx.clone();
        let id = self.id.clone();
        let prep_host = self.host.clone();
        let project_id = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.project_id);
        let task = tokio::spawn(async move {
            let _activity = activity;
            let done = tx.clone();
            let work = async move {
                #[cfg(test)]
                if PANIC_PREPARATION.lock().unwrap().remove(&id) {
                    panic!("injected preparation panic");
                }
                match request {
                    Ok(request) => {
                        let managed_root = request.project_root.clone();
                        if let Some(pid) = project_id.as_ref()
                            && matches!(
                                request.strategy,
                                goat2_contracts::WorkspaceStrategy::Worktree {
                                    start_from_origin: Some(false),
                                    ..
                                }
                            )
                        {
                            let _ = crate::projects::auto_pull::run_auto_pull_for_project_id(
                                &prep_host, pid,
                            )
                            .await;
                        }
                        let created_tx = tx.clone();
                        let on_progress =
                            move |progress: crate::worktree::prepare::PrepareProgress| {
                                crate::worktree::wiring::record_progress(
                                    &data_dir, &id, &progress,
                                )?;
                                if let crate::worktree::prepare::PrepareProgress::Created(created) =
                                    progress
                                {
                                    if let Err(error) = crate::worktree::managed_record::insert(
                                        &data_dir,
                                        std::path::Path::new(&created.path),
                                        &managed_root,
                                        id.as_str(),
                                    ) {
                                        tracing::warn!(%error, "could not record managed worktree ownership");
                                    }
                                    let _ = created_tx
                                        .send(Msg::PreparationCreated(generation, created));
                                }
                                Ok(())
                            };
                        crate::worktree::prepare::prepare_cancellable(
                            &crate::worktree::git::Git::default(),
                            &request,
                            &on_progress,
                            cancel_rx,
                        )
                        .await
                    }
                    Err(failure) => Err(failure),
                }
            };
            // P0-03.3 (v1 #3595): a preparation that panics still settles, as a failed
            // preparation with Retry, instead of leaving the card `preparing` with nothing behind
            // it. Caught in this task, so a shutdown abort still drops it (and its children).
            let result = futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(work))
                .await
                .unwrap_or_else(|_| {
                    Err(crate::worktree::prepare::PreparationFailure {
                        error:
                            "Preparing this worktree stopped unexpectedly. Retry prepares it again."
                                .into(),
                        can_retry: true,
                        reason: goat2_contracts::PreparationFailureReason::Add,
                        log: None,
                        created: None,
                        setup_script_approval: None,
                    })
                });
            let _ = done.send(Msg::Prepared(generation, result));
        });
        registry.insert(self.id.clone(), task);
    }

    /// Keeps a worktree the running preparation made on the card (still `preparing`), so a
    /// setup failure, a host stop or a Retry finds it instead of making another.
    fn on_preparation_created(&mut self, created: &crate::worktree::prepare::CreatedCheckout) {
        let Some(workspace) = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
            .filter(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Preparing))
        else {
            return;
        };
        self.append(vec![crate::worktree::wiring::workspace_changed(
            crate::worktree::wiring::with_created(workspace, created),
        )]);
    }

    /// v1 `thread.retry` (`entries/thread.ts:391`): only a failed workspace preparation is
    /// retried, without a new message; the queued inputs it held run once it is ready.
    /// The run the card shows as given up on ([ProviderWaitState::Exhausted]), while no run goes.
    fn exhausted_run(&self) -> Option<RunId> {
        if !matches!(self.phase, Phase::Idle) {
            return None;
        }
        self.host
            .runtime_of(&self.id)
            .and_then(|rt| rt.provider_wait)
            .filter(|w| w.state == goat2_contracts::ProviderWaitState::Exhausted)
            .map(|w| w.run_id)
    }

    /// retry_thread on a run the host gave up on (its provider did not recover): that run's
    /// messages are sent again as the person's follow-ups, keyed by run and input so a repeated
    /// Retry sends them once.
    #[inline(never)]
    fn retry_stalled_run(&mut self, run_id: RunId) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.retry_stalled_run_inner(run_id))
    }

    async fn retry_stalled_run_inner(&mut self, run_id: RunId) -> Result<(), Refusal> {
        let lines = self
            .host
            .store()
            .read_after(&self.id, 0)
            .map_err(|_| Refusal::new(Reason::Internal, "could not read the thread's log"))?;
        let input_ids: Vec<InputId> = lines
            .iter()
            .find_map(|line| match &line.event {
                LogEvent::RunStarted(started) if started.run_id == run_id => {
                    Some(started.input_ids.clone())
                }
                _ => None,
            })
            .unwrap_or_default();
        // Each input once per stalled run: one an earlier Retry already sent (all of them, or the
        // first ones before a refusal) is not sent again.
        let key = |input: &InputId| format!("retry:{run_id}:{input}");
        let resent: std::collections::HashSet<&str> = lines
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::InputAccepted(accepted) => Some(accepted.client_request_id.as_str()),
                _ => None,
            })
            .collect();
        let inputs: Vec<InputAccepted> = input_ids
            .iter()
            .filter_map(|id| {
                lines.iter().find_map(|line| match &line.event {
                    LogEvent::InputAccepted(accepted) if &accepted.input_id == id => {
                        Some(accepted.clone())
                    }
                    _ => None,
                })
            })
            .collect();
        if inputs.is_empty() {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "The stopped run has no message to send again; send a new message instead.",
            ));
        }
        let pending: Vec<InputAccepted> = inputs
            .into_iter()
            .filter(|accepted| !resent.contains(key(&accepted.input_id).as_str()))
            .collect();
        for accepted in pending {
            let client_request_id = key(&accepted.input_id);
            // Sent again as it was sent first: a person's message as theirs, an agent's as the
            // agent's. A child's result is not a child's report any more: a system input.
            let from = match accepted.from {
                InputSource::Child { .. } => InputSource::System,
                from => from,
            };
            self.accept_with(
                NewInput {
                    caller_run: None,
                    from,
                    created_by: accepted.created_by,
                    sender_thread_id: accepted.sender_thread_id,
                    creation_source: accepted.creation_source,
                    text: accepted.text,
                    attachments: accepted.attachments,
                    context_records: accepted.context_records,
                    mode: Some(InputMode::Followup),
                    client_request_id,
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    // Its one-reply model goes with it; the send checks it again.
                    model_override: accepted.model_override,
                },
                Vec::new(),
                false,
            )
            .await?;
        }
        self.publish_wait(None);
        Ok(())
    }

    /// The refusal a person saw: the latest `workspace_preparation` item, when it is
    /// `expected_run_id`'s and the workspace has not changed since (exactly one workspace change
    /// after it, the one that marked it failed, equal to `workspace`). Returns its reason and
    /// approval details; `None` when the latest refusal is another run's or the workspace moved on.
    fn observed_preparation_refusal(
        &self,
        workspace: &goat2_contracts::ThreadWorkspace,
        expected_run_id: &RunId,
    ) -> Result<Option<ObservedRefusal>, Refusal> {
        let before = self
            .host
            .inner
            .store
            .last_seq(&self.id)
            .unwrap_or(0)
            .saturating_add(1);
        let (lines, _) = self
            .host
            .inner
            .store
            .read_page(&self.id, before, 64)
            .map_err(|_| {
                Refusal::new(
                    Reason::NotAllowed,
                    "Could not verify the setup refusal for this retry.",
                )
            })?;
        let latest = lines
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, line)| match &line.event {
                LogEvent::ItemCompleted(done) => match &done.item.body {
                    TurnItemBody::WorkspacePreparation {
                        reason,
                        setup_script_approval,
                        ..
                    } => Some((index, reason, setup_script_approval, &done.run_id)),
                    _ => None,
                },
                _ => None,
            });
        let Some((index, reason, approval, run_id)) = latest else {
            return Ok(None);
        };
        let mut changes = lines[index + 1..]
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::ThreadChanged(change) => change.workspace.as_ref(),
                _ => None,
            });
        let unchanged =
            changes.next() == Some(&Some(workspace.clone())) && changes.next().is_none();
        if run_id != expected_run_id || !unchanged {
            return Ok(None);
        }
        Ok(Some((reason.clone(), approval.clone())))
    }

    /// `approve_worktree_script` (person-only WS frame): record the approval of the setup script
    /// or `post-checkout` hook the refusal `expected_run_id` showed, if it still hashes to
    /// `expected_digest`, then retry the preparation (Approve & Run). Nothing is approved when the
    /// refusal is not the latest, the digest differs from the one shown, or the file changed since.
    async fn approve_worktree_script(
        &mut self,
        expected_run_id: RunId,
        expected_digest: String,
    ) -> Result<(), Refusal> {
        use crate::worktree::setup_script::ShownApprovalError;
        use goat2_contracts::PreparationFailureReason;
        let not_offered = || {
            Refusal::new(
                Reason::NotAllowed,
                "Approve is only available for the setup script or hook the latest failed preparation showed.",
            )
        };
        let workspace = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
            .filter(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed))
            .ok_or_else(not_offered)?;
        let Some((Some(reason), Some(shown))) =
            self.observed_preparation_refusal(&workspace, &expected_run_id)?
        else {
            return Err(not_offered());
        };
        if shown.digest != expected_digest {
            return Err(not_offered());
        }
        let data_dir = self.host.inner.opts.data_dir.clone();
        let project_root = std::path::PathBuf::from(&workspace.root);
        let approved = match reason {
            PreparationFailureReason::SetupScript => {
                let (Some(worktree), true) = (workspace.worktree_path.clone(), workspace.managed)
                else {
                    return Err(not_offered());
                };
                let digest = expected_digest.clone();
                tokio::task::spawn_blocking(move || {
                    crate::worktree::setup_script::approve_shown_setup_script(
                        &data_dir,
                        &project_root,
                        std::path::Path::new(&worktree),
                        &digest,
                    )
                })
                .await
                .map_err(|e| Refusal::new(Reason::Internal, e.to_string()))?
            }
            PreparationFailureReason::WorktreeHook => {
                let git = crate::worktree::git::Git::default();
                let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
                match crate::worktree::create::resolve_post_checkout_hook(
                    &git,
                    &project_root,
                    home.as_deref(),
                )
                .await
                {
                    Ok(Some(hook)) => {
                        let digest = expected_digest.clone();
                        tokio::task::spawn_blocking(move || {
                            crate::worktree::setup_script::approve_shown_worktree_hook(
                                &data_dir,
                                &hook.repo_root,
                                crate::worktree::create::POST_CHECKOUT_HOOK,
                                &hook.path,
                                &digest,
                            )
                        })
                        .await
                        .map_err(|e| Refusal::new(Reason::Internal, e.to_string()))?
                    }
                    Ok(None) => Err(ShownApprovalError::NothingToApprove),
                    Err(e) => Err(ShownApprovalError::Store(
                        crate::worktree::setup_script::ScriptDigestError::StoreUnreadable {
                            detail: e.detail,
                        },
                    )),
                }
            }
            _ => return Err(not_offered()),
        };
        match approved {
            Ok(_) => {}
            Err(
                e @ (ShownApprovalError::Changed { .. } | ShownApprovalError::NothingToApprove),
            ) => {
                return Err(Refusal::new(Reason::NotAllowed, e.to_string()));
            }
            Err(ShownApprovalError::InvalidDigest) => return Err(not_offered()),
            Err(ShownApprovalError::Store(e)) => {
                tracing::warn!(thread = %self.id, error = ?e, "could not record a worktree script approval");
                return Err(Refusal::new(
                    Reason::Internal,
                    "Could not record the approval.",
                ));
            }
        }
        self.retry_preparation(false, Some(expected_run_id))
    }

    fn retry_preparation(
        &mut self,
        skip_setup: bool,
        expected_run_id: Option<RunId>,
    ) -> Result<(), Refusal> {
        let workspace = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
            .filter(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed))
            .ok_or_else(|| {
                Refusal::new(
                    Reason::NotAllowed,
                    "Only a failed workspace preparation can be retried; send a new message instead.",
                )
            })?;
        if skip_setup {
            let observed = expected_run_id
                .as_ref()
                .map(|run| self.observed_preparation_refusal(&workspace, run))
                .transpose()?
                .flatten();
            if !matches!(
                observed,
                Some((
                    Some(goat2_contracts::PreparationFailureReason::SetupScript),
                    Some(_)
                ))
            ) || workspace.worktree_path.is_none()
                || workspace.branch.is_none()
                || !workspace.managed
            {
                return Err(Refusal::new(
                    Reason::NotAllowed,
                    "Skip is only available for the failed setup script's worktree.",
                ));
            }
        }
        let mut workspace = workspace;
        workspace.preparation = Some(goat2_contracts::WorktreePreparation::Preparing);
        // After a restart the launch comes from its saved file (every option as asked), else
        // from the card. One guard: the map is never locked twice.
        let known = self
            .host
            .inner
            .workspace_strategies
            .lock()
            .unwrap()
            .contains_key(&self.id);
        if !known {
            // The saved launch has every option as asked; the card stands in for a thread
            // started before launches were saved. An unreadable launch is reported when the
            // preparation starts.
            let saved =
                crate::worktree::wiring::load_launch(&self.host.inner.opts.data_dir, &self.id)
                    .ok()
                    .flatten();
            let (strategy, extras) = match saved {
                Some(launch) => (Some(launch.strategy), launch.extras),
                None => (
                    crate::worktree::prepare::strategy_of(&workspace),
                    Default::default(),
                ),
            };
            if extras != crate::worktree::prepare::PrepareExtras::default() {
                self.host
                    .inner
                    .workspace_extras
                    .lock()
                    .unwrap()
                    .insert(self.id.clone(), extras);
            }
            if let Some(strategy) = strategy {
                self.host
                    .inner
                    .workspace_strategies
                    .lock()
                    .unwrap()
                    .insert(self.id.clone(), strategy);
            }
        }
        self.host
            .inner
            .workspace_extras
            .lock()
            .unwrap()
            .entry(self.id.clone())
            .or_default()
            .skip_setup = skip_setup;
        if self
            .append(vec![crate::worktree::wiring::workspace_changed(workspace)])
            .is_none()
        {
            return Err(Refusal::new(
                Reason::Internal,
                "Could not record the workspace retry.",
            ));
        }
        // Retry asks to continue the same queued input, also after a Stop ended the preparation.
        self.set_held(false);
        self.maybe_start();
        Ok(())
    }

    /// A card left `preparing` by a host stop shows as a failed preparation with Retry (PRD
    /// part5/worktree §3: nothing was sent, so it is "not sent yet", never "maybe sent").
    fn settle_interrupted_preparation(&mut self) {
        let Some(workspace) = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
        else {
            return;
        };
        if workspace.preparation != Some(goat2_contracts::WorktreePreparation::Preparing)
            || self
                .host
                .inner
                .workspace_strategies
                .lock()
                .unwrap()
                .contains_key(&self.id)
        {
            return;
        }
        let events = crate::worktree::wiring::prepared_events(
            &self.id,
            Some(workspace),
            Err(crate::worktree::prepare::PreparationFailure {
                error:
                    "GOAT stopped while it was preparing this worktree. Retry prepares it again."
                        .into(),
                can_retry: true,
                reason: goat2_contracts::PreparationFailureReason::Add,
                log: None,
                created: None,
                setup_script_approval: None,
            }),
        );
        // A delegated child's parent hears of it, as in on_prepared (P1-01.7).
        let parent_notice =
            super::child_preparation::notice(&self.id, self.parent.as_ref(), &events);
        if self.append(events).is_some()
            && let Some(notice) = parent_notice
        {
            notice.send(&self.host);
        }
    }

    fn persist_deferred_bot_switch(
        &self,
        pending: Option<goat2_contracts::ModelSelection>,
    ) -> Result<(), Refusal> {
        crate::bot::registry::set_pending_deferred_switch(&self.host, &self.id, pending)
            .map_err(|err| Refusal::new(Reason::Internal, err.to_string()))
    }

    fn sync_bot_profile_after_deferred_switch(
        &self,
        active_selection: goat2_contracts::ModelSelection,
    ) {
        if let Err(err) = crate::bot::registry::sync_bot_after_deferred_switch(
            &self.host,
            &self.id,
            active_selection,
        ) {
            tracing::warn!(
                thread = %self.id,
                %err,
                "bot profile not reconciled after deferred switch"
            );
        }
    }

    /// G16 [Msg::SwitchProvider]: moves a started thread to another provider instance through a
    /// context handoff. Consecutive switches before a turn runs (A -> B -> C or A -> B -> A)
    /// supersede the pending handoff. For regular threads a switch during an active run cleanly
    /// interrupts/stops the run first so `handoff_pending` and `TurnItemBody::Handoff` never
    /// wedge. Bot threads (`defer_if_busy: true`) instead defer a switch made while a run is
    /// active, so running work finishes on its original model and the next turn starts on the
    /// new provider.
    #[inline(never)]
    fn switch_provider(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        defer_if_busy: bool,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.switch_provider_inner(selection, defer_if_busy, runtime_mode, follow_up_mode))
    }

    async fn switch_provider_inner(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        defer_if_busy: bool,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> Result<(), Refusal> {
        let store = self.host.inner.store.clone();
        let card = store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if defer_if_busy {
            let fold = store
                .fold(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
            if card.engine.provider_instance_id == selection.instance_id {
                if card.engine.model_selection != selection {
                    self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            model_selection: Some(selection.clone()),
                            ..Default::default()
                        },
                    ))])?;
                }
                self.deferred_bot_switch = None;
                self.sync_bot_profile_after_deferred_switch(selection);
                return Ok(());
            }
            if fold.counters.inputs == 0 && fold.counters.runs == 0 && card.engine_ref.is_none() {
                self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection: Some(selection.clone()),
                        provider_instance_id: Some(selection.instance_id.clone()),
                        ..Default::default()
                    },
                ))])?;
                self.deferred_bot_switch = None;
                self.sync_bot_profile_after_deferred_switch(selection);
                return Ok(());
            }
            let busy = !matches!(self.phase, Phase::Idle)
                || !self.fork_holds.is_empty()
                || switch_blocker(&fold, false).is_some()
                || (self.session.is_none() && switch_blocker(&fold, true).is_some());
            if busy {
                self.persist_deferred_bot_switch(Some(selection.clone()))?;
                self.deferred_bot_switch = Some(selection);
                return Ok(());
            }
            let applied = selection.clone();
            let result = self.write_switch(selection, None, None).await;
            if result.is_ok() {
                self.deferred_bot_switch = None;
                self.sync_bot_profile_after_deferred_switch(applied);
            }
            return result;
        }
        if card.engine.provider_instance_id == selection.instance_id {
            let model_selection = (card.engine.model_selection != selection).then_some(selection);
            if model_selection.is_some() || runtime_mode.is_some() || follow_up_mode.is_some() {
                self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection,
                        runtime_mode,
                        follow_up_mode,
                        ..Default::default()
                    },
                ))])?;
            }
            return Ok(());
        }
        let fold = store
            .fold(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if !self.fork_holds.is_empty() {
            // A fork is copying the head; the source keeps its provider until the copy is done.
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "The thread is being forked; switch providers once the fork is made.",
            ));
        }
        // Check non-running blockers BEFORE stopping an active run so a resend hold never causes
        // a gratuitous interrupt.
        if !fold.held_inputs.is_empty()
            || fold
                .open_requests
                .iter()
                .any(|r| r.kind == RequestKind::Resend)
        {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                "Resend or drop the unconfirmed message before switching providers.",
            ));
        }
        if !fold.pending_steers.is_empty() {
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "A steer is currently in flight; switch providers once it settles.",
            ));
        }
        // Cleanly stop any in-flight start or active run before writing `provider.switched`,
        // deferring `maybe_start()` until after the switch is durable so queued work starts on
        // the new provider with the handoff context.
        match &mut self.phase {
            Phase::Idle => {}
            Phase::WaitingPermit | Phase::Starting(_) => {
                self.start_only = None;
                if let Some(wait) = self.permit_wait.take() {
                    wait.abort();
                }
                if let Some(wait) = self.plan_probe_wait.take() {
                    wait.abort();
                }
                self.host.inner.sched.withdraw(&self.id);
                if matches!(self.phase, Phase::Starting(_)) {
                    self.pgen += 1;
                    self.host.revoke_tokens(&self.id);
                }
                self.host.clear_start_hold_pending(&self.id, None);
                self.phase = Phase::Idle;
                self.workspace_hold = None;
                self.fail_pending_goal_control(Reason::NotAllowed, "provider switched");
                self.withdraw_starts();
            }
            Phase::Running(_) => {
                self.stop_screen().await?;
                let turn_id = {
                    let Phase::Running(run) = &mut self.phase else {
                        unreachable!("matched a running run");
                    };
                    run.stopping = true;
                    if run.interrupted_by.is_none() {
                        run.interrupted_by = Some(Box::new(InterruptedBy {
                            reason: Some("provider switched".to_owned()),
                            stopped_by: Some(goat2_contracts::StoppedBy::Person),
                        }));
                    }
                    run.turn_id.clone()
                };
                self.host.runtime_update(&self.id, |rt| rt.stopping = true);
                self.host.running_items_clear(&self.id);
                if !turn_id.is_empty()
                    && let Some(s) = &self.session
                {
                    let _ = s.session.interrupt(&turn_id).await;
                }
                if self.session.is_some() {
                    self.stop_session("provider switched").await;
                }
                self.finish_run_inner(
                    RunOutcome::Interrupted,
                    Some("provider switched".to_owned()),
                    false,
                )
                .await;
            }
        }
        let result = self
            .write_switch(selection, runtime_mode, follow_up_mode)
            .await;
        self.maybe_start();
        self.try_settle_after().await;
        result
    }

    /// Apply a bot provider switch deferred while the thread was busy. Returns `true` when a
    /// switch or same-provider model change was applied.
    #[inline(never)]
    fn apply_deferred_bot_switch(&mut self) -> BoxFuture<'_, bool> {
        Box::pin(self.apply_deferred_bot_switch_inner())
    }

    async fn apply_deferred_bot_switch_inner(&mut self) -> bool {
        let Some(selection) = self.deferred_bot_switch.clone() else {
            return false;
        };
        if !matches!(self.phase, Phase::Idle)
            || !self.fork_holds.is_empty()
            || self.deleted
            || self.is_fenced()
            || self.host.is_shutting_down()
        {
            return false;
        }
        let store = self.host.inner.store.clone();
        let Some(card) = store.card(&self.id) else {
            self.deferred_bot_switch = None;
            let _ = self.persist_deferred_bot_switch(None);
            return false;
        };
        let Some(fold) = store.fold(&self.id) else {
            self.deferred_bot_switch = None;
            let _ = self.persist_deferred_bot_switch(None);
            return false;
        };
        // No silent downgrade (PRD v3 invariant 1): the pending selection is applied only as the
        // current catalog can run it (same model or a same-or-newer one, every option kept).
        // Otherwise it stays pending (here, on disk and as the bot's default) and the catalog
        // pass reports why; a later catalog change or turn end tries again.
        let selection = match crate::bot::models::deferred_selection(&self.host, &selection) {
            Ok(Some(valid)) => valid,
            Ok(None) => return false,
            Err(refusal) => {
                if first_report(
                    &mut self.deferred_switch_refusal,
                    (selection.clone(), refusal.clone()),
                ) {
                    tracing::warn!(
                        thread = %self.id,
                        target = %selection.instance_id,
                        model = %selection.model,
                        refusal = ?refusal,
                        "deferred bot provider switch waits: {refusal}"
                    );
                }
                return false;
            }
        };
        self.deferred_switch_refusal = None;
        if card.engine.provider_instance_id == selection.instance_id {
            self.deferred_bot_switch = None;
            if card.engine.model_selection != selection {
                let _ = self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection: Some(selection.clone()),
                        ..Default::default()
                    },
                ))]);
            }
            self.sync_bot_profile_after_deferred_switch(selection);
            return true;
        }
        if (card.kind != ThreadKind::Bot && fold.pending_handoff.is_some())
            || switch_blocker(&fold, false).is_some()
        {
            return false;
        }
        if fold.counters.inputs == 0 && fold.counters.runs == 0 && card.engine_ref.is_none() {
            self.deferred_bot_switch = None;
            let _ = self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    model_selection: Some(selection.clone()),
                    provider_instance_id: Some(selection.instance_id.clone()),
                    ..Default::default()
                },
            ))]);
            self.sync_bot_profile_after_deferred_switch(selection);
            return true;
        }
        if !self
            .host
            .inner
            .providers
            .instance(selection.instance_id.as_str())
            .is_some_and(|i| i.enabled)
        {
            tracing::warn!(
                thread = %self.id,
                target = %selection.instance_id,
                "deferred bot provider switch dropped: target provider is no longer enabled"
            );
            self.deferred_bot_switch = None;
            self.sync_bot_profile_after_deferred_switch(crate::bot::registry::thread_selection(
                &card,
            ));
            return false;
        }
        match self.write_switch(selection.clone(), None, None).await {
            Ok(()) => {
                self.deferred_bot_switch = None;
                self.sync_bot_profile_after_deferred_switch(selection);
                true
            }
            Err(refusal) => {
                tracing::warn!(
                    thread = %self.id,
                    target = %selection.instance_id,
                    reason = %refusal.code.as_str(),
                    message = %refusal.message,
                    "deferred bot provider switch waiting for blocker to clear"
                );
                false
            }
        }
    }

    /// Write `provider.switched` (C5-24): the old instance's session ends first, so the next run
    /// starts on the new instance; the handoff stays pending until that run delivers it (H2).
    /// Consecutive switches before delivery supersede the pending handoff cleanly.
    #[inline(never)]
    fn write_switch(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.write_switch_inner(selection, runtime_mode, follow_up_mode))
    }

    async fn write_switch_inner(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> Result<(), Refusal> {
        let store = self.host.inner.store.clone();
        let card = store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if card.engine.provider_instance_id == selection.instance_id {
            let model_selection = (card.engine.model_selection != selection).then_some(selection);
            if model_selection.is_some() || runtime_mode.is_some() || follow_up_mode.is_some() {
                self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection,
                        runtime_mode,
                        follow_up_mode,
                        ..Default::default()
                    },
                ))])?;
            }
            return Ok(());
        }
        // The store refuses a move with something in flight (C5-24, lane A); a refused append
        // would fence the thread, so the same conditions are answered here first: what ending
        // the session cannot clear before it ends, its runless requests after.
        if let Some(fold) = store.fold(&self.id)
            && let Some(why) = switch_blocker(&fold, false)
        {
            return Err(Refusal::new(Reason::InvalidRequest, why));
        }
        if self.session.is_some() {
            // Ends the old instance's session; its runless requests close with it.
            self.stop_session("provider switched").await;
        }
        if let Some(fold) = store.fold(&self.id)
            && let Some(why) = switch_blocker(&fold, true)
        {
            return Err(Refusal::new(Reason::InvalidRequest, why));
        }
        let switched = goat2_contracts::ProviderSwitched {
            context_handoff_id: goat2_contracts::ContextHandoffId::new(new_id("handoff")),
            provider_instance_id: selection.instance_id.clone(),
            model_selection: selection,
            from_provider_instance_id: card.engine.provider_instance_id.clone(),
            from_model_selection: card.engine.model_selection.clone(),
            strategy: goat2_contracts::HandoffStrategy::FullThreadSummary,
        };
        let mut events = vec![LogEvent::ProviderSwitched(Box::new(switched))];
        if store.card(&self.id).is_some_and(|card| card.goal.is_some()) {
            events.push(LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                goal: None,
            }));
        }
        if runtime_mode.is_some() || follow_up_mode.is_some() {
            events.push(LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    runtime_mode,
                    follow_up_mode,
                    ..Default::default()
                },
            )));
        }
        self.write_durable(events)?;
        Ok(())
    }

    fn delay_disk_retry(&mut self) {
        if let Some(wait) = self.disk_retry_wait.take() {
            wait.abort();
        }
        let at = Instant::now() + std::time::Duration::from_secs(1);
        self.disk_retry_until = Some(at);
        let tx = self.tx.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep_until(at.into()).await;
            let _ = tx.send(Msg::Tick);
        });
        self.disk_retry_wait = Some(task.abort_handle());
    }

    fn requeue_overflow(&mut self, permit: RunPermit) {
        self.phase = Phase::Idle;
        self.withdraw_starts();
        drop(permit);
        self.maybe_start();
    }

    fn maybe_start(&mut self) {
        // Idle with no run: a hold left by a start that did not become a run goes now.
        if matches!(self.phase, Phase::Idle) {
            self.workspace_hold = None;
        }
        if !matches!(self.phase, Phase::Idle)
            || (self.held && self.start_only.is_none())
            || !self.fork_holds.is_empty()
            || self.resend_blocked()
            || self.is_fenced()
        {
            return;
        }
        if let Some(until) = self.disk_retry_until {
            if Instant::now() < until {
                return;
            }
            self.disk_retry_until = None;
            self.disk_retry_wait = None;
        }
        let pending = self.pending();
        let batch = self.batch_from(&pending);
        let Some(head) = batch.first() else {
            // A queued start's input left the queue while it waited: nothing starts.
            self.start_only = None;
            return;
        };
        // A worktree is prepared before the first run asks for a permit (PRD part5/worktree §3):
        // nothing is sent until it is ready, and a failed preparation holds the queue until
        // Retry (never retried by itself).
        if self.preparation_blocks() {
            return;
        }
        // The worktree folder is gone (a cleanup removed it while work was queued): restore it
        // first, as GOAT 1 does before every turn start; the start waits for it.
        if self.workspace_restoring || self.restore_missing_worktree() {
            return;
        }
        // A queued start runs its input now; a collect window waits only for the queue.
        if self.start_only.is_none()
            && let Some(at) = self.not_before
        {
            if Instant::now() < at {
                return;
            }
            self.not_before = None;
        }
        let priority = priority_of(&head.source);
        self.phase = Phase::WaitingPermit;
        self.permit_generation = self.permit_generation.wrapping_add(1);
        let mut rx = self.host.inner.sched.acquire_for(priority, self.id.clone());
        let tx = self.tx.clone();
        // Decided by the acquisition itself (a snapshot taken before it could race another
        // thread for the last slot): granted now, or the run waits and its inputs are queued.
        if let Ok(permit) = rx.try_recv() {
            self.start_admitted = true;
            // Granted in place: no wait to track (an older one is withdrawn, as on_permit does).
            if let Some(wait) = self.permit_wait.take() {
                wait.abort();
                self.host.inner.sched.withdraw(&self.id);
            }
            let _ = tx.send(Msg::Permit(permit));
            return;
        }
        self.start_admitted = false;
        self.withdraw_starts();
        let wait = tokio::spawn(async move {
            if let Ok(permit) = rx.await {
                let _ = tx.send(Msg::Permit(permit));
            }
        });
        self.permit_wait = Some(wait.abort_handle());
    }

    /// Starts the restore of this thread's worktree when its folder is missing and the thread
    /// records a worktree and branch; true while that restore runs (the start waits for
    /// [Msg::WorkspaceRecreated]). GOAT 1 restores before every local turn start
    /// (ProviderTurnStartService.ts:532-583, prepareTurnWorkspace.ts:27-86 @ 916b5ccc1b2). After a
    /// failed restore the next start fails without starting the engine, and the person's Retry
    /// or drop names the reason ([Actor::on_permit], [Actor::fail_before_send]).
    fn restore_missing_worktree(&mut self) -> bool {
        if self.restore_failure.is_some() {
            return false;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return false;
        };
        let Some(workspace) = card.workspace.as_ref() else {
            return false;
        };
        let cwd = card.resolved_cwd();
        let recorded = workspace
            .worktree_path
            .as_deref()
            .map(str::trim)
            .is_some_and(|path| !path.is_empty() && path == cwd);
        let branch = workspace
            .branch
            .as_deref()
            .is_some_and(|b| !b.trim().is_empty());
        // exists() follows a symlink: a dangling one counts as missing, and the restore refuses it.
        if !recorded || !branch || std::path::Path::new(cwd).exists() {
            return false;
        }
        self.workspace_restoring = true;
        self.withdraw_starts();
        tracing::info!(thread = %self.id, "the worktree folder is missing: restoring it before the start");
        let (host, thread, tx) = (self.host.clone(), self.id.clone(), self.tx.clone());
        let task = tokio::spawn(async move {
            let result = crate::worktree::restore::restore_missing_for_start(&host, &thread)
                .await
                .map(|restored| crate::worktree::restore::restore_notice(&restored))
                .map_err(|e| e.message);
            let _ = tx.send(Msg::WorkspaceRecreated(result));
        });
        self.host.track(&task);
        true
    }

    #[inline(never)]
    fn on_permit(&mut self, permit: RunPermit) -> BoxFuture<'_, ()> {
        Box::pin(self.on_permit_inner(permit))
    }

    async fn on_permit_inner(&mut self, permit: RunPermit) {
        // A newer wait may be outstanding (stop, then a new input, while this permit was on its
        // way): this permit starts the run, so that request is withdrawn.
        if let Some(wait) = self.permit_wait.take() {
            wait.abort();
            self.host.inner.sched.withdraw(&self.id);
        }
        if !matches!(self.phase, Phase::WaitingPermit) {
            return;
        }
        if self.host.disk_preflight_enabled() {
            let Some(card) = self.host.inner.store.card(&self.id) else {
                self.phase = Phase::Idle;
                self.workspace_hold = None;
                self.fail_pending_goal_control(
                    Reason::ThreadNotFound,
                    format!("thread {} not found", self.id),
                );
                return;
            };
            let cwd = crate::worktree::wiring::engine_in_workspace(&card).cwd;
            let inputs = self
                .batch_from(&self.pending())
                .iter()
                .map(|input| input.input_id.clone())
                .collect();
            let generation = self.permit_generation;
            let host = self.host.clone();
            let tx = self.tx.clone();
            let task = tokio::spawn(async move {
                let fresh = host.check_start_disk(std::path::Path::new(&cwd)).await;
                let _ = tx.send(Msg::DiskPermit {
                    generation,
                    permit,
                    inputs,
                    cwd,
                    fresh,
                });
            });
            self.permit_wait = Some(task.abort_handle());
            return;
        }
        self.on_checked_permit(permit).await;
    }

    #[inline(never)]
    fn on_checked_permit(&mut self, permit: RunPermit) -> BoxFuture<'_, ()> {
        Box::pin(self.on_checked_permit_inner(permit))
    }

    async fn on_checked_permit_inner(&mut self, permit: RunPermit) {
        let for_goal = self.pending_goal_control.is_some();
        // A start in flight never crosses the fence.
        if (!for_goal
            && ((self.held && self.start_only.is_none())
                || self.resend_blocked()
                || self.batch_from(&self.pending()).is_empty()))
            || self.is_fenced()
        {
            // A queued start's pick that cannot start now (its input left the queue while it
            // waited, the fence, a resend hold) does not happen: the thread is stopped again.
            self.start_only = None;
            self.phase = Phase::Idle;
            self.fail_pending_goal_control(
                Reason::NotAllowed,
                "goal control cannot start right now",
            );
            return;
        }
        // Internal wakes and replayed inputs can reach the scheduler without a fresh send. Watch
        // for finished terminals before checking, so a TUI that exits right after is not missed.
        let released = self
            .tui_check_needed
            .then(|| self.host.inner.terminals.watch_finished());
        if let Err(refusal) = self.check_tui_free().await {
            self.phase = Phase::Idle;
            if for_goal {
                self.fail_pending_goal_control(refusal.code, refusal.message);
                return;
            }
            // The session's terminal UI holds the thread: the start waits, its inputs queue.
            self.withdraw_starts();
            if let Some(released) = released {
                tracing::info!(thread = %self.id, reason = %refusal.message, queued = self.pending().len(), "queued work waits for the session's terminal UI");
                self.arm_tui_wait(released);
            }
            return;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            self.phase = Phase::Idle;
            self.fail_pending_goal_control(
                Reason::ThreadNotFound,
                format!("thread {} not found", self.id),
            );
            return;
        };
        if let Some(reason) = unsupported_plan_reason_now(&self.host, &card) {
            if for_goal {
                self.phase = Phase::Idle;
                self.fail_pending_goal_control(Reason::NotAvailable, reason);
                return;
            }
            self.fail_before_send(permit, &reason).await;
            return;
        }
        // The worktree could not be restored: the start fails here, the engine never starts
        // (GOAT 1 prepareTurnWorkspace.ts:78-83 returns Failed on a restore error). Whatever is
        // at that path now (a folder with other files, a symlink) is never worked in, and the
        // person's Retry or drop says why ([Actor::fail_before_send]).
        if self.restore_failure.is_some() {
            if for_goal {
                self.phase = Phase::Idle;
                self.fail_pending_goal_control(Reason::Internal, "the engine was not started");
                return;
            }
            self.fail_before_send(permit, "the engine was not started")
                .await;
            return;
        }
        // v1 channelSessionProfileFence.ts:37-48: a bot whose tools are narrower than all does
        // not run, on its own thread or a worker's (crate::bot::tools).
        if let Some(reason) = crate::bot::tools::refusal(&self.host, &card) {
            if for_goal {
                self.phase = Phase::Idle;
                self.fail_pending_goal_control(Reason::NotAllowed, reason);
                return;
            }
            self.fail_before_send(permit, &reason).await;
            return;
        }
        // Bot model policy: a reply whose model cannot run fails before an engine starts for it
        // (begin_run checks again right before the send).
        if let Err((reason, unavailable)) = self.turn_model(&card).await {
            if for_goal {
                self.phase = Phase::Idle;
                self.fail_pending_goal_control(Reason::NotAvailable, reason);
                return;
            }
            self.fail_before_send_with(permit, &reason, unavailable)
                .await;
            return;
        }
        // The run holds its folder shared until it ends (lane E, claim ordering of the worktree
        // removal): a cleanup removing it holds it exclusively, and then the start waits, with
        // its inputs queued, and tries again shortly.
        let engine = crate::worktree::wiring::engine_in_workspace(&card);
        match crate::worktree::lease::try_share(std::path::Path::new(&engine.cwd)) {
            Ok(hold) => self.workspace_hold = Some(hold),
            Err(reason) => {
                self.phase = Phase::Idle;
                if for_goal {
                    self.fail_pending_goal_control(Reason::NotAllowed, reason);
                    return;
                }
                self.withdraw_starts();
                tracing::info!(thread = %self.id, reason, "the start waits: its worktree is being cleaned up");
                self.not_before = Some(Instant::now() + std::time::Duration::from_secs(1));
                self.arm_tick();
                return;
            }
        }
        // A bot whose profile or notes changed since its session was briefed starts a fresh
        // engine session (v1 channelBotSessionRotation.ts). A pending provider handoff also
        // always starts a fresh engine session on the target provider (v1 ProviderHandoffPending.ts
        // + ProviderTurnStartService.ts:939-952: retries after Declined/Unknown/crash never reuse
        // an ambiguous native session).
        let rotate = crate::bot::rotation_due(&self.host, &card, card.engine_ref.as_ref());
        let pending_handoff_fresh = card.handoff_pending.is_some();
        let desired_cwd = engine.cwd.clone();
        let session_cwd_changed = self.session.as_ref().is_some_and(|s| s.cwd != desired_cwd);
        // P0-01.8 (v1 #3973; coordinator decision 2026-12-04): the live session carries frozen
        // memory that was turned off (or whose ceiling changed) since it started: a fresh session
        // without it, resuming the same conversation, takes this turn.
        let memory_withdrawn = self.session_memory_withdrawn();
        if (rotate.is_some() || pending_handoff_fresh || session_cwd_changed || memory_withdrawn)
            && self.session.is_some()
        {
            let reason = match rotate {
                Some(why) => format!("bot session rotation: {why}"),
                None if pending_handoff_fresh => {
                    "pending provider handoff requires a fresh session".to_owned()
                }
                None if memory_withdrawn => MEMORY_WITHDRAWN_RESTART.to_owned(),
                None => "workspace changed".to_owned(),
            };
            self.stop_session(&reason).await;
        }
        if let Some(session) = &self.session {
            let pending_ref = (card.engine_ref.as_ref() != Some(&session.engine_ref))
                .then(|| session.engine_ref.clone());
            if session.session.is_exited() {
                tracing::info!(
                    thread = %self.id,
                    "the engine session ended: starting a fresh engine session before the next turn"
                );
                self.stop_session("the engine session ended").await;
                if !for_goal && self.batch_from(&self.pending()).is_empty() {
                    self.start_only = None;
                    self.phase = Phase::Idle;
                    return;
                }
            } else if !self.stale_session_restartable() {
                if let Some(pending) = self.pending_goal_control.take() {
                    self.finish_goal_control(
                        pending.action,
                        Some(permit),
                        pending_ref,
                        pending.reply,
                    )
                    .await;
                    return;
                }
                Box::pin(self.begin_run(permit, pending_ref)).await;
                return;
            } else {
                // PRD providers P9: the reused session runs a program that changed since it started
                // (the terminal's program was updated or replaced). Stop it as the idle stop does
                // and start a new process below (resume, new process_generation, current provider
                // settings) before this turn; the permit stays held.
                tracing::info!(thread = %self.id, "the provider program changed: restarting the engine session before the next turn");
                self.stop_session("the provider program changed").await;
            }
        }
        // Nothing starts once the host is shutting down; an admitted start is tracked by the
        // host until it is registered or its engine is shut down.
        let Some(start) = self.host.admit_start() else {
            self.phase = Phase::Idle;
            self.workspace_hold = None;
            self.fail_pending_goal_control(Reason::NotAvailable, "the host is shutting down");
            return;
        };
        self.pgen += 1;
        let pgen = self.pgen;
        let spec_cwd = engine.cwd.clone();
        let spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: self.id.clone(),
            engine,
            resume: if rotate.is_some() || pending_handoff_fresh {
                None
            } else {
                card.engine_ref.clone()
            },
            mcp: McpEndpoint {
                url: self.host.inner.mcp_url.get().cloned().unwrap_or_default(),
                bearer_token: String::new(),
            },
            host_generation: self.host.inner.opts.host_generation,
            process_generation: pgen,
            // Composed once the provider instance and driver are resolved below so `<runtime_info>`,
            // capability-gated built-in skills, and `SessionSkills` reflect the real session.
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: Some(native_subagent_limit(
                &card.kind,
                self.host.inner.opts.max_children,
            )),
            skills: crate::engine::SessionSkills::default(),
        };
        self.phase = Phase::Starting(permit);
        // The process start waits for a start slot when every one is in use: then the input
        // is waiting, not starting.
        let held_slot = self.host.inner.sched.try_start_slot();
        let waited_for_slot = held_slot.is_none();
        let slot_inputs: Vec<_> = self
            .batch_from(&self.pending())
            .iter()
            .map(|input| input.input_id.clone())
            .collect();
        if held_slot.is_none() {
            self.start_admitted = false;
            self.withdraw_starts();
        }
        self.pending_starts += 1;
        let host = self.host.clone();
        let tx = self.tx.clone();
        let instance = card.engine.provider_instance_id.to_string();
        let task = tokio::spawn(async move {
            let _slot = match held_slot {
                Some(slot) => slot,
                None => host.inner.sched.start_slot().await,
            };
            let slot_valid = if waited_for_slot && host.disk_preflight_enabled() {
                let fresh = host.check_start_disk(std::path::Path::new(&spec_cwd)).await;
                let (reply, rx) = tokio::sync::oneshot::channel();
                tx.send(Msg::DiskStartSlot {
                    pgen,
                    inputs: slot_inputs,
                    cwd: spec_cwd.clone(),
                    fresh,
                    reply,
                })
                .is_ok()
                    && rx.await.unwrap_or(false)
            } else {
                true
            };
            if host.is_shutting_down() || !slot_valid {
                // Waited for a slot past the fence: the engine is never launched.
                host.settle_start(start);
                let _ = tx.send(Msg::Started {
                    usage_epoch: 0,
                    pgen,
                    start,
                    cwd: spec_cwd,
                    result: Err("the host is shutting down".to_owned()),
                    capabilities: StartedSessionCapabilities {
                        provider_instance_id: instance,
                        ..Default::default()
                    },
                    approval_guards: Vec::new(),
                    frozen_l1: None,
                    resumed_memory_state: None,
                    memory_policy: None,
                    memory_free_instructions: None,
                });
                return;
            }
            // Read before the settings: a write in between makes this session's rate limits stale
            // (dropped), never the other way round.
            let usage_epoch = host.inner.providers.usage_epoch(&instance);
            let provider_catalog_epoch = host.inner.providers.workspace_epoch(&instance);
            let mut approval_guards: Vec<
                crate::secrets::approval_values::ApprovalValueRegistration,
            > = Vec::new();
            let mut frozen_l1: Option<crate::memory::context::FrozenL1Context> = None;
            let mut resumed_memory_state: Option<
                crate::memory::context::PersistedSessionMemoryState,
            > = None;
            let mut memory_policy: Option<MemoryPolicy> = None;
            let mut memory_free_instructions: Option<crate::engine::Instructions> = None;
            let mut started_caps = StartedSessionCapabilities {
                provider_instance_id: instance.clone(),
                ..Default::default()
            };
            // The thread's provider instance picks the driver (the factory registry).
            let result = match host.inner.providers.factory_for_start(&instance) {
                Ok((factory, mut target, driver)) => {
                    let mut spec = spec;
                    spec.provider_catalog_epoch = provider_catalog_epoch;
                    let has_goat_tools = !spec.mcp.url.is_empty();
                    let screen_capable = factory.screen_approval_identity();
                    spec.mcp.bearer_token = host.issue_token(&spec.thread_id, pgen, screen_capable);
                    let card_workspace = host
                        .inner
                        .store
                        .card(&spec.thread_id)
                        .and_then(|card| card.workspace);
                    let scratch_home = host.inner.opts.skills_home_dir.clone().or_else(|| {
                        std::env::var_os("HOME")
                            .filter(|s| !s.is_empty())
                            .map(std::path::PathBuf::from)
                    });
                    inject_engine_workspace_env(
                        &mut target,
                        card_workspace.as_ref(),
                        &spec.engine.cwd,
                        scratch_home.as_deref(),
                        &host.inner.opts.data_dir,
                    );
                    spec.instance = Some(target);
                    let settings = host.inner.settings.get();
                    let browser_available =
                        has_goat_tools && screen_capable && host.inner.tab_port.tabs_ready();
                    let computer_use_available = has_goat_tools
                        && screen_capable
                        && host.inner.opts.app_engine.is_some()
                        && settings.computer_use_enabled;
                    let provider_code_mode = host
                        .inner
                        .providers
                        .instance(&instance)
                        .map(|i| crate::providers::settings::code_mode_of(&i.config))
                        .unwrap_or(goat2_contracts::ProviderCodeMode::Auto);
                    let code_mode_listed = has_goat_tools
                        && provider_code_mode != goat2_contracts::ProviderCodeMode::Off
                        && host.inner.sandbox_probe.gate_reason().is_none()
                        && crate::mcp::code_mode::static_native_code_mode(&driver) == Some(false);
                    let skill_caps = crate::skills::builtin::BuiltInSkillCapabilities {
                        screen_capable: has_goat_tools && screen_capable,
                        browser_available,
                        computer_use_available,
                        code_mode_available: code_mode_listed,
                    };
                    let data_dir = host.inner.opts.data_dir.clone();
                    let home_dir = host.inner.opts.skills_home_dir.clone();
                    let cwd_path = (!spec.engine.cwd.is_empty())
                        .then(|| std::path::PathBuf::from(&spec.engine.cwd));
                    let disabled_built_in = settings.disabled_built_in_skills.clone();
                    let active_source = crate::skills::skill_source_for_driver(&driver);
                    let capability_fence = host.inner.memory.send_fence_read().await;
                    let policy_generation =
                        host.inner.memory.policy_generation_for(&spec.thread_id);
                    let session_caps = crate::bot::capabilities::effective_thread_capabilities(
                        &host,
                        &spec.thread_id,
                    );
                    started_caps.policy = Some((policy_generation, session_caps));
                    drop(capability_fence);
                    let personal_skills = session_caps.personal_skills;
                    let session_skills = tokio::task::spawn_blocking(move || {
                        let extra_dirs = if personal_skills {
                            crate::skills::discover_skill_roots_for_driver(
                                &data_dir,
                                cwd_path.as_deref(),
                                home_dir.as_deref(),
                                active_source,
                                true,
                            )
                            .into_iter()
                            .map(|r| r.path)
                            .collect()
                        } else {
                            Vec::new()
                        };
                        crate::skills::builtin::build_session_skills(
                            &data_dir,
                            &skill_caps,
                            &disabled_built_in,
                            extra_dirs,
                            crate::mcp::listed,
                        )
                    })
                    .await
                    .unwrap_or_default();
                    // P0-01.8: the memory policy this session's memory is gathered under; checked
                    // again right before the engine starts.
                    let memory_generation =
                        host.inner.memory.policy_generation_for(&spec.thread_id);
                    let memory_ceiling_at_build = host.inner.memory.thread_ceiling(&spec.thread_id);
                    let mut is_bot_thread = false;
                    frozen_l1 = match host.inner.store.card(&spec.thread_id) {
                        Some(card) => {
                            is_bot_thread = card.kind == goat2_contracts::ThreadKind::Bot;
                            let memory_ceiling = host.inner.memory.thread_ceiling(&spec.thread_id);
                            let bot_profile = resolve_owning_bot(&host, &card);
                            let exclude_shared_memory =
                                !crate::bot::capabilities::effective_thread_capabilities(
                                    &host,
                                    &spec.thread_id,
                                )
                                .personal_memory;
                            let no_personal = !crate::bot::capabilities::personal_memory_access(
                                &host,
                                &spec.thread_id,
                            );
                            let effective = memory_ceiling
                                .resolve(settings.memory_enabled && !no_personal, &card.kind);
                            // If resuming an existing provider conversation (`spec.resume`), reuse
                            // its persisted frozen L1 + dedup state so prompt cache & `l1_hash`
                            // stay immutable across idle stops and restarts (Invariant #6, §2 #4).
                            if effective != goat2_contracts::MemoryAccessCeiling::None
                                && let Some(resume_ref) = &spec.resume
                                && let Some(persisted) =
                                    crate::memory::context::load_resumed_session_memory_state(
                                        &host.inner.memory,
                                        &spec.thread_id,
                                        resume_ref,
                                        exclude_shared_memory,
                                        effective,
                                    )
                                    .await
                            {
                                let reused_l1 = persisted.frozen_l1.clone();
                                resumed_memory_state = Some(persisted);
                                reused_l1
                            } else {
                                let opts = crate::memory::context::SessionMemoryOptions {
                                    memory_enabled: settings.memory_enabled && !no_personal,
                                    thread_kind: card.kind.clone(),
                                    ceiling: memory_ceiling,
                                    bot_id: bot_profile
                                        .as_ref()
                                        .map(|b| b.bot_id.as_str().to_owned()),
                                    exclude_shared_memory,
                                    incognito: false,
                                    thread_id: Some(spec.thread_id.clone()),
                                };
                                crate::memory::context::build_frozen_session_l1(
                                    &host.inner.memory,
                                    &opts,
                                )
                                .await
                            }
                        }
                        // Fail closed when the thread card is missing.
                        None => None,
                    };
                    memory_policy = frozen_l1
                        .is_some()
                        .then_some((memory_generation, memory_ceiling_at_build));
                    let memory_block = frozen_l1.as_ref().map(|f| f.rendered.clone());
                    let mut instr_ctx = super::instructions::SessionInstructionsContext {
                        has_goat_tools,
                        is_bot: is_bot_thread,
                        harness: super::instructions::harness_label(&driver),
                        model: Some(spec.engine.model_selection.model.clone()),
                        model_name: None,
                        reasoning_effort: super::instructions::extract_reasoning_effort(
                            spec.engine.model_selection.options.as_deref(),
                        ),
                        native_subagents: spec.native_subagent_limit != Some(0),
                        screen_code: session_skills
                            .built_in_skills
                            .iter()
                            .any(|s| s == "screen-code"),
                        screen_code_skill_path: session_skills.screen_code_skill_path.clone(),
                        browser: session_skills
                            .built_in_skills
                            .iter()
                            .any(|s| s == "browser"),
                        browser_skill_path: session_skills.browser_skill_path.clone(),
                        computer_use: session_skills
                            .built_in_skills
                            .iter()
                            .any(|s| s == "computer-use"),
                        computer_use_skill_path: session_skills.computer_use_skill_path.clone(),
                        code_mode_listed,
                        code_mode_skill_path: session_skills.code_mode_skill_path.clone(),
                        memory_block,
                    };
                    let screen_listed = has_goat_tools && crate::mcp::listed("screen.run");
                    let code_run_listed = has_goat_tools && crate::mcp::listed("code.run");
                    started_caps.has_goat_tools = has_goat_tools;
                    started_caps.screen_capable = screen_capable;
                    started_caps.initial_caps = crate::skills::builtin::SessionCapabilityMask {
                        screen_capable: screen_listed && instr_ctx.screen_code,
                        browser_capable: screen_listed && instr_ctx.browser,
                        computer_use_enabled: screen_listed && instr_ctx.computer_use,
                        code_mode_listed: code_run_listed
                            && session_skills
                                .built_in_skills
                                .iter()
                                .any(|s| s == "code-mode"),
                    };
                    spec.instructions = Some(crate::engine::Instructions {
                        append_system_prompt: Some(
                            super::instructions::compose_session_instructions(
                                &instr_ctx,
                                crate::mcp::listed,
                            ),
                        ),
                        first_message_preamble: None,
                    });
                    spec.skills = session_skills;
                    // User-configured MCP servers may carry stored credentials or reach an
                    // already-authenticated account. Do not resolve or attach them to a session
                    // whose capability ceiling excludes personal vaults.
                    if session_caps.personal_vaults
                        && let Ok(store) = &host.inner.mcp_servers
                    {
                        let resolved = store
                            .resolve_for_driver_kind(
                                &driver,
                                &settings,
                                Some(host.inner.secret_reader.as_ref()),
                                &host.inner.approval_values,
                            )
                            .await;
                        for skipped in &resolved.skipped {
                            match skipped.reason {
                                crate::mcp_servers::SkipReason::Disabled => {}
                                crate::mcp_servers::SkipReason::UnsupportedTransport => {
                                    tracing::debug!(
                                        thread = %spec.thread_id,
                                        server = %skipped.name,
                                        reason = ?skipped.reason,
                                        "skipping external MCP server with unsupported transport"
                                    );
                                }
                                _ => {
                                    tracing::warn!(
                                        thread = %spec.thread_id,
                                        server = %skipped.name,
                                        reason = ?skipped.reason,
                                        "skipping external MCP server for engine session"
                                    );
                                }
                            }
                        }
                        spec.external_mcp_servers = resolved.servers;
                        approval_guards = resolved.approval_guards;
                    }
                    if !crate::bot::capabilities::effective_thread_capabilities(
                        &host,
                        &spec.thread_id,
                    )
                    .personal_vaults
                    {
                        spec.external_mcp_servers.clear();
                        approval_guards.clear();
                    }
                    started_caps.mcp_config = Some(mcp_telemetry_config(
                        &host.inner.mcp_telemetry,
                        &driver,
                        has_goat_tools,
                        &spec.external_mcp_servers,
                    ));
                    let current = host.inner.store.card(&spec.thread_id);
                    let refusal = if let Some(card) = current.as_ref() {
                        if card.engine.provider_instance_id != spec.engine.provider_instance_id {
                            Some("provider changed before engine start; retry the input".to_owned())
                        } else {
                            unsupported_plan_reason(&host, card).await
                        }
                    } else {
                        None
                    };
                    if host.is_shutting_down() {
                        approval_guards.clear();
                        Err("the host is shutting down".to_owned())
                    } else if let Some(reason) = refusal {
                        approval_guards.clear();
                        Err(reason)
                    } else if current.is_none() {
                        approval_guards.clear();
                        Err("thread disappeared before engine start".to_owned())
                    } else if host.new_run_pressure_held() {
                        approval_guards.clear();
                        let _ = tx.send(Msg::OverflowDuringStart { pgen });
                        Err("resource pressure held this start".to_owned())
                    } else {
                        #[cfg(test)]
                        if frozen_l1.is_some() {
                            super::commands::pause_test_memory(&format!(
                                "start-memory-pause:{}",
                                spec.thread_id
                            ))
                            .await;
                        }
                        // P0-01.8 (v1 #3973): memory turned off, or this thread's ceiling changed,
                        // while the session was being prepared (skills, MCP servers: awaits since
                        // the L1 block was built): the session starts without that memory.
                        if frozen_l1.is_some()
                            && !memory_send_allowed(
                                &host,
                                &spec.thread_id,
                                memory_generation,
                                memory_ceiling_at_build,
                            )
                        {
                            frozen_l1 = None;
                            resumed_memory_state = None;
                            instr_ctx.memory_block = None;
                            spec.instructions = Some(crate::engine::Instructions {
                                append_system_prompt: Some(
                                    super::instructions::compose_session_instructions(
                                        &instr_ctx,
                                        crate::mcp::listed,
                                    ),
                                ),
                                first_message_preamble: None,
                            });
                        }
                        // P0-01.8: the same instructions without `<goat_memory>`, built the way the
                        // check above builds them: what the engine's own copy is replaced with if
                        // this memory is withdrawn while the session lives.
                        memory_free_instructions = frozen_l1.is_some().then(|| {
                            let block = instr_ctx.memory_block.take();
                            let text = super::instructions::compose_session_instructions(
                                &instr_ctx,
                                crate::mcp::listed,
                            );
                            instr_ctx.memory_block = block;
                            crate::engine::Instructions {
                                append_system_prompt: Some(text),
                                first_message_preamble: None,
                            }
                        });
                        // Still allowed: a driver that supports it passes its write of these
                        // instructions through a gate that checks the policy again under the memory
                        // send fence; for the others the check above is the last one.
                        let started = if host.new_run_pressure_held() {
                            let _ = tx.send(Msg::OverflowDuringStart { pgen });
                            Err(crate::engine::EngineError::StartFailed(
                                "resource pressure held this start".to_owned(),
                            ))
                        } else if factory.send_gate_support() {
                            let gate: Arc<dyn crate::engine::SendGate> = Arc::new(MemorySendGate {
                                host: Arc::downgrade(&host.inner),
                                thread: spec.thread_id.clone(),
                                policies: if frozen_l1.is_some() {
                                    vec![(memory_generation, memory_ceiling_at_build)]
                                } else {
                                    vec![]
                                },
                                capability_policy: started_caps.policy,
                            });
                            match factory.start_gated(spec.clone(), Some(gate)).await {
                                // P0-01.8: memory was turned off after the check above, before the
                                // driver wrote the instructions; nothing was started: start
                                // without that memory, as the check above would have.
                                Err(crate::engine::EngineError::NotAllowed(reason))
                                    if crate::engine::is_send_refused(&reason) =>
                                {
                                    frozen_l1 = None;
                                    resumed_memory_state = None;
                                    memory_free_instructions = None;
                                    instr_ctx.memory_block = None;
                                    spec.instructions = Some(crate::engine::Instructions {
                                        append_system_prompt: Some(
                                            super::instructions::compose_session_instructions(
                                                &instr_ctx,
                                                crate::mcp::listed,
                                            ),
                                        ),
                                        first_message_preamble: None,
                                    });
                                    // Rebuild the external-server selection under the current
                                    // capability policy; never retry with the refused spec.
                                    spec.external_mcp_servers.clear();
                                    approval_guards.clear();
                                    let generation =
                                        host.inner.memory.policy_generation_for(&spec.thread_id);
                                    let caps =
                                        crate::bot::capabilities::effective_thread_capabilities(
                                            &host,
                                            &spec.thread_id,
                                        );
                                    started_caps.policy = Some((generation, caps));
                                    if !caps.personal_skills {
                                        spec.skills = crate::engine::SessionSkills::default();
                                    }
                                    if caps.personal_vaults
                                        && let Ok(store) = &host.inner.mcp_servers
                                    {
                                        let resolved = store
                                            .resolve_for_driver_kind(
                                                &driver,
                                                &host.inner.settings.get(),
                                                Some(host.inner.secret_reader.as_ref()),
                                                &host.inner.approval_values,
                                            )
                                            .await;
                                        spec.external_mcp_servers = resolved.servers;
                                        approval_guards = resolved.approval_guards;
                                    }
                                    if host.new_run_pressure_held() {
                                        let _ = tx.send(Msg::OverflowDuringStart { pgen });
                                        Err(crate::engine::EngineError::StartFailed(
                                            "resource pressure held this start".to_owned(),
                                        ))
                                    } else {
                                        let retry_gate: Arc<dyn crate::engine::SendGate> =
                                            Arc::new(MemorySendGate {
                                                host: Arc::downgrade(&host.inner),
                                                thread: spec.thread_id.clone(),
                                                policies: vec![],
                                                capability_policy: started_caps.policy,
                                            });
                                        factory.start_gated(spec, Some(retry_gate)).await
                                    }
                                }
                                other => other,
                            }
                        } else {
                            let fence = host.inner.memory.send_fence_read().await;
                            if !capability_policy_current(
                                &host,
                                &spec.thread_id,
                                started_caps.policy,
                            ) {
                                drop(fence);
                                Err(crate::engine::EngineError::NotAllowed(
                                    "capability policy changed during start".into(),
                                ))
                            } else {
                                let result = factory.start(spec).await;
                                drop(fence);
                                result
                            }
                        }
                        .map_err(|e| start_failure(&e));
                        if started.is_err() {
                            approval_guards.clear();
                        }
                        started
                    }
                }
                Err(reason) => Err(format!("engine start failed: {reason}")),
            };
            if let Ok(handle) = &result
                && host.start_produced(start, handle.session.process_group_id())
            {
                // Shutdown began while it launched: stop it here, inside the shutdown budget
                // (past it, the host kills this group).
                if let Ok(handle) = result {
                    handle.session.shutdown().await;
                }
                drop(approval_guards);
                host.settle_start(start);
                let _ = tx.send(Msg::Started {
                    usage_epoch,
                    pgen,
                    start,
                    cwd: spec_cwd,
                    result: Err("the host is shutting down".to_owned()),
                    capabilities: started_caps,
                    approval_guards: Vec::new(),
                    frozen_l1: None,
                    resumed_memory_state: None,
                    memory_policy: None,
                    memory_free_instructions: None,
                });
                return;
            }
            let _ = tx.send(Msg::Started {
                usage_epoch,
                pgen,
                start,
                cwd: spec_cwd,
                result,
                capabilities: started_caps,
                approval_guards,
                frozen_l1,
                resumed_memory_state,
                memory_policy,
                memory_free_instructions,
            });
        });
        self.host.start_task(start, task.abort_handle());
    }

    #[inline(never)]
    fn on_started(&mut self, started: StartedPayload) -> BoxFuture<'_, ()> {
        Box::pin(self.on_started_inner(started))
    }

    async fn on_started_inner(&mut self, started: StartedPayload) {
        let StartedPayload {
            pgen,
            start,
            cwd,
            result,
            usage_epoch,
            capabilities,
            approval_guards,
            frozen_l1,
            resumed_memory_state,
            memory_policy,
            memory_free_instructions,
        } = started;
        // Every way out settles the start, after any engine shutdown below has finished.
        let _settle = SettleStart(self.host.clone(), start);
        if pgen != self.pgen {
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            return;
        }
        let Phase::Starting(permit) = std::mem::replace(&mut self.phase, Phase::Idle) else {
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            return;
        };
        if self.is_fenced() {
            // Started after the fence tripped: shut it down, start no run.
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            drop(permit);
            self.workspace_hold = None;
            self.fail_pending_goal_control(
                Reason::RestartRequired,
                "this thread could not save its log; restart GOAT to continue",
            );
            return;
        }
        match result {
            Ok(handle) => {
                // Provider start may finish after the policy changed, even if it had no L1
                // memory. Do not admit a session built for an earlier capability generation.
                let policy_fence = self.host.inner.memory.send_fence_read().await;
                if !capability_policy_current(&self.host, &self.id, capabilities.policy) {
                    handle.session.shutdown().await;
                    drop(policy_fence);
                    drop(permit);
                    self.maybe_start();
                    return;
                }
                // Durable: a brief whose turn never ran is sent again, also after a restart.
                if self.host.inner.store.card(&self.id).is_some_and(|c| {
                    crate::bot::brief_needed(&self.host, &c, &handle.engine_ref)
                        || (!crate::bot::capabilities::personal_memory_access(&self.host, &c.id)
                            && resolve_owning_bot(&self.host, &c).is_some())
                }) {
                    self.brief_due = Some(handle.engine_ref.clone());
                }
                let session: Arc<dyn EngineSession> = Arc::from(handle.session);
                if !self
                    .host
                    .register_session(&self.id, start, pgen, session.clone())
                {
                    // The host is shutting down: this engine is not registered, it stops.
                    session.shutdown().await;
                    drop(permit);
                    self.workspace_hold = None;
                    self.fail_pending_goal_control(
                        Reason::NotAvailable,
                        "the host is shutting down",
                    );
                    return;
                }
                if let Some(config) = capabilities.mcp_config.clone() {
                    self.host.inner.mcp_telemetry.session_registered(
                        self.id.as_str(),
                        pgen,
                        config,
                        chrono::Utc::now().timestamp_millis(),
                    );
                }
                self.host.engine_groups_changed();
                let (
                    provided_receipt_recorded,
                    recalled_chunks,
                    recalled_turns_count,
                    last_user_message,
                ) = match resumed_memory_state {
                    Some(restored) if restored.engine_ref == handle.engine_ref => (
                        restored.provided_receipt_recorded,
                        restored.recalled_chunks.into_iter().collect(),
                        restored.recalled_turns_count,
                        restored.last_user_message,
                    ),
                    _ => (false, std::collections::HashSet::new(), 0, None),
                };
                crate::memory::context::persist_session_memory_state(
                    self.host.inner.memory.memory_root().to_path_buf(),
                    self.id.clone(),
                    crate::memory::context::PersistedSessionMemoryState {
                        engine_ref: handle.engine_ref.clone(),
                        frozen_l1: frozen_l1.clone(),
                        provided_receipt_recorded,
                        recalled_chunks: recalled_chunks.iter().cloned().collect(),
                        recalled_turns_count,
                        last_user_message: last_user_message.clone(),
                    },
                );
                if self
                    .session
                    .replace(Session {
                        pgen,
                        session,
                        cwd,
                        engine_ref: handle.engine_ref.clone(),
                        driver: handle.engine_ref.driver.clone(),
                        usage_epoch,
                        has_goat_tools: capabilities.has_goat_tools,
                        screen_capable: capabilities.screen_capable,
                        provider_instance_id: capabilities.provider_instance_id,
                        injected_caps: capabilities.initial_caps,
                        _secret_guards: approval_guards,
                        capability_policy: capabilities.policy,
                        memory_policy: memory_policy.filter(|_| frozen_l1.is_some()),
                        memory_free_instructions: memory_free_instructions
                            .filter(|_| frozen_l1.is_some()),
                        memory_withdrawal: None,
                        frozen_l1,
                        provided_receipt_recorded,
                        recalled_chunks,
                        recalled_turns_count,
                        last_user_message,
                    })
                    .is_none()
                {
                    self.host.inner.memory.on_session_started();
                }
                let mut events = handle.events;
                let tx = self.tx.clone();
                let (host, thread) = (self.host.clone(), self.id.clone());
                tokio::spawn(async move {
                    let mut exited = false;
                    while let Some(event) = events.recv().await {
                        exited |= matches!(event, EngineEvent::Exited { .. });
                        if let EngineEvent::TurnStarted { run_id, turn } = &event {
                            host.bind_start_gate(&thread, pgen, run_id, &turn.id);
                        }
                        if let EngineEvent::StartHoldChanged { run_id, hold } = &event {
                            host.publish_start_hold(&thread, pgen, run_id, hold.clone());
                        }
                        if tx.send(Msg::Engine { pgen, event }).is_err() {
                            return;
                        }
                    }
                    if !exited {
                        let _ = tx.send(Msg::Engine {
                            pgen,
                            event: EngineEvent::Exited {
                                reason: "engine event stream closed".to_owned(),
                            },
                        });
                    }
                });
                self.host
                    .inner
                    .memory_withdrawals
                    .session_started(&self.id, pgen);
                drop(policy_fence);
                if let Some(pending) = self.pending_goal_control.take() {
                    self.finish_goal_control(
                        pending.action,
                        Some(permit),
                        Some(handle.engine_ref),
                        pending.reply,
                    )
                    .await;
                } else {
                    Box::pin(self.begin_run(permit, Some(handle.engine_ref))).await;
                }
                // P0-01.8: a memory-off or ceiling change that committed while this session was
                // starting found no session here to withdraw from. A run on a withdrawn session
                // stops it above; one still live withdraws now.
                if self.session.as_ref().is_some_and(|s| s.pgen == pgen) {
                    self.withdraw_session_memory();
                }
            }
            Err(reason) => {
                self.host.revoke_tokens(&self.id);
                if let Some(pending) = self.pending_goal_control.take() {
                    drop(permit);
                    self.workspace_hold = None;
                    let _ = pending
                        .reply
                        .send(Err(Refusal::new(Reason::Internal, reason)));
                } else {
                    self.fail_before_send(permit, &reason).await;
                }
            }
        }
    }

    fn fail_pending_goal_control(&mut self, reason: Reason, message: impl Into<String>) {
        if let Some(pending) = self.pending_goal_control.take() {
            let _ = pending.reply.send(Err(Refusal::new(reason, message)));
        }
    }

    #[inline(never)]
    fn on_goal_control(
        &mut self,
        action: goat2_contracts::GoalControlAction,
        reply: Reply<goat2_contracts::GoalControlResult>,
    ) -> Option<BoxFuture<'_, ()>> {
        if self.is_fenced() {
            let _ = reply.send(Err(fenced_refusal()));
            return None;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            let _ = reply.send(Err(Refusal::new(
                Reason::ThreadNotFound,
                format!("thread {} not found", self.id),
            )));
            return None;
        };
        if card.archived_at.is_some() {
            let _ = reply.send(Err(Refusal::new(
                Reason::NotAllowed,
                "cannot control the goal of an archived thread",
            )));
            return None;
        }
        if self.pending_goal_control.is_some() {
            let _ = reply.send(Err(Refusal::new(
                Reason::ThreadRunning,
                "a goal control request is already in flight",
            )));
            return None;
        }
        let has_live_session = self
            .session
            .as_ref()
            .is_some_and(|s| !s.session.is_exited());
        // Pause and Clear on an already-live session run immediately, including while a turn runs.
        if has_live_session && !matches!(action, goat2_contracts::GoalControlAction::Resume) {
            return Some(self.finish_goal_control(action, None, None, reply));
        }
        if !matches!(self.phase, Phase::Idle) {
            let _ = reply.send(Err(Refusal::new(
                Reason::ThreadRunning,
                "a turn is already running in this thread",
            )));
            return None;
        }
        if !has_live_session && card.engine_ref.is_none() {
            let _ = reply.send(Err(Refusal::new(
                Reason::NotAvailable,
                "this thread has no active provider session yet",
            )));
            return None;
        }
        self.pending_goal_control = Some(PendingGoalControl { action, reply });
        self.phase = Phase::WaitingPermit;
        self.permit_generation = self.permit_generation.wrapping_add(1);
        let mut rx = self
            .host
            .inner
            .sched
            .acquire_for(Priority::Human, self.id.clone());
        let tx = self.tx.clone();
        if let Ok(permit) = rx.try_recv() {
            self.start_admitted = true;
            if let Some(wait) = self.permit_wait.take() {
                wait.abort();
                self.host.inner.sched.withdraw(&self.id);
            }
            // Route through the mailbox like `maybe_start` so `on_goal_control` never nests
            // `on_permit`'s debug future on the `Actor::handle` stack.
            let _ = tx.send(Msg::Permit(permit));
            return None;
        }
        self.start_admitted = false;
        let task = tokio::spawn(async move {
            if let Ok(permit) = rx.await {
                let _ = tx.send(Msg::Permit(permit));
            }
        });
        if let Some(prev) = self.permit_wait.replace(task.abort_handle()) {
            prev.abort();
        }
        None
    }

    #[inline(never)]
    fn finish_goal_control(
        &mut self,
        action: goat2_contracts::GoalControlAction,
        permit: Option<RunPermit>,
        engine_ref: Option<goat2_contracts::EngineRef>,
        reply: Reply<goat2_contracts::GoalControlResult>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let Some((session, driver, pgen)) = self
                .session
                .as_ref()
                .map(|s| (s.session.clone(), s.driver.clone(), s.pgen))
            else {
                if permit.is_some() {
                    self.phase = Phase::Idle;
                    self.workspace_hold = None;
                }
                let _ = reply.send(Err(Refusal::new(
                    Reason::NotAvailable,
                    "no provider session is running for this thread",
                )));
                return;
            };
            let Some(card) = self.host.inner.store.card(&self.id) else {
                if permit.is_some() {
                    self.phase = Phase::Idle;
                    self.workspace_hold = None;
                }
                let _ = reply.send(Err(Refusal::new(
                    Reason::ThreadNotFound,
                    format!("thread {} not found", self.id),
                )));
                return;
            };
            let is_resume = matches!(action, goat2_contracts::GoalControlAction::Resume);
            let run_id = is_resume.then(|| RunId::new(new_id("run")));
            if let (Some(run_id), Some(permit)) = (run_id.as_ref(), permit.as_ref()) {
                let slot = permit.slot();
                if session.reports_turn_started() {
                    self.host.open_start_gate(
                        &self.id,
                        run_id,
                        pgen,
                        slot,
                        crate::screen::ScreenBindingHints::default(),
                    );
                } else {
                    self.host.runtime_update(&self.id, |rt| {
                        if rt.active_run.as_ref() != Some(run_id) {
                            rt.report = None;
                            rt.notified.clear();
                            rt.last_answer.clear();
                        }
                        rt.busy = true;
                        rt.active_run = Some(run_id.clone());
                        rt.stopping = false;
                        rt.start_hold = None;
                        rt.start_hold_pending_run = None;
                        rt.pending_start = None;
                        rt.run_stop = None;
                        rt.screen_turn_id = None;
                        rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
                        rt.run_slot = Some(slot);
                        rt.session_alive = true;
                        rt.process_generation = pgen;
                    });
                }
            }
            let result = session.goal_control(action, run_id.clone()).await;
            match result {
                Ok(outcome) => {
                    let mut events = Vec::new();
                    if card.goal != outcome.goal {
                        events.push(LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                            goal: outcome.goal.clone(),
                        }));
                    }
                    match (outcome.resumed_turn_id, run_id, permit) {
                        (Some(turn_id), Some(run_id), Some(permit)) => {
                            permit.turn_accepted();
                            let settings = TurnSettings {
                                run_id: Some(run_id.clone()),
                                model_selection: card.engine.model_selection.clone(),
                                runtime_mode: card.engine.runtime_mode.clone(),
                                interaction_mode: if self.host.is_thread_in_plan_mode(&self.id) {
                                    goat2_contracts::ProviderInteractionMode::Plan
                                } else {
                                    goat2_contracts::ProviderInteractionMode::Default
                                },
                            };
                            events.push(LogEvent::RunStarted(RunStarted {
                                run_id: run_id.clone(),
                                input_ids: Vec::new(),
                                generation: self.host.inner.opts.host_generation,
                                engine_ref,
                            }));
                            events.push(LogEvent::RunAccepted(RunAccepted {
                                run_id: run_id.clone(),
                                engine_turn_ref: EngineTurnRef {
                                    driver,
                                    id: turn_id.clone(),
                                },
                                actual_execution: self.actual_execution(&settings, None),
                            }));
                            let recorded = self.append(events).is_some();
                            session.goal_recorded(outcome.goal.clone(), recorded);
                            if recorded {
                                self.forget_settled_turn();
                                self.turn_runs.push_back((turn_id.clone(), run_id.clone()));
                                let wait = self.new_wait(&run_id);
                                self.phase = Phase::Running(ActiveRun {
                                    wait,
                                    run_id,
                                    turn_id,
                                    permit,
                                    runtime_mode: Box::new(card.engine.runtime_mode.clone()),
                                    engine_requests: Vec::new(),
                                    signins: Vec::new(),
                                    usage: None,
                                    steered: Vec::new(),
                                    stopping: false,
                                    no_cascade: false,
                                    cascade_hold: false,
                                    interrupted_by: None,
                                    steers: RunSteers::default(),
                                    digest_capture: Box::default(),
                                });
                            } else {
                                self.host.refuse_start_gate(&self.id, &run_id);
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                            }
                        }
                        (_, run_id, permit) => {
                            if let Some(run_id) = run_id.as_ref() {
                                self.host.refuse_start_gate(&self.id, run_id);
                            }
                            let recorded = if events.is_empty() {
                                true
                            } else {
                                self.append(events).is_some()
                            };
                            session.goal_recorded(outcome.goal.clone(), recorded);
                            if permit.is_some() {
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                            }
                        }
                    }
                    let _ = reply.send(Ok(goat2_contracts::GoalControlResult {
                        goal: outcome.goal,
                        cleared: outcome.cleared,
                    }));
                }
                Err(err) => {
                    if let Some(run_id) = run_id.as_ref() {
                        self.host.refuse_start_gate(&self.id, run_id);
                    }
                    if permit.is_some() {
                        self.phase = Phase::Idle;
                        self.workspace_hold = None;
                    }
                    let reason = match &err {
                        goat2_engine_api::EngineError::Unsupported(_) => Reason::NotAvailable,
                        goat2_engine_api::EngineError::NotAllowed(_) => Reason::NotAllowed,
                        _ => Reason::Internal,
                    };
                    let _ = reply.send(Err(Refusal::new(reason, err.to_string())));
                }
            }
        })
    }

    /// True iff `batch` is non-empty and consists exclusively of non-terminal PR watch progress
    /// wakes (`pr-watch:progress:`). Uses the in-memory set on the hot path and falls back to
    /// durable `LogEvent::InputAccepted` lines so a host restart between input acceptance and
    /// run start preserves `backgroundWake`.
    async fn classify_background_wake_batch(&mut self, batch: &[QueuedInput]) -> bool {
        let result = if batch.is_empty()
            || !batch
                .iter()
                .all(|q| q.source == goat2_contracts::InputSource::System)
        {
            false
        } else if batch
            .iter()
            .all(|q| self.progress_wake_inputs.contains(&q.input_id))
        {
            true
        } else {
            let store = self.host.store().clone();
            let thread = self.id.clone();
            let missing: std::collections::HashSet<InputId> = batch
                .iter()
                .filter(|q| !self.progress_wake_inputs.contains(&q.input_id))
                .map(|q| q.input_id.clone())
                .collect();
            tokio::task::spawn_blocking(move || {
                let Ok(lines) = store.read_after(&thread, 0) else {
                    return false;
                };
                let mut matched = std::collections::HashSet::new();
                for line in lines {
                    if let LogEvent::InputAccepted(accepted) = line.event
                        && missing.contains(&accepted.input_id)
                        && accepted.client_request_id.starts_with("pr-watch:progress:")
                    {
                        matched.insert(accepted.input_id);
                    }
                }
                matched.len() == missing.len()
            })
            .await
            .unwrap_or(false)
        };
        for q in batch {
            self.progress_wake_inputs.remove(&q.input_id);
        }
        result
    }

    /// The engine never got the inputs: record a failed run whose inputs wait behind a resend
    /// request (resend or drop), visible and kept across a restart, so they are not retried in a
    /// loop. Resend is safe: nothing reached the engine.
    /// The bot model policy for the run starting now ([crate::bot::model_policy]): None runs the
    /// thread's own model as it is; Some((selection, None)) runs the thread's own model as the
    /// catalog verified it (its resolved slug); Some((selection, Some(why))) runs this one reply on
    /// a one-reply override or an approved backup, after the Pool brain fence confirmed this
    /// machine answers for the thread. Err is why nothing may be sent, with the model refusal
    /// when it is one.
    #[inline(never)]
    fn turn_model<'a>(&'a self, card: &'a ThreadCard) -> BoxFuture<'a, TurnModelResult> {
        Box::pin(self.turn_model_inner(card))
    }

    async fn turn_model_inner(&self, card: &ThreadCard) -> TurnModelResult {
        use crate::bot::model_policy;
        let batch = self.batch_from(&self.pending());
        if batch.is_empty() || (self.held && self.start_only.is_none()) {
            return Ok(None);
        }
        let model_override = batch[0].model_override.as_ref();
        if !model_policy::enabled(&self.host) {
            return match model_override {
                Some(_) => Err((
                    "The bot model policy is off on this host, so this reply's model override was not sent.".to_owned(),
                    None,
                )),
                None => Ok(None),
            };
        }
        let host = &self.host;
        let own = &card.engine.model_selection;
        let plan = match model_override {
            Some(model_override) => {
                model_policy::plan_override(own, model_override, |s| model_policy::check(host, s))
                    .map(|(selection, why)| Some((selection, Some(why))))
            }
            None => match (card.kind == ThreadKind::Bot)
                .then(|| crate::bot::registry::bot_of_thread(host, &self.id))
                .flatten()
            {
                Some(bot) => model_policy::plan_bot_turn(
                    own,
                    &bot.default_model_selection,
                    &bot.approved_fallbacks,
                    |s| model_policy::check(host, s),
                ),
                None => Ok(None),
            },
        };
        match plan {
            Ok(Some((selection, None))) => Ok(Some((selection, None))),
            Ok(Some(plan)) => {
                // The Pool's quorum fence (pool_brain): a reply on another model is still this
                // thread's reply, sent only while this machine answers for it.
                crate::bot::output_allowed(host, &self.id)
                    .await
                    .map_err(|why| (why, None))?;
                Ok(Some(plan))
            }
            Ok(None) => Ok(None),
            Err(unavailable) => Err((model_policy::describe(&unavailable), Some(unavailable))),
        }
    }

    /// `run.accepted.actualExecution` with the bot model policy on: what the live session
    /// accepted ([crate::bot::model_policy::actual_execution]).
    fn actual_execution(
        &self,
        settings: &TurnSettings,
        fallback_reason: Option<goat2_contracts::FallbackReason>,
    ) -> Option<Box<goat2_contracts::ActualExecution>> {
        if !crate::bot::model_policy::enabled(&self.host) {
            return None;
        }
        let provider = &self.session.as_ref()?.provider_instance_id;
        let machine = self
            .host
            .inner
            .machine
            .get()
            .and_then(|m| m.as_ref().ok())
            .map(|m| m.node_id.clone());
        Some(Box::new(crate::bot::model_policy::actual_execution(
            &settings.model_selection,
            provider,
            machine,
            fallback_reason,
        )))
    }

    #[inline(never)]
    fn fail_before_send<'a>(&'a mut self, permit: RunPermit, reason: &'a str) -> BoxFuture<'a, ()> {
        self.fail_before_send_with(permit, reason, None)
    }

    /// [Self::fail_before_send] recording the model refusal it failed on (bot model policy).
    #[inline(never)]
    fn fail_before_send_with<'a>(
        &'a mut self,
        permit: RunPermit,
        reason: &'a str,
        unavailable: Option<Box<goat2_contracts::ModelUnavailable>>,
    ) -> BoxFuture<'a, ()> {
        Box::pin(self.fail_before_send_with_inner(permit, reason, unavailable))
    }

    async fn fail_before_send_with_inner(
        &mut self,
        permit: RunPermit,
        reason: &str,
        unavailable: Option<Box<goat2_contracts::ModelUnavailable>>,
    ) {
        let batch = self.batch_from(&self.pending());
        let selected = self.start_only.take().is_some();
        // A missing worktree that could not be restored: the hold and the run say why.
        let restore_failure = self.restore_failure.take();
        // Nothing left to run (the person cancelled the inputs while the engine was starting):
        // no run is written, as in begin_run. A resend request would have nothing to hold.
        if batch.is_empty() {
            drop(permit);
            self.phase = Phase::Idle;
            return;
        }
        let run_id = RunId::new(new_id("run"));
        let input_ids: Vec<InputId> = batch.iter().map(|q| q.input_id.clone()).collect();
        let is_background_wake = self.classify_background_wake_batch(&batch).await;
        self.host.runtime_update(&self.id, |rt| {
            rt.latest_run_background_wake = is_background_wake;
        });
        // Held behind a resend request the person answers: no guard line for them.
        crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
        // Clear any live running items so no pending handoff card ever dangles, while preserving
        // `fold.pending_handoff` so Resend (or a follow-up switch) still delivers the conversation
        // context on a fresh session (GOAT 1 ProviderHandoffPending.ts:17-27).
        self.host.running_items_clear(&self.id);
        let reason = match &restore_failure {
            Some(why) => format!("{reason}; the missing worktree could not be restored: {why}"),
            None => reason.to_owned(),
        };
        let written = self.append(vec![
            LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids,
                generation: self.host.inner.opts.host_generation,
                engine_ref: None,
            }),
            match &unavailable {
                // The bot model policy refused the model: say so, not that the engine failed.
                Some(_) => model_refused_hold(&run_id),
                None => start_failed_hold(
                    &run_id,
                    restore_failure.map(|why| {
                        goat2_contracts::text::clamp_chars(
                            &format!("GOAT could not restore the missing worktree: {why}"),
                            goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS,
                        )
                    }),
                ),
            },
            LogEvent::RunFinished(RunFinished {
                stopped_by: None,
                token_usage: None,
                run_id: run_id.clone(),
                outcome: RunOutcome::Failed,
                reason: Some(reason.clone()),
                model_unavailable: unavailable,
            }),
        ]);
        if selected
            && written.is_some()
            && let Some(reply) = self.start_reply.take()
        {
            let _ = reply.send(Ok(Some(run_id.clone())));
        }
        drop(permit);
        self.phase = Phase::Idle;
        self.host.runtime_update(&self.id, |rt| {
            rt.report = None;
            rt.notified.clear();
            rt.last_answer.clear();
        });
        self.settle_after_run_ended(&run_id, &RunOutcome::Failed, &RunSteers::default());
        self.last_run_end = Some((run_id.clone(), RunOutcome::Failed, RunSteers::default()));
        self.after_run(Some(run_id), ChildResultStatus::Failed, Some(&reason))
            .await;
    }

    /// Applies `$skill` turn injection (built-in named skills + host global skills +
    /// workspace/user global skills) and `[GOAT: ...]` sender attribution to each engine input
    /// before dispatch. Persisted `InputAccepted.text` is never mutated.
    ///
    /// Preserves any leading `<side_chat>` prefix produced by `side_chat::engine_inputs` while
    /// scanning `$skill` mentions strictly from the authored `QueuedInput::text` (never from
    /// `<parent_thread>` reference blocks).
    async fn apply_turn_skills_and_sender(
        &self,
        cwd: &str,
        batch: &[QueuedInput],
        inputs: &mut [crate::engine::EngineInput],
    ) {
        if batch.is_empty() || inputs.is_empty() {
            return;
        }
        // Capture the trusted original before skill bodies, sender notes, screen context, or
        // side-chat/fork material can be interpreted as part of the author's message.
        let personal_skills =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
                .personal_skills;
        let snapshot = if let Some(session) = self.session.as_ref().filter(|_| personal_skills) {
            // Discovery failing or stalling (a hung network folder) leaves the input as written,
            // with no native dispatch: the turn never waits on it past the deadline.
            tokio::time::timeout(
                NATIVE_SKILL_DISCOVERY_DEADLINE,
                session.session.native_skill_snapshot(),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
        } else {
            None
        };
        let native_names: Vec<String> = snapshot
            .as_ref()
            .map(|s| s.0.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        for input in inputs.iter_mut() {
            input.native_skills = snapshot.clone();
        }
        let settings = self.host.inner.settings.get();
        let skills = self.host.inner.skills.clone();
        let data_dir = self.host.inner.opts.data_dir.clone();
        let home_dir = self.host.inner.opts.skills_home_dir.clone();
        let cwd_path = (!cwd.is_empty()).then(|| std::path::PathBuf::from(cwd));
        let disabled_global = settings.disabled_global_skills.clone();
        let disabled_builtin = settings.disabled_built_in_skills.clone();
        let active_driver = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|card| {
                self.host
                    .inner
                    .providers
                    .instance(card.engine.provider_instance_id.as_str())
                    .map(|inst| inst.driver)
            })
            .or_else(|| {
                self.session
                    .as_ref()
                    .map(|s| s.driver.driver_kind().to_owned())
            });
        let active_source = active_driver
            .as_deref()
            .and_then(crate::skills::skill_source_for_driver);
        let context_awareness =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
                .context_awareness;
        let trusted_record_slices: Vec<&[goat2_contracts::ComposerContextRecord]> = batch
            .iter()
            .zip(inputs.iter())
            .map(|(q, _)| {
                if context_awareness && is_trusted_context_input(q) {
                    q.context_records.as_slice()
                } else {
                    &[]
                }
            })
            .collect();
        let resolved_remote_threads =
            crate::mcp::remote_dispatch::resolve_remote_thread_contexts_for_batch(
                &self.host,
                &self.id,
                &trusted_record_slices,
            )
            .await;
        let pairs: Vec<_> = batch
            .iter()
            .zip(inputs.iter())
            .zip(resolved_remote_threads)
            .map(|((q, eng), resolved)| (q.clone(), eng.clone(), resolved))
            .collect();
        let transformed = tokio::task::spawn_blocking(move || {
            let effective_cwd =
                crate::skills::effective_workspace_cwd(cwd_path.as_deref(), home_dir.as_deref());
            let discovered_roots = if personal_skills {
                crate::skills::discover_skill_roots_for_driver(
                    &data_dir,
                    cwd_path.as_deref(),
                    home_dir.as_deref(),
                    active_source,
                    true,
                )
            } else {
                Vec::new()
            };
            let ctx = crate::skills::TurnSkillContext {
                disabled_global_skills: &disabled_global,
                disabled_built_in_skills: &disabled_builtin,
                search_roots: &[],
                discovered_roots: &discovered_roots,
                workspace_boundary: effective_cwd,
            };
            pairs
                .into_iter()
                .map(|(q, mut eng, resolved_threads)| {
                    let (range, can_dispatch) = prepare_turn_source(&mut eng, &q.text);
                    let allow = is_trusted_context_input(&q);
                    let eligible: Vec<String> = goat2_engine_api::native_skill_mentions(&q.text)
                        .into_iter()
                        .filter(|(_, name)| {
                            can_dispatch && native_names.iter().any(|native| native == name)
                        })
                        .map(|(_, name)| name.to_owned())
                        .collect();
                    let skill_text = if allow && personal_skills {
                        skills.turn_skill_prefix_excluding(
                            &q.text,
                            &ctx,
                            crate::mcp::listed,
                            &eligible,
                        )
                    } else if allow {
                        skills.turn_builtin_skill_prefix(&q.text, &ctx, crate::mcp::listed)
                    } else {
                        String::new()
                    };
                    let note = super::instructions::with_message_sender_note(
                        &super::instructions::MessageSender::from_queued(&q),
                        "",
                    );
                    let mut added = String::new();
                    if !note.is_empty() {
                        added.push_str(&note);
                        added.push_str("\n\n");
                    }
                    if !skill_text.is_empty() {
                        added.push_str(&skill_text);
                        added.push_str("\n\n");
                    }
                    let insertion = range.as_ref().map_or(0, |range| range.start);
                    eng.text.insert_str(insertion, &added);
                    if let Some(authored) = &mut eng.authored_range {
                        authored.start += added.len();
                        authored.end += added.len();
                    }
                    eng.source_range =
                        range.map(|range| range.start + added.len()..range.end + added.len());
                    if allow
                        && context_awareness
                        && !q.context_records.is_empty()
                        && let Some(block) =
                            crate::screen::format_context_records_for_prompt_with_threads(
                                &q.context_records,
                                &resolved_threads,
                            )
                    {
                        if !eng.text.is_empty() {
                            eng.text.push_str("\n\n");
                        }
                        eng.text.push_str(&block);
                    }
                    eng
                })
                .collect::<Vec<_>>()
        })
        .await;
        if let Ok(texts) = transformed {
            for (eng, updated) in inputs.iter_mut().zip(texts) {
                *eng = updated;
            }
        }
    }

    #[inline(never)]
    fn begin_run(
        &mut self,
        permit: RunPermit,
        engine_ref: Option<goat2_contracts::EngineRef>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(self.begin_run_inner(permit, engine_ref))
    }

    async fn begin_run_inner(
        &mut self,
        permit: RunPermit,
        engine_ref: Option<goat2_contracts::EngineRef>,
    ) {
        if self.host.new_run_pressure_held() {
            self.requeue_overflow(permit);
            return;
        }
        // The engine started: an earlier restore failure no longer explains anything.
        self.restore_failure = None;
        let Some(card) = self.host.inner.store.card(&self.id) else {
            self.phase = Phase::Idle;
            return;
        };
        if let Some(reason) = unsupported_plan_reason_now(&self.host, &card) {
            self.fail_before_send(permit, &reason).await;
            return;
        }
        // Again here: a start that passed the fence before the bot's tools narrowed must not run
        // once its engine is ready (review R1 P1; GOAT 1 checks again before each send,
        // channelSessionProfileFence.ts:115-137).
        if let Some(reason) = crate::bot::tools::refusal(&self.host, &card) {
            self.fail_before_send(permit, &reason).await;
            return;
        }
        // Bot model policy: this reply's model (the thread's, a one-reply override or an approved
        // backup), checked right before the send; nothing is sent when it cannot run.
        let turn_model_result = self.turn_model(&card).await;
        if self.host.new_run_pressure_held() {
            self.requeue_overflow(permit);
            return;
        }
        let turn_model = match turn_model_result {
            Ok(plan) => plan,
            Err((reason, unavailable)) => {
                self.fail_before_send_with(permit, &reason, unavailable)
                    .await;
                return;
            }
        };
        let mut batch = self.batch_from(&self.pending());
        // A queued start's pick is consumed by this start, whatever happens to it.
        let selected = self.start_only.is_some();
        // A continuation never shares a batch: start_continuation takes it alone, and inside a
        // larger batch it would go out with start_turn as a prompt. First: it runs alone;
        // later: the batch stops before it.
        if let Some(at) = batch
            .iter()
            .position(|q| self.continuations.iter().any(|(id, _)| *id == q.input_id))
        {
            batch.truncate(at.max(1));
        }
        if batch.is_empty() || (self.held && !selected) {
            self.start_only.take();
            self.phase = Phase::Idle;
            return;
        }
        // A continuation the engine offered runs alone, through start_continuation; it is
        // consumed by this start whatever the engine answers.
        let continuation = match batch.as_slice() {
            [only] => self
                .continuations
                .iter()
                .find(|(id, _)| *id == only.input_id)
                .map(|(_, key)| key.clone()),
            _ => None,
        };
        // Never write `run.started` or start an engine while a `revert_checkpoint` restore is
        // mutating this folder (R2 P1-1): wait with no timeout budget until the restore finishes.
        let checkpoint_cwd = crate::worktree::wiring::resolve_thread_cwd(&card).await;
        if let Ok(cwd) = &checkpoint_cwd {
            self.host.inner.checkpoints.wait_while_restoring(cwd).await;
        }
        let run_id = RunId::new(new_id("run"));
        let input_ids: Vec<InputId> = batch.iter().map(|q| q.input_id.clone()).collect();
        let is_background_wake = self.classify_background_wake_batch(&batch).await;
        if self.host.new_run_pressure_held() {
            self.requeue_overflow(permit);
            return;
        }
        self.start_only.take();
        if self.settle_after.as_ref().is_some_and(|s| s.run_done) {
            let continuations: Vec<InputId> =
                self.continuations.iter().map(|(i, _)| i.clone()).collect();
            if !batch
                .iter()
                .all(|q| crate::thread_actions::rules::is_automatic(q, &continuations))
            {
                self.settle_after = None;
            }
        }
        if continuation.is_some() {
            self.continuations
                .retain(|(id, _)| *id != batch[0].input_id);
        }
        self.host.runtime_update(&self.id, |rt| {
            rt.latest_run_background_wake = is_background_wake;
        });
        // The run before this one by the durable log, read before this run's run.started: only its
        // own checkpoint may be this run's start (lane P3-D, final review r5).
        let previous_run = match self.host.inner.store.latest_run_started(&self.id) {
            Ok(Some(previous)) => crate::checkpoint::PreviousRun::Run(previous),
            Ok(None) => crate::checkpoint::PreviousRun::None,
            Err(err) => {
                tracing::warn!(thread = %self.id, %err, "could not read the previous run for its checkpoint");
                crate::checkpoint::PreviousRun::Unreadable
            }
        };
        // Send boundary: on disk before anything reaches the engine.
        // A failed write fences the thread (inside the fence like every actor write).
        if self
            .write_durable(vec![LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids: input_ids.clone(),
                generation: self.host.inner.opts.host_generation,
                engine_ref,
            })])
            .is_err()
        {
            self.phase = Phase::Idle;
            return;
        }
        if selected && let Some(reply) = self.start_reply.take() {
            let _ = reply.send(Ok(Some(run_id.clone())));
        }
        let Some((session, driver)) = self
            .session
            .as_ref()
            .map(|s| (s.session.clone(), s.driver.clone()))
        else {
            self.phase = Phase::Idle;
            return;
        };
        // The folder before the run, when its checkpoint is missing (lane P3-D, v1
        // RunExecutionBaseline.ts): bounded by v1's 5 s budget, never fails the run.
        match &checkpoint_cwd {
            Ok(cwd) => {
                self.host
                    .inner
                    .checkpoints
                    .before_run_with(&self.id, cwd, &run_id, previous_run)
                    .await;
            }
            Err(err) => {
                tracing::warn!(
                    thread = %self.id,
                    %err,
                    "skipping pre-run checkpoint because thread worktree is missing or unreadable"
                );
            }
        }
        let (turn_selection, fallback_reason) = match turn_model {
            Some((selection, reason)) => (selection, reason),
            None => (card.engine.model_selection.clone(), None),
        };
        let settings = TurnSettings {
            run_id: Some(run_id.clone()),
            model_selection: turn_selection,
            runtime_mode: card.engine.runtime_mode.clone(),
            interaction_mode: if self.host.is_thread_in_plan_mode(&self.id) {
                goat2_contracts::ProviderInteractionMode::Plan
            } else {
                goat2_contracts::ProviderInteractionMode::Default
            },
        };
        // Native compaction has no prompt payload. Keep a pending bot/worker brief for
        // the next regular turn instead of turning the command into ordinary model text.
        let native_compact = is_native_compaction(&driver, &batch, continuation.is_some());
        // A completed run proves the engine accepted this fork's context before this start.
        // Other outcomes may be declines, so retain the log check for those cases.
        let portable = if !self.portable_delivered
            && card.latest_run_outcome == Some(goat2_contracts::LatestRunOutcome::Completed)
        {
            self.portable_delivered = true;
            Ok(None)
        } else if !self.portable_delivered {
            if let Some(lineage) = card.forked_from.clone() {
                let store = self.host.inner.store.clone();
                let target = self.id.clone();
                match tokio::task::spawn_blocking(move || {
                    portable_fork_input(store.as_ref(), &target, &lineage)
                })
                .await
                {
                    Ok(result) => result,
                    Err(err) => Err(format!("cannot load fork history: {err}")),
                }
            } else {
                self.portable_delivered = true;
                Ok(None)
            }
        } else {
            Ok(None)
        };
        if matches!(portable, Ok(None)) {
            self.portable_delivered = true;
        }
        let host = &self.host;
        let mut inputs = engine_inputs(
            &host.inner.store,
            card.side_chat_of.as_ref(),
            &batch,
            |parent| live_answers(host, parent),
        )
        .await;
        classify_engine_inputs(&driver, &batch, &mut inputs);
        let cwd = crate::worktree::wiring::engine_in_workspace(&card).cwd;
        self.apply_turn_skills_and_sender(&cwd, &batch, &mut inputs)
            .await;
        if let Ok(Some(input)) = &portable {
            inputs.insert(0, input.clone());
        }
        // Capture the raw user query before any handoff/brief wrapping so bot BM25 note recall
        // always matches the person's actual message rather than wrapped context.
        let raw_user_query = batch.first().map(|q| q.text.clone());
        // G16 H2: deliver a pending provider-switch context handoff on the first run on the new
        // provider instance (v1 ContextHandoffDelivery / ProviderTurnDeliverySession). Deferred on
        // bare `/compact` so the slash command reaches the engine unchanged and the handoff waits
        // for the next regular turn.
        let context_awareness =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
                .context_awareness;
        let pending_handoff = if continuation.is_none()
            && portable.is_ok()
            && !native_compact
            && !super::handoff::is_deferred_slash_command(&batch)
        {
            self.host
                .inner
                .store
                .fold(&self.id)
                .and_then(|fold| fold.pending_handoff)
        } else {
            None
        };
        let consolidate_bot_handoff =
            card.kind == ThreadKind::Bot && self.brief_due.is_some() && pending_handoff.is_some();
        let mut bot_handoff_ctx: Option<crate::bot::brief::HandoffContext> = None;
        let mut fallback_handoff_prompt: Option<String> = None;
        let handoff_completed = if let Some(pending) = pending_handoff {
            let now = crate::util::now_rfc3339();
            self.host.item_started(
                &self.id,
                Box::new(super::handoff::pending_handoff_item(
                    &self.id, &run_id, &card, &pending, &now,
                )),
            );
            let store = self.host.inner.store.clone();
            let thread_id = self.id.clone();
            let card_for_handoff = card.clone();
            let pending_for_handoff = pending.clone();
            let run_for_handoff = run_id.clone();
            let inputs_for_handoff = input_ids.clone();
            let values = self.host.inner.approval_values.clone();
            let prepared = match tokio::task::spawn_blocking(move || {
                super::handoff::prepare_provider_handoff(
                    store.as_ref(),
                    &thread_id,
                    &card_for_handoff,
                    &pending_for_handoff,
                    &run_for_handoff,
                    &inputs_for_handoff,
                    &values,
                )
            })
            .await
            {
                Ok(result) => result,
                Err(err) => Err(format!("cannot prepare provider handoff: {err}")),
            };
            let done_at = crate::util::now_rfc3339();
            match &prepared {
                Ok(ready) => {
                    if consolidate_bot_handoff {
                        // Bot threads consolidate provider handoff inside the single bot session
                        // brief (redacted recent conversation + concise handoff line, 0 raw tool
                        // frames, no double-wrapping with `prepend_handoff_context`). Keep the
                        // prepared prompt as a fallback in case `apply_brief` returns None.
                        let (from_provider, to_provider) = super::commands::provider_names(
                            &self.host,
                            pending.from_provider_instance_id.as_str(),
                            pending.to_provider_instance_id.as_str(),
                        );
                        bot_handoff_ctx = Some(crate::bot::brief::HandoffContext {
                            from_provider,
                            from_model: pending.from_model_selection.model.clone(),
                            to_provider,
                            to_model: card.engine.model_selection.model.clone(),
                            covered_runs: ready.covered_run_ordinals,
                        });
                        fallback_handoff_prompt = ready.prompt_context.clone();
                    } else if context_awareness && let Some(prompt_context) = &ready.prompt_context
                    {
                        super::handoff::prepend_handoff_context(prompt_context, &mut inputs);
                    }
                    Some(super::handoff::completed_handoff_item(
                        &self.id,
                        &run_id,
                        &card,
                        &pending,
                        Ok(ready),
                        &self.host.inner.approval_values,
                        &done_at,
                    ))
                }
                Err(reason) => {
                    // TurnItemBody::Handoff contract: when handoff preparation fails, record a
                    // failed handoff item on the accepted run and let the run go on without it;
                    // the provider move itself is never undone.
                    tracing::warn!(
                        thread = %self.id,
                        run = %run_id,
                        handoff = %pending.context_handoff_id,
                        reason,
                        "provider handoff preparation failed; continuing run without handoff context"
                    );
                    Some(super::handoff::completed_handoff_item(
                        &self.id,
                        &run_id,
                        &card,
                        &pending,
                        Err(reason),
                        &self.host.inner.approval_values,
                        &done_at,
                    ))
                }
            }
        } else {
            None
        };
        // P0-01.8: the memory policy this turn's memory (the bot brief's notes, the recalled
        // block) is gathered under; checked again right before the send.
        let turn_memory_generation = self.host.inner.memory.policy_generation_for(&self.id);
        let turn_memory_ceiling = self.host.inner.memory.thread_ceiling(&self.id);
        let personal_memory_allowed =
            crate::bot::capabilities::personal_memory_access(&self.host, &self.id);
        let mut brief = (!native_compact)
            .then(|| self.brief_due.take())
            .flatten()
            .and_then(|engine_ref| {
                if personal_memory_allowed {
                    crate::bot::apply_brief(
                        &self.host,
                        &card,
                        &engine_ref,
                        &mut inputs,
                        raw_user_query.as_deref(),
                        bot_handoff_ctx.as_ref(),
                    )
                } else {
                    crate::bot::apply_restricted_brief(&self.host, &card, &engine_ref, &mut inputs)
                }
                .map(|b| (engine_ref, b))
            });
        if !crate::bot::capabilities::personal_memory_access(&self.host, &self.id)
            && let Some((_, pending)) = brief.as_mut()
            && let Some(first) = inputs.first_mut()
        {
            pending.withhold_notes_in(first);
        }
        if brief.is_none()
            && context_awareness
            && let Some(prompt_context) = &fallback_handoff_prompt
        {
            super::handoff::prepend_handoff_context(prompt_context, &mut inputs);
        }
        // Dynamic mid-thread capability delta injection: if capabilities (e.g. Computer Use,
        // browser relay, code-mode) expanded since the session started or the last accepted turn,
        // materialize any missing built-in SKILL.md files and prepend a compact
        // `<goat_capability_update>` block to `inputs[0].text` (never mutating persisted
        // `InputAccepted.text`). Only committed to `session.injected_caps` on `Accepted`.
        let mut pending_caps_update: Option<crate::skills::builtin::SessionCapabilityMask> = None;
        if continuation.is_none()
            && portable.is_ok()
            && !native_compact
            && !super::handoff::is_deferred_slash_command(&batch)
            && !inputs.is_empty()
            && let Some(sess) = self.session.as_ref()
        {
            let prev_caps = sess.injected_caps;
            let live_settings = self.host.inner.settings.get();
            let current_caps = compute_live_capability_mask(
                &self.host,
                sess.has_goat_tools,
                sess.screen_capable,
                &sess.provider_instance_id,
                sess.driver.driver_kind(),
                &live_settings,
            );
            if current_caps != prev_caps {
                if current_caps.has_expansion_from(prev_caps) {
                    let data_dir = self.host.inner.opts.data_dir.clone();
                    let delta = tokio::task::spawn_blocking(move || {
                        crate::skills::builtin::materialize_capability_delta(
                            &data_dir,
                            prev_caps,
                            current_caps,
                            crate::mcp::listed,
                        )
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(delta_block) = delta {
                        if inputs[0].text.is_empty() {
                            inputs[0].text = delta_block;
                        } else {
                            inputs[0].prepend_context(&format!("{delta_block}\n\n"));
                        }
                        pending_caps_update = Some(current_caps);
                    }
                } else {
                    pending_caps_update = Some(current_caps);
                }
            }
        }
        // Bound before the engine can call goat_send_to_user for this run (the start window).
        // A bot's quick message (fast tier) carries the one-reply hint in its engine text.
        if continuation.is_none() && !native_compact {
            crate::bot::frame_turn(
                &self.host,
                &card,
                &run_id,
                &batch,
                &mut inputs,
                brief.is_some(),
            );
        }
        crate::bot::inputs_bound(&self.host, &run_id, &input_ids);
        let mut binding_hints = crate::screen::ScreenBindingHints::default();
        for q in &batch {
            if crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
                .context_awareness
                && is_trusted_context_input(q)
                && !q.context_records.is_empty()
            {
                binding_hints.merge(crate::screen::ScreenBindingHints::from_context_records(
                    &q.context_records,
                ));
            }
        }
        let (pgen, slot) = (self.pgen, permit.slot());
        // The TurnStarted promise covers start_turn only; a continuation start publishes early.
        if continuation.is_none() && session.reports_turn_started() {
            // The engine names the turn GOAT started (EngineEvent::TurnStarted, bound by the
            // event-forwarding task): until then the agent's GOAT calls wait, bounded, instead
            // of counting for this run, since during Codex's start guard an older turn GOAT
            // stopped can still call with this engine process's token (E-RACE). Residual: such
            // a call that arrives within turn_started_hold before this turn's TurnStarted is
            // bound to this run.
            self.host
                .open_start_gate(&self.id, &run_id, pgen, slot, binding_hints);
        } else {
            // The engine can call GOAT's MCP as soon as its turn starts, before start_turn
            // answers: publish this run (and the live session) for the MCP checks now, not
            // only when this message is done. A start that is not accepted ends the run through
            // end_unstarted_run (or finish_run for Unknown), which settles any MCP work done in
            // the window. Known gap for engines without TurnStarted: a call from an older turn
            // the driver is still waiting out counts for this run.
            self.host.runtime_update(&self.id, |rt| {
                if rt.active_run.as_ref() != Some(&run_id) {
                    rt.report = None;
                    rt.notified.clear();
                    rt.last_answer.clear();
                }
                rt.busy = true;
                rt.active_run = Some(run_id.clone());
                rt.stopping = false;
                rt.start_hold = None;
                rt.start_hold_pending_run = None;
                rt.pending_start = None;
                rt.run_stop = None;
                rt.screen_turn_id = None;
                rt.screen_binding_hints = binding_hints;
                rt.run_slot = Some(slot);
                rt.session_alive = true;
                rt.process_generation = pgen;
            });
        }
        let (stopped_during_start, start_stop_notify) = self.host.set_start_hold_pending(
            &self.id,
            pgen,
            Some(&run_id),
            Some(Arc::clone(&session)),
        );
        let delivered = |outcome: DeliveryOutcome| {
            input_ids
                .iter()
                .map(|id| {
                    LogEvent::InputDelivered(InputDelivered {
                        input_id: id.clone(),
                        run_id: run_id.clone(),
                        delivered_as: DeliveredAs::Turn,
                        outcome: outcome.clone(),
                    })
                })
                .collect::<Vec<_>>()
        };
        let portable_failed = portable.is_err();
        if portable_failed && let Some(key) = &continuation {
            self.continuations
                .push((batch[0].input_id.clone(), key.clone()));
        }
        // Memory v2 §4.1 + §4.2: perform universal per-turn `<recalled_memories>` append-only
        // input injection (120ms hard deadline) right before `session.start_turn(inputs, &settings)`.
        // Both `Provided` and `Recalled` turn receipts are recorded ONLY after `TurnStartResult::Accepted`
        // so declined or refused turns never leave phantom receipts (F9).
        let mut newly_recalled_keys: Vec<(String, String)> = Vec::new();
        let mut pending_provided_l1: Option<crate::memory::context::FrozenL1Context> = None;
        let mut pending_recall_receipt: Option<(
            crate::memory::recall::TurnRecallRequest,
            crate::memory::recall::TurnRecallOutput,
        )> = None;
        // P0-01.8: what to restore if memory was turned off (or the ceiling changed) before the
        // send: (the input's text before the recalled block, the session's recalled chunks
        // before this turn).
        let mut recall_fence = None;
        if portable.is_ok() && continuation.is_none() {
            let (receipt_l1, prior_recalled_chunks, prior_recall_turns, prev_user_msg) =
                if let Some(live) = self.session.as_ref() {
                    let l1 = if !live.provided_receipt_recorded {
                        live.frozen_l1.clone()
                    } else {
                        None
                    };
                    (
                        l1,
                        live.recalled_chunks.clone(),
                        live.recalled_turns_count,
                        live.last_user_message.clone(),
                    )
                } else {
                    (None, std::collections::HashSet::new(), 0, None)
                };
            pending_provided_l1 = receipt_l1;

            if let Some(current_msg) = raw_user_query.as_deref() {
                let bot_profile = resolve_owning_bot(&self.host, &card);
                let memory_settings = self.host.inner.settings.get();
                let is_slash = native_compact
                    || super::handoff::is_deferred_slash_command(&batch)
                    || crate::memory::recall::is_bare_slash_input(current_msg);
                let brief_included_bot_notes = brief.is_some()
                    && inputs.first().is_some_and(|i| {
                        i.text.contains("## Standing notes\n")
                            && !i.text.contains("## Standing notes\n(none)")
                    });
                let recall_req = crate::memory::recall::TurnRecallRequest {
                    thread_id: self.id.clone(),
                    turn_id: Some(run_id.as_str().to_owned()),
                    memory_enabled: memory_settings.memory_enabled
                        && crate::bot::capabilities::personal_memory_access(&self.host, &self.id),
                    thread_kind: card.kind.clone(),
                    ceiling: self.host.inner.memory.thread_ceiling(&self.id),
                    incognito: false,
                    is_continuation: false,
                    is_bare_slash_command: is_slash,
                    bot_id: bot_profile.as_ref().map(|b| b.bot_id.as_str().to_owned()),
                    exclude_shared_memory:
                        !crate::bot::capabilities::effective_thread_capabilities(
                            &self.host, &self.id,
                        )
                        .personal_memory,
                    current_user_message: current_msg.to_owned(),
                    previous_user_message: prev_user_msg,
                    project_key: card.project_id.as_ref().map(|p| p.as_str().to_owned()),
                    cwd: Some(cwd.clone()),
                    prior_recall_turns,
                    brief_included_bot_notes,
                };
                let prior_chunks = prior_recalled_chunks.clone();
                let mut dedup_set = prior_recalled_chunks;
                let recalled_opt = if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst)
                {
                    None
                } else {
                    let notified = start_stop_notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                        None
                    } else {
                        tokio::select! {
                            biased;
                            () = &mut notified => None,
                            recalled = crate::memory::recall::recall_for_turn(
                                &self.host.inner.memory,
                                &recall_req,
                                &mut dedup_set,
                            ) => recalled,
                        }
                    }
                };
                if let Some(recalled) = recalled_opt
                    && let Some(last_input) = inputs.last_mut()
                {
                    recall_fence = Some((last_input.text.clone(), prior_chunks));
                    if last_input.text.is_empty() {
                        last_input.text = recalled.rendered_block.clone();
                    } else {
                        last_input.text.push_str("\n\n");
                        last_input.text.push_str(&recalled.rendered_block);
                    }
                    newly_recalled_keys = recalled
                        .chunks
                        .iter()
                        .map(|c| c.chunk_key.clone())
                        .collect();
                    pending_recall_receipt = Some((recall_req, recalled));
                    if let Some(live) = self.session.as_mut() {
                        live.recalled_chunks = dedup_set;
                    }
                }
            }
        }
        #[cfg(test)]
        super::commands::pause_test_memory(&format!("recall-pause:{}", self.id)).await;
        // P0-01.8 (v1 #3973): memory turned off, or this thread's ceiling changed, after this
        // turn's memory was gathered (the bot brief's notes; the recalled block, an await of up
        // to 120 ms): the turn goes without it, and nothing of it counts as delivered. Nothing
        // awaits between this check and start_turn below.
        // Still allowed: an engine that supports it passes its real provider write through a gate
        // that checks the same policy again under the memory send fence (the engine half of
        // P0-01.8); for the others this check is the last one.
        let mut memory_gate: Option<Arc<dyn crate::engine::SendGate>> = None;
        // The session's own frozen memory (coordinator decision 2026-12-04): withdrawn since the
        // session started, this turn does not go on it (the run ends unsent, its inputs go back to
        // the queue, and a fresh session without that memory takes them); still allowed, a
        // supporting engine passes it through the gate with the turn.
        let session_policy = self
            .session
            .as_ref()
            .filter(|s| s.frozen_l1.is_some())
            .and_then(|s| s.memory_policy);
        let turn_memory_allowed = memory_send_allowed(
            &self.host,
            &self.id,
            turn_memory_generation,
            turn_memory_ceiling,
        );
        if !turn_memory_allowed {
            if let Some((before, prior_chunks)) = recall_fence.take() {
                if let Some(last_input) = inputs.last_mut() {
                    last_input.text = before;
                }
                newly_recalled_keys.clear();
                pending_recall_receipt = None;
                if let Some(live) = self.session.as_mut() {
                    live.recalled_chunks = prior_chunks;
                }
            }
            if let Some((_, pending)) = brief.as_mut()
                && let Some(first) = inputs.first_mut()
            {
                pending.withhold_notes_in(first);
            }
        }
        #[cfg(test)]
        super::commands::pause_test_memory(&format!("session-check-pause:{}", self.id)).await;
        // After the turn's check: a change that lands between the two is seen here, and one
        // after this by the gate below (whatever the turn check found, the session's own memory
        // is gated on its own policy).
        let session_capability_policy = self.session.as_ref().and_then(|s| s.capability_policy);
        let mut withdraw_session = self.session_memory_withdrawn()
            || !capability_policy_current(&self.host, &self.id, session_capability_policy);
        let mut policies: Vec<MemoryPolicy> = Vec::new();
        if turn_memory_allowed && (recall_fence.is_some() || brief.is_some()) {
            policies.push((turn_memory_generation, turn_memory_ceiling));
        }
        policies.extend(session_policy);
        if session.send_gate_support()
            && (!policies.is_empty() || session_capability_policy.is_some())
            && !withdraw_session
        {
            memory_gate = Some(Arc::new(MemorySendGate {
                host: Arc::downgrade(&self.host.inner),
                thread: self.id.clone(),
                policies,
                capability_policy: session_capability_policy,
            }));
        }
        let current = self.host.inner.store.card(&self.id);
        let refusal = if let Some(current) = current.as_ref() {
            unsupported_plan_reason_now(&self.host, current).or_else(|| {
                let current_plan = effective_card_plan(&self.host, current);
                let sent_plan = matches!(
                    settings.interaction_mode,
                    goat2_contracts::ProviderInteractionMode::Plan
                );
                (current_plan != sent_plan
                    || current.engine.provider_instance_id != card.engine.provider_instance_id
                    || current.engine.runtime_mode != settings.runtime_mode)
                    .then(|| {
                        "thread configuration changed before turn start; retry the input".to_owned()
                    })
            })
        } else {
            None
        };
        let result = if let Some(reason) = refusal {
            TurnStartResult::Declined { reason }
        } else if current.is_none() {
            TurnStartResult::Declined {
                reason: "thread disappeared before turn start".to_owned(),
            }
        } else if withdraw_session {
            TurnStartResult::Declined {
                reason: crate::engine::SEND_REFUSED_MEMORY_WITHDRAWN.to_owned(),
            }
        } else {
            match portable {
                Err(reason) => TurnStartResult::Declined { reason },
                // The fork history must reach the engine before it can be marked delivered. Native
                // compaction carries no prompt, so do not send the history and command as model text
                // or record the history as delivered without sending it.
                Ok(Some(_)) if native_compact => TurnStartResult::Declined {
                    reason: "Send a regular message to deliver the fork history before compacting this thread.".into(),
                },
                Ok(_) => {
                    if let Some(hook) = self.host.inner.opts.before_start_dispatch_hook.clone() {
                        hook(&self.id, &run_id).await;
                    }
                    let sent = if memory_gate.is_some() {
                        inputs.clone()
                    } else {
                        Vec::new()
                    };
                    let first = if !self.host.begin_start_dispatch(&self.id, &run_id) {
                        // Stop arrived before engine dispatch was armed: never send the input to
                        // the engine; finish cleanly as Interrupted (Person) with the input held
                        // queued.
                        TurnStartResult::Declined {
                            reason: "stopped".into(),
                        }
                    } else {
                        if let Some(hook) =
                            self.host.inner.opts.after_start_dispatch_arm_hook.clone()
                        {
                            hook(&self.id, &run_id).await;
                        }
                        await_start_with_stop_watch(
                            session.as_ref(),
                            &stopped_during_start,
                            &start_stop_notify,
                            async {
                                match &continuation {
                                    Some(key) => {
                                        session
                                            .start_continuation_gated(
                                                key,
                                                inputs,
                                                &settings,
                                                memory_gate.clone(),
                                            )
                                            .await
                                    }
                                    None => {
                                        session
                                            .start_turn_gated(
                                                inputs,
                                                &settings,
                                                memory_gate.clone(),
                                            )
                                            .await
                                    }
                                }
                            },
                        )
                        .await
                    };
                    match first {
                        // P0-01.8 (v1 #3973): memory was turned off after the check above but
                        // before the engine wrote the turn, and nothing reached the provider. The
                        // session carries frozen memory that is now withdrawn: the turn is not
                        // resent on it (it goes on a fresh session, below).
                        TurnStartResult::Declined { reason }
                            if memory_gate.is_some()
                                && crate::engine::is_send_refused(&reason)
                                && (self.session_memory_withdrawn()
                                    || !capability_policy_current(&self.host, &self.id, session_capability_policy)) =>
                        {
                            withdraw_session = true;
                            TurnStartResult::Declined { reason }
                        }
                        // Only this turn's memory (recall, brief notes) was withdrawn: send the
                        // turn without it, as the check above would have.
                        TurnStartResult::Declined { reason }
                            if memory_gate.is_some() && crate::engine::is_send_refused(&reason) =>
                        {
                            let mut inputs = sent;
                            if let Some((before, prior_chunks)) = recall_fence.take() {
                                if let Some(last_input) = inputs.last_mut() {
                                    last_input.text = before;
                                }
                                newly_recalled_keys.clear();
                                pending_recall_receipt = None;
                                if let Some(live) = self.session.as_mut() {
                                    live.recalled_chunks = prior_chunks;
                                }
                            }
                            if let Some((_, pending)) = brief.as_mut()
                                && let Some(first) = inputs.first_mut()
                            {
                                pending.withhold_notes_in(first);
                            }
                            let resent = if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                                TurnStartResult::Declined {
                                    reason: "stopped".into(),
                                }
                            } else {
                                await_start_with_stop_watch(
                                    session.as_ref(),
                                    &stopped_during_start,
                                    &start_stop_notify,
                                    async {
                                        match &continuation {
                                            Some(key) => {
                                                session
                                                    .start_continuation(key, inputs, &settings)
                                                    .await
                                            }
                                            None => session.start_turn(inputs, &settings).await,
                                        }
                                    },
                                )
                                .await
                            };
                            match resent {
                                // ACP review R1 P3: the resend has no gate of ours, yet an engine
                                // passes a turn that carries the session's own memory through the
                                // gate it was started with (ACP's first prompt with the preamble,
                                // the SDK helper's and Pi's turn starts). Refused there, the
                                // session's memory was withdrawn meanwhile: like the arm above,
                                // the inputs go to a fresh session, never the declined-resend
                                // hold.
                                TurnStartResult::Declined { reason }
                                    if crate::engine::is_send_refused(&reason)
                                        && (self.session_memory_withdrawn()
                                            || !capability_policy_current(&self.host, &self.id, session_capability_policy)) =>
                                {
                                    withdraw_session = true;
                                    TurnStartResult::Declined { reason }
                                }
                                resent => resent,
                            }
                        }
                        first => first,
                    }
                }
            }
        };
        self.host.clear_start_hold_pending(&self.id, Some(&run_id));
        let stopped_by_person = stopped_during_start.load(std::sync::atomic::Ordering::SeqCst);
        // Declined, refused or unknown: the turn never ran for GOAT, so held calls are refused.
        // Accepted alone binds nothing: TurnStarted (or the turn's end) settles the gate.
        if !matches!(result, TurnStartResult::Accepted { .. }) {
            self.host.refuse_start_gate(&self.id, &run_id);
            if let Some(live) = self.session.as_mut() {
                for key in &newly_recalled_keys {
                    live.recalled_chunks.remove(key);
                }
            }
        }
        match result {
            TurnStartResult::Accepted { turn_id } => {
                if let (Some(next_caps), Some(sess)) = (pending_caps_update, self.session.as_mut())
                {
                    sess.injected_caps = next_caps;
                }
                // G15, v1 parity (owner 2026-11-30): the turn is accepted, so this run no longer
                // counts as starting and gives back the critical-pressure slot now; the next
                // waiting run is admitted at once. v1 frees its critical start lane at this same
                // point (EffectOutbox.ts:215-219 with RunExecutionService.ts:1900-1906
                // @916b5ccc1b2, see RunSlot::turn_accepted). The run keeps its run slot.
                permit.turn_accepted();
                let mut events = vec![LogEvent::RunAccepted(RunAccepted {
                    run_id: run_id.clone(),
                    engine_turn_ref: EngineTurnRef {
                        driver,
                        id: turn_id.clone(),
                    },
                    actual_execution: self.actual_execution(&settings, fallback_reason.clone()),
                })];
                events.extend(delivered(DeliveryOutcome::Accepted));
                if let Some(handoff_item) = handoff_completed {
                    events.push(LogEvent::ItemCompleted(Box::new(handoff_item)));
                }
                if self.append(events).is_some() {
                    self.portable_delivered = true;
                } else {
                    self.host.running_items_clear(&self.id);
                }
                self.forget_settled_turn();
                self.turn_runs.push_back((turn_id.clone(), run_id.clone()));
                if let Some((_, brief)) = brief {
                    crate::bot::brief_taken(&self.host, brief);
                }
                self.host
                    .inner
                    .memory
                    .receipts()
                    .configure_persistence_root(self.host.inner.memory.memory_root());
                self.host
                    .inner
                    .memory
                    .begin_turn_receipt(&self.id, run_id.as_str());
                if let Some(frozen) = &pending_provided_l1 {
                    crate::memory::context::record_frozen_l1_receipt(
                        &self.host.inner.memory,
                        &self.id,
                        Some(run_id.as_str()),
                        frozen,
                    );
                }
                let recalled_this_turn = if let Some((req, recalled)) = &pending_recall_receipt {
                    crate::memory::recall::record_recall_receipt(
                        &self.host.inner.memory,
                        req,
                        recalled,
                    );
                    true
                } else {
                    false
                };
                if self.host.inner.memory.receipts().has_receipts(&self.id) {
                    self.host
                        .inner
                        .memory
                        .receipts()
                        .persist_thread_receipts_async(
                            self.host.inner.memory.memory_root().to_path_buf(),
                            self.id.clone(),
                        );
                }
                if let Some(live) = self.session.as_mut() {
                    if pending_provided_l1.is_some() {
                        live.provided_receipt_recorded = true;
                    }
                    if recalled_this_turn {
                        live.recalled_turns_count = live.recalled_turns_count.saturating_add(1);
                    }
                    if let Some(msg) = &raw_user_query
                        && !msg.trim().is_empty()
                        && !crate::memory::recall::is_bare_slash_input(msg)
                    {
                        live.last_user_message = Some(msg.clone());
                    }
                    crate::memory::context::persist_session_memory_state(
                        self.host.inner.memory.memory_root().to_path_buf(),
                        self.id.clone(),
                        crate::memory::context::PersistedSessionMemoryState {
                            engine_ref: live.engine_ref.clone(),
                            frozen_l1: live.frozen_l1.clone(),
                            provided_receipt_recorded: live.provided_receipt_recorded,
                            recalled_chunks: live.recalled_chunks.iter().cloned().collect(),
                            recalled_turns_count: live.recalled_turns_count,
                            last_user_message: live.last_user_message.clone(),
                        },
                    );
                }
                let mut digest_capture = RunDigestCapture::default();
                for input in &batch {
                    digest_capture.capture_input(input);
                }
                let wait = self.new_wait(&run_id);
                let accepted_run_id = run_id.clone();
                let accepted_turn_id = turn_id.clone();
                self.phase = Phase::Running(ActiveRun {
                    wait,
                    run_id,
                    turn_id,
                    permit,
                    runtime_mode: Box::new(settings.runtime_mode.clone()),
                    engine_requests: Vec::new(),
                    signins: Vec::new(),
                    usage: None,
                    steered: Vec::new(),
                    stopping: stopped_by_person,
                    no_cascade: false,
                    cascade_hold: false,
                    interrupted_by: stopped_by_person.then(|| {
                        Box::new(InterruptedBy {
                            reason: None,
                            stopped_by: Some(goat2_contracts::StoppedBy::Person),
                        })
                    }),
                    steers: RunSteers::default(),
                    digest_capture: Box::new(digest_capture),
                });
                if stopped_by_person {
                    self.set_held(true);
                    self.host.set_run_stop(&self.id, &accepted_run_id, false);
                    self.interrupt_or_fence(&accepted_turn_id).await;
                }
            }
            TurnStartResult::Declined { .. } | TurnStartResult::RefusedUnowned { .. }
                if stopped_by_person =>
            {
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                let run_id_for_report = run_id.clone();
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: Some(goat2_contracts::StoppedBy::Person),
                    token_usage: None,
                    run_id,
                    outcome: RunOutcome::Interrupted,
                    reason: Some("stopped".to_owned()),
                    model_unavailable: None,
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                self.set_held(true);
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Interrupted,
                    Some("stopped"),
                )
                .await;
                self.apply_deferred_bot_switch().await;
            }
            TurnStartResult::RefusedUnowned { reason } => {
                crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                // A start onto a native turn GOAT never owned fails closed: the inputs leave the
                // queue and are never retried (v1 CodexTurnStartGuard.ts:113-172). `end_unstarted_run`
                // clears live running items so no live `Pending` handoff dangles, while `pending_handoff`
                // remains intact so the next turn still receives the conversation context.
                let run_id_for_report = run_id.clone();
                let mut events = delivered(DeliveryOutcome::Refused);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: None,
                    token_usage: None,
                    run_id,
                    outcome: RunOutcome::Failed,
                    reason: Some(reason.clone()),
                    model_unavailable: None,
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Failed,
                    Some(&reason),
                )
                .await;
                self.apply_deferred_bot_switch().await;
                self.maybe_start();
            }
            TurnStartResult::Declined { reason }
                if withdraw_session
                    && continuation.is_none()
                    && crate::engine::is_send_refused(&reason) =>
            {
                // P0-01.8 (coordinator decision 2026-12-04): the session's frozen memory was
                // withdrawn and nothing was sent. The run ends unsent; its inputs go back to the
                // front of the queue (declined in their send window) and run on a fresh session
                // started without that memory, never on this one, with no resend request.
                crate::bot::inputs_unbound(&self.host, &run_id, &input_ids);
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                let run_id_for_report = run_id.clone();
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: None,
                    token_usage: None,
                    run_id,
                    outcome: RunOutcome::Failed,
                    reason: Some(MEMORY_WITHDRAWN_RESTART.to_owned()),
                    model_unavailable: None,
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                drop(permit);
                self.phase = Phase::Idle;
                self.stop_session(MEMORY_WITHDRAWN_RESTART).await;
                self.maybe_start();
            }
            TurnStartResult::Declined { reason } if continuation.is_some() && !portable_failed => {
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                // The engine no longer holds the continuation: dropped, never sent as a fresh
                // prompt, and the queue goes on (nothing to retry).
                let run_id_for_report = run_id.clone();
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: None,
                    token_usage: None,
                    run_id,
                    outcome: RunOutcome::Failed,
                    reason: Some(reason.clone()),
                    model_unavailable: None,
                }));
                events.extend(input_ids.iter().map(|id| {
                    LogEvent::InputChanged(InputChanged {
                        input_id: id.clone(),
                        text: None,
                        mode: None,
                        cancelled: Some(true),
                        position: None,
                        starts_run: None,
                    })
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Failed,
                    Some(&reason),
                )
                .await;
                self.apply_deferred_bot_switch().await;
                self.maybe_start();
            }
            TurnStartResult::Declined { reason } => {
                // Held behind a resend request the person answers: no guard line for them.
                crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                // Declined before anything ran: the inputs wait behind a resend request (resend or
                // drop), so they are not retried in a loop; nothing reached the engine.
                // Written like a start that failed (no input.delivered declined): a declined
                // delivery takes the input off the run, and the store holds only the inputs still
                // on the run when it finishes. The run's reason records the engine's answer.
                // If an agent already acted for this run in the start window (its request counts
                // as reaching the engine for the store), the start-failure request would hold
                // nothing and the inputs would be lost: they are held as maybe delivered instead,
                // behind the same resend:<runId> request.
                let run_id_for_report = run_id.clone();
                let reason_for_report = reason.clone();
                self.end_unstarted_run(&run_id_for_report, |actor| {
                    let fold = actor.host.inner.store.fold(&actor.id).unwrap_or_default();
                    let reached = fold.active_run_id.as_ref() == Some(&run_id)
                        && fold.active_run_reached_engine;
                    let mut events = if reached {
                        actor.unknown_deliveries(&run_id)
                    } else {
                        vec![start_failed_hold(&run_id, None)]
                    };
                    events.push(LogEvent::RunFinished(RunFinished {
                        stopped_by: None,
                        token_usage: None,
                        run_id,
                        outcome: RunOutcome::Failed,
                        reason: Some(reason),
                        model_unavailable: None,
                    }));
                    events
                })
                .await;
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Failed,
                    Some(&reason_for_report),
                )
                .await;
            }
            TurnStartResult::Unknown { reason } => {
                let dropped_continuation = continuation.is_some().then(|| run_id.clone());
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                let wait = self.new_wait(&run_id);
                self.phase = Phase::Running(ActiveRun {
                    wait,
                    run_id,
                    turn_id: String::new(),
                    permit,
                    runtime_mode: Box::new(settings.runtime_mode.clone()),
                    engine_requests: Vec::new(),
                    signins: Vec::new(),
                    usage: None,
                    steered: Vec::new(),
                    stopping: false,
                    no_cascade: false,
                    cascade_hold: false,
                    interrupted_by: None,
                    steers: RunSteers::default(),
                    digest_capture: Box::default(),
                });
                // Keep finish_run's large state out of the reused-session start future: this
                // path is nested inside the actor handler on the worker's stack.
                Box::pin(self.finish_run(RunOutcome::KnownUnknown, Some(reason))).await;
                if stopped_by_person {
                    self.set_held(true);
                }
                // A continuation is never resent: a resend would go out as a fresh prompt (the
                // engine's key is spent). Its resend request is dropped at once.
                if let Some(run_id) = dropped_continuation {
                    self.drop_resend(&run_id, "an engine continuation is never resent");
                    // The resend no longer blocks the queue: apply any deferred bot switch, then
                    // let inputs behind it go on.
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
            }
        }
    }

    // ------------------------------------------------------------------ provider wait

    /// The wait of a run that starts now.
    fn new_wait(&mut self, run_id: &RunId) -> Box<super::provider_wait::ProviderWatch> {
        // A new run clears the last one's wait from the card (an exhausted one stays until here).
        self.publish_wait(None);
        let watch = super::provider_wait::ProviderWatch::new(
            run_id.clone(),
            self.host.inner.opts.provider_wait,
            super::provider_wait::Now::read(),
        );
        if let Some(at) = watch.next_check() {
            self.arm_wait_check(at);
        }
        Box::new(watch)
    }

    /// Serve the run's wait on the thread's card (republished at the same cardSeq, as the fence).
    fn publish_wait(&self, wait: Option<goat2_contracts::ProviderWait>) {
        let mut changed = false;
        self.host.runtime_update(&self.id, |rt| {
            if rt.provider_wait != wait {
                rt.provider_wait = wait.clone();
                changed = true;
            }
        });
        if changed && let Some(card) = self.host.inner.store.card(&self.id) {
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

    /// One timer at a time: a later deadline waits for the armed one, which looks again.
    fn arm_wait_check(&mut self, at: Instant) {
        if self.wait_timer_at.is_some_and(|armed| armed <= at) {
            return;
        }
        self.wait_timer_at = Some(at);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(at.into()).await;
            let _ = tx.send(Msg::ProviderWaitCheck);
        });
    }

    /// The live and final timeline row of a provider retry (v1 makeProviderRetryTurnItem: an
    /// error item carrying the retry, one per episode of the run).
    fn retry_item(
        &self,
        run: &ActiveRun,
        episode: u32,
        failure: goat2_contracts::ProviderFailure,
        retry: goat2_contracts::ProviderRetry,
        since_ms: i64,
        status: TurnItemStatus,
    ) -> TurnItem {
        let now = crate::util::now_rfc3339();
        TurnItem {
            id: ItemId::new(format!("provider-retry:{}:{episode}", run.run_id)),
            thread_id: self.id.clone(),
            run_id: Some(run.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: (!run.turn_id.is_empty()).then(|| run.turn_id.clone()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            completed_at: (status != TurnItemStatus::Running).then(|| now.clone()),
            status,
            title: None,
            started_at: Some(crate::thread_actions::format_ms(since_ms)),
            updated_at: now,
            body: TurnItemBody::Error {
                failure,
                retry: Some(retry),
            },
        }
    }

    /// The engine event as a signal for the running run's wait: a retry, model output (the
    /// provider answers), or other activity. An event of another turn of this thread (a late
    /// item, a native subagent's) is a sign of life too: v1 counts any event on the thread
    /// (ProviderRetryStallWatch.ts:34-53). Events outside a run do nothing.
    fn watch_engine_event(&mut self, event: &EngineEvent) {
        enum Signal<'a> {
            Retry(
                &'a goat2_contracts::ProviderFailure,
                &'a goat2_contracts::ProviderRetry,
            ),
            Output,
            /// The model writes text (assistant, reasoning, plan): output, and the turn waits on
            /// no tool any more.
            Text,
            Activity,
            /// A tool call without an item of its own started (true) or ended.
            ToolWait(&'a ItemId, bool),
        }
        let (turn, signal) = match event {
            EngineEvent::ProviderRetry {
                turn_id,
                failure,
                retry,
            } => (Some(turn_id.as_str()), Signal::Retry(failure, retry)),
            EngineEvent::TextDelta { turn_id, .. } => (Some(turn_id.as_str()), Signal::Text),
            EngineEvent::ContentDelta {
                turn_id,
                stream_kind:
                    goat2_contracts::ContentStreamKind::AssistantText
                    | goat2_contracts::ContentStreamKind::ReasoningText
                    | goat2_contracts::ContentStreamKind::ReasoningSummaryText
                    | goat2_contracts::ContentStreamKind::PlanText,
                ..
            } => (Some(turn_id.as_str()), Signal::Text),
            EngineEvent::ContentDelta { turn_id, .. }
            | EngineEvent::ItemStarted { turn_id, .. }
            | EngineEvent::RequestOpened { turn_id, .. } => {
                (Some(turn_id.as_str()), Signal::Output)
            }
            // A completed item can be a late tool result of the turn before the retry: a sign of
            // life, never proof the model answers (v1 CodexAdapterV2.ts:1347 recovers only on
            // deltas, plans and item/started).
            EngineEvent::ItemCompleted { turn_id, .. } => {
                (Some(turn_id.as_str()), Signal::Activity)
            }
            EngineEvent::SubagentUpdate { turn_id, .. }
            | EngineEvent::TokenUsage { turn_id, .. } => (turn_id.as_deref(), Signal::Activity),
            EngineEvent::AuthRequired { turn_id, .. } => (turn_id.as_deref(), Signal::Activity),
            EngineEvent::SteerUpdated { turn_id, .. } => (Some(turn_id.as_str()), Signal::Activity),
            EngineEvent::ToolWait {
                turn_id,
                item_id,
                waiting,
            } => (Some(turn_id.as_str()), Signal::ToolWait(item_id, *waiting)),
            // Ends the run, or not the run's.
            EngineEvent::TurnFinished { .. }
            | EngineEvent::TurnStarted { .. }
            | EngineEvent::ProviderUsage { .. }
            | EngineEvent::ProviderCatalog { .. }
            | EngineEvent::SessionRequestOpened { .. }
            | EngineEvent::RequestClosed { .. }
            | EngineEvent::ContinuationRequested { .. }
            | EngineEvent::ContinuationWithdrawn { .. }
            | EngineEvent::NativeCodeModeDetected { .. }
            | EngineEvent::StartHoldChanged { .. }
            // Session-level, never a sign of the run's model output.
            | EngineEvent::GoalUpdated { .. }
            | EngineEvent::Exited { .. } => return,
        };
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        if run.turn_id.is_empty() {
            return;
        }
        // Another turn's event: alive, never a retry, recovery or wait of this run; a wait's end
        // still settles it (a late end named by the turn that started it).
        let signal = match signal {
            Signal::ToolWait(id, false) => Signal::ToolWait(id, false),
            _ if turn.is_some_and(|t| t != run.turn_id) => Signal::Activity,
            other => other,
        };
        let now = super::provider_wait::Now::read();
        // Republished only when something was or is shown (a delta is the common case).
        let was_shown = run.wait.shown();
        let recovered = match signal {
            Signal::Retry(failure, retry) => {
                run.wait.on_retry(now, failure.clone(), retry.clone());
                let episode = run.wait.episode();
                let row = run
                    .wait
                    .retrying()
                    .map(|(f, r, since)| (f.clone(), r.clone(), since));
                if let Phase::Running(run) = &self.phase
                    && let Some((failure, retry, since)) = row
                {
                    let item = self.retry_item(
                        run,
                        episode,
                        failure,
                        retry,
                        since,
                        TurnItemStatus::Running,
                    );
                    self.host.item_started(&self.id, Box::new(item));
                }
                None
            }
            Signal::Output => run.wait.on_output(now),
            Signal::Text => run.wait.on_model_text(now),
            Signal::ToolWait(item_id, waiting) => {
                run.wait.tool_wait(now, item_id.as_str(), waiting)
            }
            Signal::Activity => {
                run.wait.on_activity(now);
                None
            }
        };
        if let Some(end) = recovered
            && let Phase::Running(run) = &self.phase
        {
            // v1 "Provider recovered (N retries)": the row is kept, completed.
            let item = self.retry_item(
                run,
                end.episode,
                end.failure,
                end.retry,
                end.since_ms,
                TurnItemStatus::Completed,
            );
            let run_id = run.run_id.clone();
            self.append(vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id,
                item,
                engine_locator: None,
                blob: None,
            }))]);
        }
        if let Phase::Running(run) = &self.phase
            && (was_shown || run.wait.shown())
        {
            let view = run.wait.view();
            self.publish_wait(view);
        }
        if let Phase::Running(run) = &self.phase
            && let Some(at) = run.wait.next_check()
        {
            self.arm_wait_check(at);
        }
    }

    /// Thread activity outside the engine (an input reached the thread) while a run waits on its
    /// model: a sign of life of the thread, as an engine event of another turn.
    fn note_run_activity(&mut self) {
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        if run.turn_id.is_empty() {
            return;
        }
        let was_shown = run.wait.shown();
        run.wait.on_activity(super::provider_wait::Now::read());
        if was_shown {
            let view = run.wait.view();
            self.publish_wait(view);
        }
        if let Phase::Running(run) = &self.phase
            && let Some(at) = run.wait.next_check()
        {
            self.arm_wait_check(at);
        }
    }

    /// The armed timer fired: look at the run's wait, show silence, or give up on the retry.
    #[inline(never)]
    fn on_wait_check(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.on_wait_check_inner())
    }

    async fn on_wait_check_inner(&mut self) {
        self.wait_timer_at = None;
        // Something the run waits on besides the model: a tool, an approval or question, a
        // sign-in, a native subagent.
        let pending = self.host.has_running_items(&self.id)
            || self.live_subagents.values().any(|s| s.ended.is_none());
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        if run.turn_id.is_empty() || run.stopping {
            // A start in flight or a stop on its way: look again later.
            if let Some(at) = run.wait.next_check() {
                let at = at.max(Instant::now() + std::time::Duration::from_secs(1));
                self.arm_wait_check(at);
            }
            return;
        }
        let pending = pending || !run.engine_requests.is_empty() || !run.signins.is_empty();
        let now = super::provider_wait::Now::read();
        match run.wait.check(now, pending) {
            super::provider_wait::Check::Unchanged => {}
            super::provider_wait::Check::Changed => {
                let view = run.wait.view();
                self.publish_wait(view);
            }
            super::provider_wait::Check::GiveUp(_) => {
                self.give_up_on_retry().await;
                return;
            }
        }
        if let Phase::Running(run) = &self.phase
            && let Some(at) = run.wait.next_check()
        {
            self.arm_wait_check(at);
        }
    }

    /// The retry budget ran out (GOAT 1 failStalledProviderRetry, CodexAdapterV2.ts:6206): the
    /// card shows the cause and the turn is stopped. How the turn then ends decides the run
    /// ([Self::finish_run_inner]): the interrupt fails it with the cause and keeps the wait on the
    /// card (Retry, Change model); a turn that completed after all (its answer was already on the
    /// way) completes the run, records the retry as recovered and clears the card.
    async fn give_up_on_retry(&mut self) {
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        run.stopping = true;
        let turn = run.turn_id.clone();
        let view = run.wait.view();
        tracing::warn!(thread = %self.id, run = %run.run_id, "the provider did not recover: stopping the turn");
        self.publish_wait(view);
        self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        self.interrupt_or_fence(&turn).await;
    }

    // ------------------------------------------------------------------ engine events

    #[inline(never)]
    fn on_engine(&mut self, event: EngineEvent) -> BoxFuture<'_, ()> {
        Box::pin(self.on_engine_inner(event))
    }

    async fn on_engine_inner(&mut self, event: EngineEvent) {
        self.watch_engine_event(&event);
        match event {
            EngineEvent::GoalUpdated { goal } => {
                let recorded = match self.host.inner.store.card(&self.id) {
                    Some(card) if card.goal == goal => true,
                    Some(_) => self
                        .append(vec![LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                            goal: goal.clone(),
                        })])
                        .is_some(),
                    None => false,
                };
                if let Some(session) = &self.session {
                    session.session.goal_recorded(goal, recorded);
                }
            }
            EngineEvent::TextDelta {
                turn_id,
                item_id,
                text,
            } => {
                // Live text only for the running turn; a late item arrives whole.
                if matches!(&self.phase, Phase::Running(run) if run.turn_id == turn_id) {
                    self.host.stream_text(
                        &self.id,
                        &item_id,
                        goat2_contracts::ContentStreamKind::AssistantText,
                        &text,
                    );
                }
            }
            EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            } => {
                if matches!(&self.phase, Phase::Running(run) if run.turn_id == turn_id) {
                    self.host
                        .stream_text(&self.id, &item_id, stream_kind, &text);
                }
            }
            EngineEvent::ItemStarted { turn_id, mut item } => {
                if let Phase::Running(run) = &self.phase
                    && run.turn_id == turn_id
                {
                    item.run_id = Some(run.run_id.clone());
                    item.thread_id = self.id.clone();
                    item.redact_screen_tool();
                    self.host.inner.cell_recovery.hydrate_started_code(
                        &self.id,
                        &run.run_id,
                        &mut item,
                    );
                    redact_approval_item(&self.host, &mut item);
                    if matches!(item.body, TurnItemBody::FileChange { .. }) {
                        redact_tool_output_values(&self.host, &mut item.body);
                        if let TurnItemBody::FileChange {
                            patch, diff_str, ..
                        } = &mut item.body
                        {
                            if let Some(patch) = patch {
                                *patch = goat2_thread_store::scrub_unified_patch_with(
                                    patch,
                                    crate::secrets::redact::redact_text,
                                );
                            }
                            if let Some(diff_str) = diff_str {
                                *diff_str = goat2_thread_store::scrub_unified_patch_with(
                                    diff_str,
                                    crate::secrets::redact::redact_text,
                                );
                            }
                        }
                    }
                    self.host.item_started(&self.id, item);
                }
            }
            EngineEvent::ItemCompleted {
                turn_id,
                item,
                locator,
            } => {
                // A subagent's finished item ends its hold on its turn and on the engine, also
                // when the item itself cannot be filed.
                if let TurnItemBody::Subagent { subagent_id, .. } = &item.body
                    && is_terminal(item.status.clone())
                    && self.live_subagents.remove(subagent_id).is_some()
                    && matches!(self.phase, Phase::Idle)
                    // The others (if any) only wait for their items: the idle check runs again.
                    && self.live_subagents.values().all(|s| s.ended.is_some())
                {
                    self.arm_idle();
                }
                if self.cut_items.contains_key(&item.id) {
                    tracing::debug!(thread = %self.id, item = %item.id, "late item already stored as cut off: dropped");
                    return;
                }
                // The run of the item's turn: the active run, or the earlier run of this session
                // a late item (a background subagent finishing after its turn) belongs to. It is
                // appended after that run's run.finished; the run is not reopened.
                let active = matches!(&self.phase, Phase::Running(run) if run.turn_id == turn_id);
                let run_id = if active {
                    self.active_run_id()
                } else {
                    self.turn_runs
                        .iter()
                        .rev()
                        .find(|(t, _)| *t == turn_id)
                        .map(|(_, r)| r.clone())
                };
                let Some(run_id) = run_id else {
                    tracing::warn!(thread = %self.id, "item for a turn this session did not start: dropped");
                    return;
                };
                // MCP telemetry counts each accepted tool item once (PERF-P0-09).
                if let TurnItemBody::DynamicTool {
                    tool_name: Some(tool_name),
                    ..
                } = &item.body
                {
                    self.host.inner.mcp_telemetry.record_tool_call(
                        self.id.as_str(),
                        self.session.as_ref().map(|s| s.pgen),
                        item.id.as_str(),
                        tool_name,
                    );
                }
                let mut item = *item;
                item.run_id = Some(run_id.clone());
                item.thread_id = self.id.clone();
                item.redact_screen_tool();
                let item_id = item.id.clone();
                // An html.render row whose engine lost the page (Antigravity's summary results)
                // gets it back from the host's own record of this run (html_render/recover.rs).
                self.host
                    .inner
                    .html_renders
                    .recover(&self.id, &run_id, &mut item);
                self.host
                    .inner
                    .cell_recovery
                    .recover_code_run(&self.id, &run_id, &mut item);
                self.host
                    .inner
                    .cell_recovery
                    .recover_screen_run(&self.id, &run_id, &mut item);
                item.redact_screen_tool();
                redact_approval_item(&self.host, &mut item);
                if super::tool_images::output_has_inline_images(&item)
                    && let TurnItemBody::DynamicTool { output, .. } = &mut item.body
                    && let Some(raw_output) = output.take()
                {
                    let assets = self.host.inner.assets.clone();
                    let thread_id = self.id.clone();
                    match tokio::task::spawn_blocking(move || {
                        let mut ingested = raw_output;
                        super::tool_images::ingest_tool_output_value(
                            &assets,
                            &thread_id,
                            &mut ingested,
                        );
                        ingested
                    })
                    .await
                    {
                        Ok(ingested) => *output = Some(ingested),
                        Err(err) => {
                            tracing::warn!(
                                thread = %self.id,
                                item = %item_id,
                                "tool image ingestion failed: {err}"
                            );
                        }
                    }
                }
                if active
                    && let TurnItemBody::AssistantMessage { phase, text, .. } = &item.body
                    && !matches!(phase, Some(AssistantMessagePhase::Commentary))
                {
                    let text = text.clone();
                    self.host
                        .runtime_update(&self.id, |rt| rt.last_answer = text);
                }
                if active
                    && let TurnItemBody::FileChange {
                        file_name, changes, ..
                    } = &item.body
                    && let Phase::Running(active_run) = &mut self.phase
                {
                    const MAX_TOUCHED_PATHS: usize = 64;
                    let mut push_path = |p: &str| {
                        let clean = p.trim();
                        if !clean.is_empty()
                            && active_run.digest_capture.touched_paths.len() < MAX_TOUCHED_PATHS
                            && !active_run
                                .digest_capture
                                .touched_paths
                                .iter()
                                .any(|e| e == clean)
                        {
                            active_run
                                .digest_capture
                                .touched_paths
                                .push(clean.to_owned());
                        }
                    };
                    if let Some(details) = changes {
                        for detail in details {
                            push_path(&detail.path);
                        }
                    }
                    push_path(file_name);
                }
                // The stream leaves the live set before its item.completed is appended: a
                // subscriber never sends its text after that line (core/mod.rs StreamingText).
                self.host.stream_done(&self.id, &item_id);
                self.append(vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                    run_id,
                    item,
                    engine_locator: locator,
                    blob: None,
                }))]);
            }
            EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id,
                kind,
                summary,
                item,
            } => {
                let summary = if kind == RequestKind::Approval {
                    self.host.inner.approval_values.redact(&summary)
                } else {
                    summary
                };
                let mut item = item;
                if kind == RequestKind::Approval
                    && let Some(item) = &mut item
                {
                    redact_approval_item(&self.host, item);
                }
                // An in-turn request belongs to the turn it names. One for a turn that is not
                // running (late, or none runs) is declined so the engine does not wait on a
                // request nobody can see; runless requests come as SessionRequestOpened.
                let Phase::Running(run) = &mut self.phase else {
                    self.decline_engine_request(&key, "no turn is running")
                        .await;
                    return;
                };
                if run.turn_id != turn_id {
                    self.decline_engine_request(
                        &key,
                        "the request names a turn that is not running",
                    )
                    .await;
                    return;
                }
                let request_id = RequestId::new(new_id("req"));
                run.engine_requests.push((key, request_id.clone()));
                let run_id = run.run_id.clone();
                let item_id = item
                    .as_ref()
                    .map(|i| i.id.clone())
                    .or(item_id)
                    .unwrap_or_else(|| goat2_contracts::ItemId::new(new_id("engine-request")));
                let restart_questions = super::restart_recovery_helpers::restart_questions(
                    item.as_ref().map(Box::as_ref),
                );
                // The waiting item (approval_request / user_input_request) goes into the timeline
                // first, so the UI renders the choices; the request points at it.
                let mut events = if kind == RequestKind::Question {
                    self.superseded_message_questions()
                } else {
                    Vec::new()
                };
                if let Some(item) = item {
                    let mut item = *item;
                    item.run_id = Some(run_id.clone());
                    item.thread_id = self.id.clone();
                    events.push(LogEvent::ItemCompleted(Box::new(ItemCompleted {
                        run_id: run_id.clone(),
                        item,
                        engine_locator: None,
                        blob: None,
                    })));
                }
                let opened = RequestOpened {
                    response_mode: None,
                    restart_questions,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: None,
                    request_id,
                    run_id: Some(run_id),
                    item_id: Some(item_id),
                    kind,
                    summary: goat2_contracts::text::clamp_chars(
                        &summary,
                        goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS,
                    ),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: None,
                    expires_at: None,
                    secret: None,
                    handoff: None,
                    code_cell_approval: None,
                };
                events.push(LogEvent::RequestOpened(opened.clone()));
                self.append(events);
                // A worker's question goes to the thread that started it first (O-1).
                if self.parent.is_some() {
                    tokio::spawn(crate::bot::routing::opened(
                        self.host.clone(),
                        self.id.clone(),
                        opened,
                    ));
                }
            }
            EngineEvent::RequestClosed { key } => {
                let mut request = match &mut self.phase {
                    Phase::Running(run) => {
                        let found = run.engine_requests.iter().position(|(k, _)| *k == key);
                        found.map(|i| run.engine_requests.remove(i).1)
                    }
                    _ => None,
                };
                // A runless request of this session the engine closed itself.
                if request.is_none()
                    && let Some(index) = self.session_requests.iter().position(|(k, _)| *k == key)
                {
                    let (_, request_id) = self.session_requests.remove(index);
                    self.settled_session_keys.insert(key.clone());
                    request = Some(request_id);
                }
                // The engine closed a keyed sign-in itself (e.g. an interrupt cancelled the
                // agent's request): close the person's sign-in too, and treat the key as
                // answered so nothing answers it later.
                if request.is_none()
                    && let Some(index) = self.signin_keys.iter().position(|(_, k)| *k == key)
                {
                    let (request_id, _) = self.signin_keys.remove(index);
                    self.undeclined_signin_keys.retain(|k| *k != key);
                    self.settled_signin_keys.insert(key.clone());
                    self.host.forget_signin_link(&request_id);
                    request = Some(request_id);
                } else if request.is_none() && self.undeclined_signin_keys.contains(&key) {
                    // A replaced key whose decline failed: the engine closed it, so no retry.
                    self.undeclined_signin_keys.retain(|k| *k != key);
                    self.settled_signin_keys.insert(key.clone());
                }
                // If this write fails, the request stays listed under its run or session and is
                // closed when that ends; its key is already settled, so nothing answers the
                // engine for it, and a person resolving it first reaches no engine either.
                if let Some(request_id) = request
                    && self.is_open(&request_id)
                {
                    self.append(vec![LogEvent::RequestResolved(RequestResolved {
                        request_id,
                        outcome: RequestOutcome::Cancel,
                        option_id: None,
                        text: Some("closed by the engine".to_owned()),
                        answers: None,
                    })]);
                }
            }
            EngineEvent::TurnFinished { turn_id, outcome } => {
                let matches_turn =
                    matches!(&self.phase, Phase::Running(run) if run.turn_id == turn_id);
                if matches_turn {
                    // A turn that finishes before it ever ran (no TurnStarted) refuses calls
                    // still waiting for it.
                    if let Some(run_id) = self.active_run_id() {
                        self.host.refuse_start_gate(&self.id, &run_id);
                    }
                    let (outcome, reason) = match outcome {
                        TurnOutcome::Done => (RunOutcome::Completed, None),
                        TurnOutcome::Failed { reason } => (RunOutcome::Failed, Some(reason)),
                        TurnOutcome::Interrupted => (RunOutcome::Interrupted, None),
                    };
                    self.finish_run(outcome, reason).await;
                }
            }
            // Bound by the event-forwarding task as soon as it arrives (it can precede the
            // start_turn answer, while this actor still awaits it); see Host::bind_start_gate.
            EngineEvent::TurnStarted { .. } => {}
            // Shown and timed by [Self::watch_engine_event].
            EngineEvent::ProviderRetry { .. } | EngineEvent::ToolWait { .. } => {}
            EngineEvent::TokenUsage { turn_id, usage } => {
                if let Phase::Running(run) = &mut self.phase
                    && turn_id.as_ref().is_none_or(|id| id == &run.turn_id)
                {
                    run.usage = Some(Box::new(usage.clone()));
                    self.host.usage_update(&self.id, usage);
                }
            }
            // Session-level: kept whether or not a run is going (never gated by TurnStarted).
            EngineEvent::ProviderUsage { usage } => {
                let Some((epoch, pgen)) = self.session.as_ref().map(|s| (s.usage_epoch, s.pgen))
                else {
                    return;
                };
                let instance = self
                    .host
                    .inner
                    .store
                    .card(&self.id)
                    .map(|card| card.engine.provider_instance_id);
                self.host.inner.providers.record_usage(
                    &self.host,
                    instance.as_ref(),
                    epoch,
                    crate::providers::UsageProducer::new(self.id.clone(), pgen),
                    usage,
                );
            }
            EngineEvent::ProviderCatalog {
                instance_id,
                session_id,
                config_epoch,
                slash_commands,
                skills,
            } => {
                let Some(session) = self.session.as_ref() else {
                    return;
                };
                if session.provider_instance_id != instance_id.as_str()
                    || session.engine_ref.id != session_id
                {
                    return;
                }
                self.host.inner.providers.record_live_catalog(
                    &self.host,
                    instance_id.as_str(),
                    &session.cwd,
                    config_epoch,
                    crate::providers::UsageProducer::new(self.id.clone(), session.pgen),
                    session_id,
                    slash_commands,
                    skills,
                );
            }
            EngineEvent::AuthRequired {
                key,
                turn_id,
                url,
                message,
            } => self.on_auth_required(turn_id, key, url, message).await,
            EngineEvent::SubagentUpdate {
                turn_id,
                subagent_id,
                status,
                ..
            } => {
                // Progress of an unfinished native subagent: not stored (PRD storage.md: no
                // progress updates in the log). The finished subagent arrives as an item. There
                // is no live wire frame for it yet (docs/structure/30_wire.md). A running one keeps
                // the engine from being idle-stopped.
                tracing::debug!(thread = %self.id, %subagent_id, "subagent progress (not stored)");
                let running = match &self.phase {
                    Phase::Running(run) if !run.turn_id.is_empty() => Some(run.turn_id.clone()),
                    _ => None,
                };
                if is_terminal(status) {
                    // Ended, but its finished item comes separately: keep its origin and the
                    // idle protection until that item is recorded, or until the grace runs out.
                    // A subagent first heard of at its end gets the same hold.
                    let live =
                        self.live_subagents
                            .entry(subagent_id)
                            .or_insert_with(|| LiveSubagent {
                                origin: turn_id.or(running),
                                ended: None,
                            });
                    live.ended.get_or_insert_with(Instant::now);
                    if matches!(self.phase, Phase::Idle)
                        && self.live_subagents.values().all(|s| s.ended.is_some())
                    {
                        self.arm_idle();
                    }
                } else {
                    // The subagent's origin turn: the one an update names; for a first update
                    // without one, the turn running now (drivers report a subagent during the
                    // turn that started it); with no turn running it stays unknown, which
                    // stops all eviction while it lives. A later named turn replaces it.
                    match self.live_subagents.entry(subagent_id) {
                        std::collections::hash_map::Entry::Occupied(mut known) => {
                            let known = known.get_mut();
                            known.ended = None;
                            if turn_id.is_some() {
                                known.origin = turn_id;
                            }
                        }
                        std::collections::hash_map::Entry::Vacant(new) => {
                            new.insert(LiveSubagent {
                                origin: turn_id.or(running),
                                ended: None,
                            });
                        }
                    }
                }
            }
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                status,
            } => match status {
                crate::engine::SteerStatus::Completed => {
                    // The engine read these steers: persist that durably so a later crash/restart
                    // does not treat already-consumed steers as unread, and ignore any later
                    // cancel. Record early completions in `run.steers.read` so a concurrent
                    // `SteerResult::Accepted` appends `input.steer_read` in the same batch.
                    let durable_read = if let Phase::Running(run) = &mut self.phase
                        && run.turn_id == turn_id
                    {
                        let mut seen = std::collections::HashSet::new();
                        let mut read_now = Vec::new();
                        for id in &input_ids {
                            if !seen.insert(id.clone()) {
                                continue;
                            }
                            if !run.steers.read.contains(id) {
                                run.steers.read.push(id.clone());
                            }
                            if let Some(pos) = run.steered.iter().position(|s| s == id) {
                                run.steered.remove(pos);
                                read_now.push(id.clone());
                            }
                        }
                        (!read_now.is_empty()).then(|| (run.run_id.clone(), read_now))
                    } else {
                        None
                    };
                    if let Some((run_id, read_now)) = durable_read {
                        let events: Vec<LogEvent> = read_now
                            .into_iter()
                            .map(|input_id| {
                                LogEvent::InputSteerRead(InputSteerRead {
                                    input_id,
                                    run_id: run_id.clone(),
                                })
                            })
                            .collect();
                        let _ = self.write_durable(events);
                    }
                }
                crate::engine::SteerStatus::Cancelled { reason } => {
                    self.requeue_cancelled_steer(&turn_id, input_ids, &reason);
                }
            },
            // Engine work outside a GOAT-started turn (Muse, Pi, OpenCode background turns).
            EngineEvent::SessionRequestOpened {
                key,
                kind,
                summary,
                item,
                ..
            } => {
                self.on_session_request(key, kind, summary, item).await;
            }
            EngineEvent::ContinuationRequested { key, text } => {
                self.on_continuation(key, text).await;
            }
            EngineEvent::ContinuationWithdrawn { key } => {
                let withdrawn: Vec<InputId> = self
                    .continuations
                    .iter()
                    .filter(|(_, k)| *k == key)
                    .map(|(id, _)| id.clone())
                    .collect();
                self.continuations.retain(|(_, k)| *k != key);
                // Still queued: cancelled. Once its run started this changes nothing.
                self.cancel_queued(&withdrawn);
            }
            EngineEvent::Exited { reason } => {
                self.drop_session();
                if matches!(self.phase, Phase::Running(_)) {
                    self.finish_run(RunOutcome::Failed, Some(format!("engine exited: {reason}")))
                        .await;
                }
            }
            EngineEvent::NativeCodeModeDetected {
                has_native_code_mode,
                source,
            } => {
                self.host.inner.code_mode_probes.record_engine_probe(
                    &self.id,
                    self.pgen,
                    has_native_code_mode,
                    source,
                );
            }
            EngineEvent::StartHoldChanged { .. } => {}
        }
    }

    fn is_open(&self, request_id: &RequestId) -> bool {
        self.host
            .inner
            .store
            .fold(&self.id)
            .is_some_and(|f| f.open_requests.iter().any(|r| &r.request_id == request_id))
    }

    /// Make room in [Actor::turn_runs] before a new turn is recorded: below [TURN_RUNS_KEPT],
    /// dropping the oldest turns without a live subagent. Turns with live subagents stay even
    /// past the cap. While a live subagent's origin is unknown nothing is dropped, since any
    /// turn could be its origin; the record shrinks back once it ends.
    fn forget_settled_turn(&mut self) {
        self.prune_ended_subagents();
        if self.live_subagents.values().any(|s| s.origin.is_none()) {
            return;
        }
        while self.turn_runs.len() >= TURN_RUNS_KEPT {
            let live_subagents = &self.live_subagents;
            let Some(pos) = self.turn_runs.iter().position(|(t, _)| {
                !live_subagents
                    .values()
                    .any(|s| s.origin.as_deref() == Some(t))
            }) else {
                return;
            };
            self.turn_runs.remove(pos);
            let turns = &self.turn_runs;
            self.cut_items
                .retain(|_, turn| turns.iter().any(|(t, _)| t == turn));
        }
    }

    /// Forget subagents that reported their end longer than the grace ago and whose item never
    /// came (a driver that sends none): they no longer hold a turn or the engine.
    fn prune_ended_subagents(&mut self) {
        let grace = self.host.inner.opts.subagent_item_grace;
        let now = Instant::now();
        self.live_subagents
            .retain(|_, s| s.ended.is_none_or(|t| now.duration_since(t) < grace));
    }

    /// An accepted steer the engine later cancelled (owner 2026-11-29, a deliberate difference
    /// from v1, which marks it cancelled): its inputs go back to the queue as followups with the
    /// same input ids, like [SteerResult::Declined]. The log gets a second `input.delivered`
    /// (steer, declined) per input; the fold puts the input back. No new message is written.
    fn requeue_cancelled_steer(&mut self, turn_id: &str, input_ids: Vec<InputId>, reason: &str) {
        // Drivers report a turn's steers before its TurnFinished (engine-api contract); one
        // after it would be refused by the store once the next run started, so it is ignored.
        let Phase::Running(run) = &mut self.phase else {
            tracing::warn!(thread = %self.id, "steer settled after its turn ended: ignored");
            return;
        };
        if run.turn_id != turn_id {
            tracing::warn!(thread = %self.id, "steer settled after its turn ended: ignored");
            return;
        }
        let run_id = run.run_id.clone();
        // Only inputs this turn accepted as steers, each once.
        let mut requeue = Vec::new();
        for id in input_ids {
            match run.steered.iter().position(|s| *s == id) {
                Some(pos) => requeue.push(run.steered.remove(pos)),
                None => {
                    tracing::warn!(thread = %self.id, input = %id, "cancelled steer for an input this turn did not accept as a steer: skipped")
                }
            }
        }
        let events: Vec<LogEvent> = requeue
            .iter()
            .cloned()
            .map(|input_id| {
                LogEvent::InputDelivered(InputDelivered {
                    input_id,
                    run_id: run_id.clone(),
                    delivered_as: DeliveredAs::Steer,
                    outcome: DeliveryOutcome::Declined,
                })
            })
            .collect();
        if events.is_empty() {
            return;
        }
        tracing::info!(thread = %self.id, reason, "steer cancelled by the engine: requeued as followup");
        if self.append(events).is_none() {
            // Not recorded: the inputs stay accepted steers of this run, so a later cancel for
            // them can still requeue them.
            if let Phase::Running(run) = &mut self.phase {
                run.steered.extend(requeue);
            }
            return;
        }
        // Queued again for the next run: their guards go on there.
        crate::bot::inputs_unbound(&self.host, &run_id, &requeue);
        self.sync_runtime();
        self.maybe_start();
    }

    /// The engine needs the person to sign in: a `signin` request, answered by the person. A
    /// sign-in naming a turn belongs to that run and only while it runs; one naming a turn that
    /// is no longer running is dropped (the next turn asks again). One without a turn belongs to
    /// the engine session. Each scope keeps at most one open sign-in; a repeat refreshes its link.
    async fn on_auth_required(
        &mut self,
        turn_id: Option<String>,
        key: Option<String>,
        url: Option<String>,
        message: String,
    ) {
        // Each engine key is answered at most once per session (keys are unique per engine
        // request): a later event naming a settled key is ignored, with no request and no answer.
        if let Some(key) = &key
            && self.settled_signin_keys.contains(key)
        {
            tracing::debug!(thread = %self.id, "sign-in for a key already answered: ignored");
            return;
        }
        // The engine says this provider's credentials do not work (e.g. Codex rejected a saved
        // key): its provider row is checked again now, not at the next manual refresh.
        self.reprobe_provider();
        let run_id = match (&turn_id, &self.phase) {
            (Some(turn), Phase::Running(run)) if run.turn_id == *turn => {
                Some(Some(run.run_id.clone()))
            }
            (Some(_), _) => None,
            (None, _) => Some(None),
        };
        let Some(run_id) = run_id else {
            tracing::debug!(thread = %self.id, "sign-in for a turn that is not running: dropped");
            // The engine still waits for an answer to a keyed request: decline it.
            if let Some(key) = key {
                self.decline_signin_key(&key, "the sign-in named a turn that is not running")
                    .await;
            }
            return;
        };
        // One engine key has at most one sign-in request: a key an open sign-in already holds
        // refreshes that request, so every answer, decline and close stays one-to-one.
        if let Some(key) = &key
            && let Some(existing) = self
                .signin_keys
                .iter()
                .find(|(id, held)| held == key && self.is_open(id))
                .map(|(id, _)| id.clone())
        {
            match url.filter(|u| !u.trim().is_empty()) {
                Some(url) => self.host.set_signin_link(crate::core::SigninLink {
                    thread_id: self.id.clone(),
                    request_id: existing,
                    url,
                    message,
                }),
                None => self.host.forget_signin_link(&existing),
            }
            return;
        }
        let scope: &[RequestId] = match (&run_id, &self.phase) {
            (Some(_), Phase::Running(run)) => &run.signins,
            _ => &self.session_signins,
        };
        let open = scope.iter().find(|id| self.is_open(id)).cloned();
        let request_id = match open {
            Some(request_id) => request_id,
            None => {
                // Close any preserved sign-in from an earlier failed turn when a newer sign-in
                // request replaces it so the thread never accumulates duplicate sign-in prompts.
                let replaced = std::mem::take(&mut self.preserved_signins);
                for old_id in &replaced {
                    if let Some(index) = self.signin_keys.iter().position(|(id, _)| id == old_id) {
                        let (_, old_key) = self.signin_keys.remove(index);
                        if self.is_open(old_id) {
                            self.decline_signin_key(
                                &old_key,
                                "a newer sign-in request replaced it",
                            )
                            .await;
                        }
                    }
                }
                let mut open_events =
                    self.close_signins(&replaced, "a newer sign-in request replaced it");
                let request_id = RequestId::new(new_id("req"));
                open_events.push(LogEvent::RequestOpened(RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: None,
                    request_id: request_id.clone(),
                    run_id: run_id.clone(),
                    item_id: Some(goat2_contracts::ItemId::new(format!("signin:{request_id}"))),
                    kind: RequestKind::Signin,
                    summary: SIGNIN_SUMMARY.to_owned(),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: None,
                    expires_at: None,
                    secret: None,
                    handoff: None,
                    code_cell_approval: None,
                }));
                let recorded = self.append(open_events);
                if recorded.is_none() {
                    // Nobody can see or answer an unrecorded request: decline the engine's
                    // request now instead of holding its key.
                    if let Some(key) = &key {
                        self.decline_signin_key(key, "the sign-in request could not be recorded")
                            .await;
                    }
                    return;
                }
                match (&run_id, &mut self.phase) {
                    (Some(_), Phase::Running(run)) => run.signins.push(request_id.clone()),
                    _ => self.session_signins.push(request_id.clone()),
                }
                request_id
            }
        };
        if let Some(key) = key {
            // A repeat with a new key replaces the earlier engine request: decline that one so it
            // does not wait forever.
            if let Some(index) = self
                .signin_keys
                .iter()
                .position(|(id, _)| id == &request_id)
            {
                let (_, old) = self.signin_keys.remove(index);
                if old != key {
                    self.decline_signin_key(&old, "a newer sign-in request replaced it")
                        .await;
                }
            }
            // A key that is live again is no longer waiting for a retried decline.
            self.undeclined_signin_keys.retain(|k| k != &key);
            self.signin_keys.push((request_id.clone(), key));
        }
        match url.filter(|u| !u.trim().is_empty()) {
            Some(url) => self.host.set_signin_link(crate::core::SigninLink {
                thread_id: self.id.clone(),
                request_id,
                url,
                message,
            }),
            None => self.host.forget_signin_link(&request_id),
        }
    }

    /// Close the still open sign-ins among `ids` with `why`; their links are dropped.
    fn close_signins(&self, ids: &[RequestId], why: &str) -> Vec<LogEvent> {
        let mut events = Vec::new();
        for request_id in ids {
            self.host.forget_signin_link(request_id);
            if self.is_open(request_id) {
                events.push(LogEvent::RequestResolved(RequestResolved {
                    request_id: request_id.clone(),
                    outcome: RequestOutcome::Cancel,
                    option_id: None,
                    text: Some(why.to_owned()),
                    answers: None,
                }));
            }
        }
        events
    }

    /// input.delivered {turn, unknown} for the active run's inputs that are still queued: the
    /// store holds each behind resend:<runId> (maybe delivered, never re-sent by itself).
    fn unknown_deliveries(&self, run_id: &RunId) -> Vec<LogEvent> {
        let fold = self.host.inner.store.fold(&self.id).unwrap_or_default();
        if fold.active_run_id.as_ref() != Some(run_id) {
            return Vec::new();
        }
        fold.active_run_input_ids
            .iter()
            .filter(|id| fold.queued_inputs.iter().any(|q| &q.input_id == *id))
            .map(|id| {
                LogEvent::InputDelivered(InputDelivered {
                    input_id: id.clone(),
                    run_id: run_id.clone(),
                    delivered_as: DeliveredAs::Turn,
                    outcome: DeliveryOutcome::KnownUnknown,
                })
            })
            .collect()
    }

    /// Ends a run whose turn never started (the engine declined or refused the start) the way
    /// [Actor::finish_run] ends a running one. The run was published for MCP before the start
    /// was answered, so an agent may have acted for it: a write in progress commits first under
    /// the fence, later ones see the run ended, and wait-mode children it started stop.
    async fn end_unstarted_run(
        &mut self,
        run_id: &RunId,
        events: impl FnOnce(&Self) -> Vec<LogEvent>,
    ) {
        self.host.runtime_update(&self.id, |rt| {
            if rt.active_run.as_ref() == Some(run_id) {
                rt.stopping = true;
            }
        });
        self.host.inner.screen.cancel(self.id.as_str());
        let fence = self.host.fence_lock(&self.id);
        let fenced = fence.lock_owned().await;
        self.host.inner.screen.cancel(self.id.as_str());
        self.host.finish_cursor_run(run_id.as_str());
        self.host.runtime_update(&self.id, |rt| {
            if rt.active_run.as_ref() == Some(run_id) {
                rt.active_run = None;
                rt.stopping = false;
                rt.run_slot = None;
                rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
            }
            rt.start_hold = None;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            rt.run_stop = None;
            // A late TurnStarted must not republish the ended run.
            if let Some(gate) = rt.start_gate.take_if(|g| g.run_id == *run_id) {
                rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
                gate.state.send_if_modified(super::refuse);
            }
        });
        // Built under the fence: MCP writes for the run in the start window are all in by now.
        let mut combined = Vec::new();
        if let Some(fold) = self.host.inner.store.fold(&self.id) {
            for request in &fold.open_requests {
                if request.run_id.as_ref() == Some(run_id)
                    && (crate::cua::desk::is_desk_request(&request.request_id)
                        || crate::grants::is_grant_request(&request.request_id))
                {
                    combined.push(LogEvent::RequestResolved(RequestResolved {
                        request_id: request.request_id.clone(),
                        outcome: RequestOutcome::Cancel,
                        option_id: None,
                        text: Some("the run ended".to_owned()),
                        answers: None,
                    }));
                }
            }
        }
        combined.extend(events(self));
        self.host.running_items_clear(&self.id);
        self.append(combined);
        drop(fenced);
        self.stop_wait_children(run_id);
        self.host.forget_wait_mode(run_id);
    }

    /// End the active run: `run.finished`, engine requests closed, checkpoint, child report.
    #[inline(never)]
    fn finish_run(&mut self, outcome: RunOutcome, reason: Option<String>) -> BoxFuture<'_, ()> {
        self.finish_run_inner(outcome, reason, true)
    }

    #[inline(never)]
    fn finish_run_inner(
        &mut self,
        outcome: RunOutcome,
        reason: Option<String>,
        start_next: bool,
    ) -> BoxFuture<'_, ()> {
        Box::pin(self.finish_run_body(outcome, reason, start_next))
    }

    async fn finish_run_body(
        &mut self,
        outcome: RunOutcome,
        reason: Option<String>,
        start_next: bool,
    ) {
        if !matches!(self.phase, Phase::Running(_)) {
            return;
        }
        // MCP writes for this run commit under the same fence: one in progress finishes first,
        // later ones see the run ended and write nothing.
        self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        self.host.inner.screen.cancel(self.id.as_str());
        let fence = self.host.fence_lock(&self.id);
        let fenced = fence.lock_owned().await;
        self.host.inner.screen.cancel(self.id.as_str());
        let Phase::Running(run) = std::mem::replace(&mut self.phase, Phase::Idle) else {
            return;
        };
        // The host stopped the turn because the provider did not recover: the run failed.
        let (outcome, reason) = match (run.wait.given_up(), outcome) {
            (Some(failure), RunOutcome::Interrupted) => (RunOutcome::Failed, Some(failure.message)),
            (_, outcome) => (outcome, reason),
        };
        self.host.finish_cursor_run(run.run_id.as_str());
        self.workspace_hold = None;
        // Publish the end alongside the phase change, before any async cleanup.
        self.host.runtime_update(&self.id, |rt| {
            rt.active_run = None;
            rt.stopping = false;
            rt.start_hold = None;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            rt.run_stop = None;
            rt.run_slot = None;
            rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
            if let Some(gate) = rt.start_gate.take() {
                gate.state.send_if_modified(super::refuse);
            }
        });
        let mut events = Vec::new();
        // A start whose answer was lost (its turn was never accepted): the inputs still queued
        // are held as maybe delivered. Without this, an agent's request in the start window
        // (which counts as reaching the engine) would let run.finished take them off the queue
        // with nothing held.
        if outcome == RunOutcome::KnownUnknown && run.turn_id.is_empty() {
            events.extend(self.unknown_deliveries(&run.run_id));
        }
        for (_, request_id) in &run.engine_requests {
            if self.is_open(request_id) {
                events.push(LogEvent::RequestResolved(RequestResolved {
                    request_id: request_id.clone(),
                    outcome: RequestOutcome::Cancel,
                    option_id: None,
                    text: Some("the run ended".to_owned()),
                    answers: None,
                }));
            }
        }
        // Preserve open in-turn sign-in requests when the run failed while the session is still
        // alive (e.g. Codex/Claude/ACP emit AuthRequired right before TurnFinished(Failed)), so
        // the person actually sees and can answer the sign-in request. Successful completion,
        // explicit cancel/interrupt, unknown outcome, or a dead session closes them cleanly.
        let preserve_run_signins = outcome == RunOutcome::Failed && self.session.is_some();
        if preserve_run_signins {
            for request_id in &run.signins {
                if self.is_open(request_id) && !self.preserved_signins.contains(request_id) {
                    self.preserved_signins.push(request_id.clone());
                }
            }
            self.retry_undeclined_signin_keys().await;
        } else {
            let mut to_close = std::mem::take(&mut self.preserved_signins);
            to_close.extend(run.signins.iter().cloned());
            for request_id in &to_close {
                if let Some(index) = self.signin_keys.iter().position(|(id, _)| id == request_id) {
                    let (_, key) = self.signin_keys.remove(index);
                    if self.is_open(request_id) {
                        self.decline_signin_key(&key, "the run ended").await;
                    }
                }
            }
            self.retry_undeclined_signin_keys().await;
            events.extend(self.close_signins(&to_close, "the run ended"));
        }
        let reason = match (&outcome, reason) {
            (RunOutcome::Interrupted, None) => {
                run.interrupted_by.as_ref().and_then(|i| i.reason.clone())
            }
            (_, reason) => reason,
        };
        let reason_for_report = reason.clone();
        // stoppedBy only on an interrupted end (the store refuses it on any other outcome).
        let stopped_by = match outcome {
            RunOutcome::Interrupted => run
                .interrupted_by
                .as_ref()
                .and_then(|i| i.stopped_by.clone()),
            _ => None,
        };
        // Text the run streamed for an item that never completed (Stop, failure, engine exit) is
        // kept in the run as an interrupted item, as v1 keeps the cut-off text in the interrupted
        // turn; otherwise it would vanish on reload (deltas are never stored).
        let now = crate::util::now_rfc3339();
        let cut: Vec<ItemCompleted> = self
            .host
            .unfinished_streams(&self.id)
            .into_iter()
            .filter_map(|stream| cut_off_item(&self.id, &run, stream, &now))
            .collect();
        if !cut.is_empty() && outcome == RunOutcome::Completed {
            // A driver that completes a run without completing every item it streamed: the
            // text is still kept (as interrupted: the item never completed), and the gap shows.
            tracing::warn!(thread = %self.id, run = %run.run_id, items = cut.len(), "a completed run left streamed items without item.completed");
        }
        // Only while the run's turn is still tracked (the rule of [Actor::cut_items]): an engine
        // that exited took its turns with it (drop_session emptied turn_runs before this finish),
        // so none of its late items can come, and its next session may reuse the ids (an ACP
        // agent relaunched on its resumed session numbers its turns from 1 again). A kept entry
        // would drop that later run's own item as "already stored".
        if self.turn_runs.iter().any(|(turn, _)| *turn == run.turn_id) {
            self.cut_items
                .extend(cut.iter().map(|c| (c.item.id.clone(), run.turn_id.clone())));
        }
        // A bot run stopped mid-answer reports the cut answer, not the previous one (the run's
        // report reads last_answer below): the last cut assistant message, as a completed one
        // would have set it.
        if let Some(text) = cut.iter().rev().find_map(|c| match &c.item.body {
            TurnItemBody::AssistantMessage { text, .. } => Some(text.clone()),
            _ => None,
        }) {
            self.host
                .runtime_update(&self.id, |rt| rt.last_answer = text);
        }
        events.extend(
            cut.into_iter()
                .map(|c| LogEvent::ItemCompleted(Box::new(c))),
        );
        // Lane P3-U (cua::desk) and Blocker S6 (RequestKind::Secret): read `fold.open_requests`
        // AFTER all sign-in `.await`s, under `fenced` and right before `self.append(events)`, so
        // no concurrent `HostSecretLedger::record` can interleave and have its `Saved` overwritten.
        if let Some(fold) = self.host.inner.store.fold(&self.id) {
            for request in &fold.open_requests {
                let close_desk = request.run_id.as_ref() == Some(&run.run_id)
                    && (crate::cua::desk::is_desk_request(&request.request_id)
                        || crate::grants::is_grant_request(&request.request_id));
                let close_secret = request.kind == RequestKind::Secret
                    && (request.run_id.is_none() || request.run_id.as_ref() == Some(&run.run_id));
                if close_desk || close_secret {
                    events.push(LogEvent::RequestResolved(RequestResolved {
                        request_id: request.request_id.clone(),
                        outcome: RequestOutcome::Cancel,
                        option_id: None,
                        text: Some("the run ended".to_owned()),
                        answers: None,
                    }));
                }
            }
            // Never mark unconfirmed steers read on TurnFinished without consumption evidence.
            // Any accepted steer that received neither `SteerUpdated(Completed)` nor
            // `SteerUpdated(Cancelled)` before the run ended is held behind one grouped resend
            // request for this run so it is preserved across restarts for the person to resend or
            // drop.
            if !run.steered.is_empty() {
                let mut seen = std::collections::HashSet::new();
                let unconfirmed: Vec<InputId> = run
                    .steered
                    .iter()
                    .filter(|input_id| {
                        seen.insert((*input_id).clone())
                            && fold.steered_inputs.iter().any(|q| &q.input_id == *input_id)
                    })
                    .cloned()
                    .collect();
                if !unconfirmed.is_empty() {
                    let resend_id = crate::store::resend_request_id(&run.run_id);
                    if !fold.open_requests.iter().any(|r| r.request_id == resend_id) {
                        let total = unconfirmed.len() + fold.pending_steers.len();
                        let summary = if total > 1 {
                            format!(
                                "{total} earlier messages may not have been read. Resend unread or drop all?"
                            )
                        } else {
                            "Not sure a message reached the agent. Resend or drop it?".to_owned()
                        };
                        events.push(LogEvent::RequestOpened(RequestOpened {
                            response_mode: None,
                            restart_questions: None,
                            resumed_after_restart: None,
                            computer_use_app: None,
                            opened_at: None,
                            request_id: resend_id,
                            run_id: Some(run.run_id.clone()),
                            item_id: None,
                            kind: RequestKind::Resend,
                            summary,
                            context: None,
                            options: None,
                            recommended: None,
                            item: None,
                            origin: None,
                            expires_at: None,
                            secret: None,
                            handoff: None,
                            code_cell_approval: None,
                        }));
                    }
                    for input_id in unconfirmed {
                        events.push(LogEvent::InputDelivered(InputDelivered {
                            input_id,
                            run_id: run.run_id.clone(),
                            delivered_as: DeliveredAs::Steer,
                            outcome: DeliveryOutcome::KnownUnknown,
                        }));
                    }
                }
            }
        }
        // A retry still shown when the run ends keeps its row, settled as the run ended (v1
        // settles the retry item with the turn's terminal). One the host gave up on is failed with
        // the cause, unless the turn completed after all. The card keeps only a wait the run
        // failed on, until the next run starts.
        let settled_row = match (run.wait.retrying(), run.wait.exhausted_end()) {
            (Some((failure, retry, since)), _) => Some((
                run.wait.episode(),
                failure.clone(),
                retry.clone(),
                since,
                match outcome {
                    RunOutcome::Completed => TurnItemStatus::Completed,
                    RunOutcome::Failed => TurnItemStatus::Failed,
                    _ => TurnItemStatus::Interrupted,
                },
            )),
            (None, Some(end)) if outcome == RunOutcome::Completed => Some((
                end.episode,
                end.failure.clone(),
                end.retry.clone(),
                end.since_ms,
                TurnItemStatus::Completed,
            )),
            (None, Some(end)) => Some((
                end.episode,
                run.wait.given_up().unwrap_or_else(|| end.failure.clone()),
                end.retry.clone(),
                end.since_ms,
                TurnItemStatus::Failed,
            )),
            (None, None) => None,
        };
        if let Some((episode, failure, retry, since, status)) = settled_row {
            let item = self.retry_item(&run, episode, failure, retry, since, status);
            events.push(LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: run.run_id.clone(),
                item,
                engine_locator: None,
                blob: None,
            })));
        }
        let kept_wait = run.wait.view().filter(|w| {
            w.state == goat2_contracts::ProviderWaitState::Exhausted
                && outcome != RunOutcome::Completed
        });
        self.publish_wait(kept_wait);
        events.push(LogEvent::RunFinished(RunFinished {
            stopped_by,
            run_id: run.run_id.clone(),
            outcome: outcome.clone(),
            reason,
            token_usage: run.usage.clone(),
            model_unavailable: None,
        }));
        if outcome == RunOutcome::KnownUnknown {
            events.push(LogEvent::RequestOpened(RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                computer_use_app: None,
                opened_at: None,
                request_id: crate::store::resend_request_id(&run.run_id),
                run_id: Some(run.run_id.clone()),
                item_id: None,
                kind: RequestKind::Resend,
                summary: "Not sure the last message reached the agent. Resend or drop it?"
                    .to_owned(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: None,
                expires_at: None,
                secret: None,
                handoff: None,
                code_cell_approval: None,
            }));
        }
        // The folder as this turn's checkpoint (lane P3-D, v1 CheckpointCaptureService.ts), queued before
        // run.finished is written so a list read never sees the run ended with no capture pending. The
        // capture is queued on its own task; the next run's baseline waits for it within its budget.
        if let Some(card) = self.host.inner.store.card(&self.id) {
            match crate::worktree::wiring::resolve_thread_cwd(&card).await {
                Ok(cwd) => {
                    self.host
                        .inner
                        .checkpoints
                        .after_run(&self.id, &cwd, &run.run_id);
                }
                Err(err) => {
                    tracing::warn!(
                        thread = %self.id,
                        %err,
                        "skipping post-run checkpoint seal because thread worktree is missing or unreadable"
                    );
                }
            }
        }
        // Mark observed check in-flight BEFORE run.finished is appended (same rule as checkpoints
        // above), so a consumer woken by run.finished never sees a premature `pending: false`.
        if outcome == RunOutcome::Completed {
            self.host
                .inner
                .project_scripts
                .mark_in_flight(&self.id, &run.run_id);
        }
        // Every stream of the run leaves the live set before its cut items and run.finished are
        // appended (core/mod.rs StreamingText); the run's phase is already Idle, so no delta of
        // it starts a stream again (on_engine's turn check). Nothing is awaited from here to the
        // append.
        self.host.stream_clear(&self.id);
        let appended = self.append(events);
        self.host.inner.memory.end_turn_receipt(&self.id);
        if self.host.inner.memory.receipts().has_receipts(&self.id) {
            self.host
                .inner
                .memory
                .receipts()
                .persist_thread_receipts_async(
                    self.host.inner.memory.memory_root().to_path_buf(),
                    self.id.clone(),
                );
        }
        if outcome == RunOutcome::Completed {
            if appended.is_some() {
                crate::projects::scripts::on_run_completed(
                    &self.host,
                    self.id.clone(),
                    run.run_id.clone(),
                );
                // Memory v2 §6.1: emit non-blocking structured turn digest (user messages, final
                // answer, touched paths — zero raw tool dumps!) for post-session extraction.
                if let Some(card) = self.host.inner.store.card(&self.id) {
                    let settings = self.host.inner.settings.get();
                    let memory_enabled = settings.memory_enabled
                        && crate::bot::capabilities::personal_memory_access(&self.host, &self.id);
                    let ceiling = self
                        .host
                        .inner
                        .memory
                        .thread_ceiling(&self.id)
                        .resolve(memory_enabled, &card.kind);
                    let bot_profile = resolve_owning_bot(&self.host, &card);
                    let final_answer = self
                        .host
                        .runtime_of(&self.id)
                        .map(|rt| rt.last_answer)
                        .unwrap_or_default();
                    let webhook = self
                        .host
                        .inner
                        .scheduled_tasks
                        .memory_is_webhook_input(&self.id, &run.digest_capture.system_inputs);
                    let digest = crate::memory::TurnDigest {
                        source_kind: run.digest_capture.digest_origin(webhook),
                        thread_id: self.id.as_str().to_owned(),
                        run_id: run.run_id.as_str().to_owned(),
                        project_key: card.project_id.as_ref().map(|p| p.as_str().to_owned()),
                        bot_id: bot_profile.as_ref().map(|b| b.bot_id.as_str().to_owned()),
                        exclude_shared_memory:
                            !crate::bot::capabilities::effective_thread_capabilities(
                                &self.host, &self.id,
                            )
                            .personal_memory,
                        is_incognito: false,
                        access_ceiling: ceiling,
                        user_messages: run.digest_capture.user_messages.clone(),
                        final_assistant_answer: Some(final_answer).filter(|answer| {
                            run.digest_capture.allow_assistant_answer(webhook)
                                && !answer.trim().is_empty()
                        }),
                        explicit_decisions: Vec::new(),
                        touched_paths: run.digest_capture.touched_paths.clone(),
                        observed_at: chrono::Utc::now(),
                    };
                    // Enqueues onto M3's extraction queue with `try_send`: never awaits or blocks
                    // `finish_run`; the extractor applies the incognito/ceiling/zero-signal guards.
                    if memory_enabled {
                        self.host.inner.memory.on_session_run_completed(digest);
                    }
                }
            } else {
                self.host
                    .inner
                    .project_scripts
                    .clear_in_flight(&self.id, &run.run_id);
            }
        }
        let promise_answer = self.host.runtime_of(&self.id).and_then(|rt| {
            (rt.kind == Some(ThreadKind::Bot) && outcome == RunOutcome::Completed)
                .then_some(rt.last_answer)
        });
        if let Some(rt) = self.host.runtime_of(&self.id)
            && let Some(kind) = rt.kind
        {
            crate::bot::run_finished(
                &self.host,
                kind,
                &self.id,
                &run.run_id,
                &outcome,
                &rt.last_answer,
            );
        }
        drop(fenced);
        if let Some(answer) = promise_answer {
            // A Pool quorum check or a busy fence must not hold this actor indefinitely.
            if Box::pin(tokio::time::timeout(
                std::time::Duration::from_secs(5),
                crate::bot::guards::check_promise(&self.host, &self.id, &run.run_id, &answer),
            ))
            .await
            .is_err()
            {
                tracing::warn!(thread = %self.id, "promise guard timed out");
            }
        }
        crate::bot::guards::schedule_finished(&self.host, &run.run_id);
        if run.no_cascade {
            // Interrupted on its own: the waits on its children end with it, the children run on.
            self.host.drop_waiters_of(&run.run_id);
        } else if matches!(
            outcome,
            RunOutcome::Interrupted | RunOutcome::Failed | RunOutcome::KnownUnknown
        ) {
            self.stop_wait_children_with_hold(&run.run_id, run.cascade_hold);
        }
        self.host.forget_wait_mode(&run.run_id);
        let run_id = run.run_id.clone();
        let steers = run.steers.clone();
        drop(run);
        let status = match outcome {
            RunOutcome::Completed => ChildResultStatus::Completed,
            RunOutcome::Failed => ChildResultStatus::Failed,
            RunOutcome::Interrupted => ChildResultStatus::Interrupted,
            RunOutcome::KnownUnknown | RunOutcome::Unknown(_) => ChildResultStatus::KnownUnknown,
        };
        self.settle_after_run_ended(&run_id, &outcome, &steers);
        self.last_run_end = Some((run_id.clone(), outcome.clone(), steers));
        self.after_run(Some(run_id), status, reason_for_report.as_deref())
            .await;
        self.apply_deferred_bot_switch().await;
        if let Some(card) = self.host.inner.store.card(&self.id)
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.cwd != crate::worktree::wiring::engine_in_workspace(&card).cwd)
        {
            self.stop_session("workspace changed").await;
        }
        self.arm_idle();
        if start_next {
            self.maybe_start();
            self.try_settle_after().await;
        }
    }

    /// A run ended while an end-of-turn settle is armed (v1 ThreadSettlementAfterRun.ts
    /// `make` :115-135 for the asked run, `settleAfterRun` :66-73 for its follow-ups).
    fn settle_after_run_ended(&mut self, run_id: &RunId, outcome: &RunOutcome, steers: &RunSteers) {
        let Some(armed) = &mut self.settle_after else {
            return;
        };
        let keep = if Instant::now() > armed.deadline {
            false
        } else if armed.run_id == *run_id {
            // Only a completed run settles, and not when a steer joined it after the request or
            // the engine read an earlier one after it.
            armed.run_done = true;
            *outcome == RunOutcome::Completed
                && steers.accepted <= armed.steers
                && !steers.read.iter().any(|r| armed.unread.contains(r))
        } else {
            // An automatic follow-up that did not complete leaves the thread active.
            !armed.run_done || *outcome == RunOutcome::Completed
        };
        if !keep {
            self.settle_after = None;
        }
    }

    /// Settle now if an armed end-of-turn settle's run is done and nothing but held automatic
    /// wakes is left (v1 ThreadSettlementAfterRun.ts:37-93). Automatic wakes still to run make
    /// it wait for their runs; a queued message of a person or a parent leaves the thread
    /// active.
    async fn try_settle_after(&mut self) {
        if !self.settle_after.as_ref().is_some_and(|s| s.run_done) {
            return;
        }
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        let continuations: Vec<InputId> =
            self.continuations.iter().map(|(i, _)| i.clone()).collect();
        let pending = self.pending();
        if pending
            .iter()
            .any(|q| !crate::thread_actions::rules::is_automatic(q, &continuations))
        {
            self.settle_after = None;
            return;
        }
        if !pending.is_empty() && !self.held {
            return;
        }
        let armed = self.settle_after.take();
        let op = crate::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        };
        if let Err(refusal) = self.organize(op).await {
            // v1 keeps waiting after a refused settle (:86-92 answer false, so the stream waits
            // for the next run update): it is tried again at the next run end.
            tracing::debug!(thread = %self.id, reason = %refusal.message, "end-of-turn settle refused; kept");
            self.settle_after = armed;
        }
    }

    /// After a run of a worker: report to the parent (waiters first, then the parent's log).
    async fn after_run(
        &mut self,
        run_id: Option<RunId>,
        mut status: ChildResultStatus,
        reason: Option<&str>,
    ) {
        let mut last_answer = String::new();
        let mut report = None;
        self.host.runtime_update(&self.id, |rt| {
            report = rt.report.take();
            last_answer = std::mem::take(&mut rt.last_answer);
            rt.notified.clear();
        });
        if let Some(saved) = self.host.inner.store.fold(&self.id).and_then(|f| f.report)
            && run_id.as_ref() == Some(&saved.run_id)
        {
            report = match saved.outcome {
                goat2_contracts::ThreadReportOutcome::Succeeded => {
                    Some((ReportOutcome::Succeeded, saved.summary))
                }
                goat2_contracts::ThreadReportOutcome::Failed => {
                    Some((ReportOutcome::Failed, saved.summary))
                }
                goat2_contracts::ThreadReportOutcome::Blocked => {
                    Some((ReportOutcome::Blocked, saved.summary))
                }
                goat2_contracts::ThreadReportOutcome::Cancelled => {
                    Some((ReportOutcome::Cancelled, saved.summary))
                }
                goat2_contracts::ThreadReportOutcome::Unknown(_) => None,
            };
        }
        let parent = self.parent.clone();
        if parent.is_none() && !self.host.has_live_waiter(&self.id) {
            if let Some(run_id) = run_id.as_ref() {
                self.host
                    .inner
                    .remote_dispatch
                    .record_local_run_wait_delivered(&self.id, run_id, false);
            }
            return;
        }
        let mut summary = last_answer;
        if let Some((outcome, text)) = report {
            summary = match outcome {
                ReportOutcome::Succeeded => text,
                ReportOutcome::Failed => text,
                ReportOutcome::Blocked => format!("blocked: {text}"),
                ReportOutcome::Cancelled => format!("cancelled: {text}"),
            };
            status = match outcome {
                ReportOutcome::Succeeded => ChildResultStatus::Completed,
                ReportOutcome::Failed | ReportOutcome::Blocked => ChildResultStatus::Failed,
                ReportOutcome::Cancelled => ChildResultStatus::Interrupted,
            };
        } else if let Some(reason) = reason.map(str::trim).filter(|r| !r.is_empty()) {
            if summary.is_empty() {
                summary = reason.to_owned();
            } else if matches!(
                status,
                ChildResultStatus::Failed | ChildResultStatus::KnownUnknown
            ) && !summary.contains(reason)
            {
                summary = format!("{summary}\n\n{reason}");
            }
        }
        let store = &self.host.inner.store;
        let cursor = ThreadCursor {
            epoch: store
                .thread_epoch(&self.id)
                .unwrap_or_else(|| goat2_contracts::Epoch::new("")),
            seq: store.last_seq(&self.id).unwrap_or(0),
        };
        let outcome = ChildOutcome {
            child_thread_id: self.id.clone(),
            child_run_id: run_id,
            status,
            summary: clamp_bytes(&summary, CHILD_SUMMARY_MAX_BYTES),
            cursor,
        };
        if let Some(parent) = parent {
            // The parent records the result first, then releases waiters (child_result).
            self.host.send(
                &parent,
                Msg::ChildResult {
                    outcome,
                    delivered_in_wait: false,
                },
            );
        } else {
            // Launched top-level thread (`parent: None`): wake live `thread.wait` callers directly
            // and record whether a waiter received the outcome so the local completion watcher does
            // not emit a duplicate wake input (owner rule 2026-11-28).
            let delivered = self.host.deliver_to_waiters(&outcome);
            if let Some(run_id) = outcome.child_run_id.as_ref() {
                self.host
                    .inner
                    .remote_dispatch
                    .record_local_run_wait_delivered(&self.id, run_id, delivered);
            }
        }
    }

    /// Parent side: record `child.reported` first, then wake with an input (PRD runtime.md).
    #[inline(never)]
    fn child_result(
        &mut self,
        outcome: ChildOutcome,
        delivered_in_wait: bool,
    ) -> BoxFuture<'_, ()> {
        Box::pin(self.child_result_inner(outcome, delivered_in_wait))
    }

    async fn child_result_inner(&mut self, outcome: ChildOutcome, _delivered_in_wait: bool) {
        let child_title = self
            .host
            .inner
            .store
            .card(&outcome.child_thread_id)
            .map(|c| c.title)
            .unwrap_or_default();
        let reported = ChildReported {
            child_thread_id: outcome.child_thread_id.clone(),
            child_run_id: outcome.child_run_id.clone(),
            status: outcome.status.clone(),
            summary: outcome.summary.clone(),
            child_cursor: outcome.cursor.clone(),
        };
        // A wait still blocked on this child gets the result in its tool call, so no extra wake
        // input (owner 2026-11-28). Record first, then release the waiter.
        if self
            .host
            .has_live_child_waiter(&outcome.child_thread_id, &self.id)
        {
            if self
                .append(vec![LogEvent::ChildReported(reported.clone())])
                .is_some()
                && self.host.deliver_to_parent_waiters(&outcome, &self.id)
            {
                return;
            }
            // The waiter went away in between: fall through to a normal wake.
            let _ = self
                .accept_with_ceiling(
                    wake_input(&outcome, &child_title),
                    Vec::new(),
                    false,
                    None,
                    Some((&outcome, &child_title)),
                    None,
                )
                .await;
            return;
        }
        // Other callers can wait on this child without taking its wake from its parent.
        self.host.deliver_to_waiters(&outcome);
        if let Some(expected_run) = self.stopped_wait_children.remove(&outcome.child_thread_id) {
            let matches_stopped_run =
                expected_run.is_none() || expected_run == outcome.child_run_id;
            if matches_stopped_run && outcome.status == ChildResultStatus::Interrupted {
                let _ = self.append(vec![LogEvent::ChildReported(reported)]);
                return;
            }
        }
        let _ = self
            .accept_with_ceiling(
                wake_input(&outcome, &child_title),
                vec![LogEvent::ChildReported(reported)],
                false,
                None,
                Some((&outcome, &child_title)),
                None,
            )
            .await;
    }

    // ------------------------------------------------------------------ stop / requests / queue

    fn stop_wait_children(&mut self, run_id: &RunId) {
        self.stop_wait_children_with_hold(run_id, false);
    }

    fn stop_wait_children_with_hold(&mut self, run_id: &RunId, hold: bool) -> Vec<ThreadId> {
        let mut children = self.host.wait_mode_children(run_id);
        // Waits a person's follow-up promoted to the background are still this run's work: Stop
        // them too while they still run, and record their interrupted report without a wake, as
        // a cancelled wait's. One that already finished reported normally and is left alone.
        for child in self.host.take_promoted_waits(run_id) {
            let Some(rt) = self.host.runtime_of(&child).filter(|rt| rt.busy) else {
                continue;
            };
            if !children.contains(&child) {
                let active_run = rt.active_run;
                self.stopped_wait_children.insert(child.clone(), active_run);
                children.push(child);
            }
        }
        for child in &children {
            if self.host.has_live_waiter(child) {
                let active_run = self.host.runtime_of(child).and_then(|rt| rt.active_run);
                self.stopped_wait_children.insert(child.clone(), active_run);
            }
            let msg = if hold {
                Msg::StopCascade { hold: true }
            } else {
                Msg::Stop {
                    hold: false,
                    reply: None,
                }
            };
            self.host.send(child, msg);
        }
        self.host.drop_waiters_of(run_id);
        self.host.forget_wait_mode_children(run_id, &children);
        children
    }

    /// Marks the run stopping and cancels its screen cell under the thread fence. Refused (nothing
    /// done) when the fence wait outlasted the brain deadline of the fenced message this runs in
    /// (the Pool's main bot, GOAT2_POOL=1): the operation that called it does nothing more and
    /// answers the refusal. Outside a fenced message it always stops.
    async fn stop_screen(&self) -> Result<(), Refusal> {
        let fence = self.host.fence_lock(&self.id);
        let _guard = fence.lock_owned().await;
        if let Some(refused) = brain_refusal() {
            return Err(refused);
        }
        self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        self.host.inner.screen.cancel(self.id.as_str());
        Ok(())
    }

    /// [Host::interrupt_thread] in the actor, one message, so the fence and the interrupt are
    /// atomic against a new run starting. Only a running run (one with a run id) can match.
    #[inline(never)]
    fn interrupt(
        &mut self,
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        cascade: bool,
    ) -> BoxFuture<'_, Result<crate::api::InterruptOutcome, Refusal>> {
        Box::pin(self.interrupt_inner(run_id, hold, reason, stopped_by, cascade))
    }

    async fn interrupt_inner(
        &mut self,
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        cascade: bool,
    ) -> Result<crate::api::InterruptOutcome, Refusal> {
        use crate::api::{InterruptOutcome, InterruptStatus};
        let active = match &self.phase {
            Phase::Running(run) => Some(run.run_id.clone()),
            _ => None,
        };
        let matches = match (&run_id, &active) {
            (Some(wanted), Some(active)) => wanted == active,
            (None, Some(_)) => true,
            _ => false,
        };
        if !matches {
            return Ok(InterruptOutcome {
                status: if run_id.is_some() {
                    InterruptStatus::AlreadyFinished
                } else {
                    InterruptStatus::NothingToInterrupt
                },
                // Not held, not stopped: the caller sees the replacement run, if any.
                run_id: active,
                stop_cascade: false,
                children_stopped: Vec::new(),
            });
        }
        self.stop_screen().await?;
        Ok(self
            .interrupt_after_screen(hold, reason, stopped_by, cascade)
            .await)
    }

    /// The runtime mode of the turn running now, if any.
    fn turn_runtime_mode(&self) -> Option<&goat2_contracts::RuntimeMode> {
        match &self.phase {
            Phase::Running(run) => Some(&run.runtime_mode),
            _ => None,
        }
    }

    fn check_runtime_mode_ceiling(
        &self,
        ceiling: &goat2_contracts::RuntimeMode,
    ) -> Result<(), Refusal> {
        match self.host.inner.store.card(&self.id) {
            None => Err(Refusal::new(Reason::ThreadNotFound, "thread not found")),
            Some(card) if crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode) => {
                Err(Refusal::new(
                    Reason::RuntimeModeEscalationDenied,
                    format!(
                        "Thread {} runs in {} mode, above caller ceiling {}.",
                        self.id,
                        card.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                ))
            }
            Some(_) => Ok(()),
        }
    }

    /// Like [`Self::interrupt`], enforcing `ceiling` before and after awaiting the screen fence
    /// so neither a concurrent `Command::ChangeThread` (serialized through `Msg::ChangeThread`)
    /// nor a direct store append across the await can slip an interrupt past a runtime-mode raise.
    #[inline(never)]
    fn interrupt_with_ceiling(
        &mut self,
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> BoxFuture<'_, Result<crate::api::InterruptOutcome, Refusal>> {
        Box::pin(self.interrupt_with_ceiling_inner(run_id, hold, reason, stopped_by, ceiling))
    }

    async fn interrupt_with_ceiling_inner(
        &mut self,
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> Result<crate::api::InterruptOutcome, Refusal> {
        use crate::api::{InterruptOutcome, InterruptStatus};
        self.check_runtime_mode_ceiling(&ceiling)?;
        let active = match &self.phase {
            Phase::Running(run) => Some(run.run_id.clone()),
            _ => None,
        };
        let matches = match (&run_id, &active) {
            (Some(wanted), Some(active)) => wanted == active,
            (None, Some(_)) => true,
            _ => false,
        };
        if !matches {
            return Ok(InterruptOutcome {
                status: if run_id.is_some() {
                    InterruptStatus::AlreadyFinished
                } else {
                    InterruptStatus::NothingToInterrupt
                },
                run_id: active,
                stop_cascade: false,
                children_stopped: Vec::new(),
            });
        }
        {
            let fence = self.host.fence_lock(&self.id);
            let _guard = fence.lock_owned().await;
            self.check_runtime_mode_ceiling(&ceiling)?;
            // After the fence wait: the Pool brain permit of this interrupt still holds.
            if let Some(refused) = brain_refusal() {
                return Err(refused);
            }
            self.host.runtime_update(&self.id, |rt| rt.stopping = true);
            self.host.inner.screen.cancel(self.id.as_str());
        }
        Ok(self
            .interrupt_after_screen(hold, reason, stopped_by, false)
            .await)
    }

    async fn interrupt_after_screen(
        &mut self,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        cascade: bool,
    ) -> crate::api::InterruptOutcome {
        use crate::api::{InterruptOutcome, InterruptStatus};
        if hold {
            self.set_held(true);
        }
        let Phase::Running(run) = &mut self.phase else {
            unreachable!("matched a running run");
        };
        run.no_cascade = !cascade;
        if cascade {
            run.cascade_hold = hold;
        }
        // The first interrupt's reason and stopper win.
        if run.interrupted_by.is_none() {
            run.interrupted_by = Some(Box::new(InterruptedBy {
                reason: reason.clone(),
                stopped_by,
            }));
        }
        let (run_id, turn_id) = (run.run_id.clone(), run.turn_id.clone());
        if run
            .interrupted_by
            .as_ref()
            .is_some_and(|i| i.stopped_by == Some(goat2_contracts::StoppedBy::Person))
        {
            crate::bot::guards::child_reports_answered_by_thread(&self.host, &self.id);
        }
        let children_stopped = if cascade {
            self.stop_wait_children_with_hold(&run_id, hold)
        } else {
            Vec::new()
        };
        let Phase::Running(run) = &mut self.phase else {
            unreachable!("matched a running run");
        };
        // A run a Stop or an earlier interrupt already reached is not interrupted again: a
        // second engine interrupt that fails would stop the whole session.
        let already = std::mem::replace(&mut run.stopping, true);
        self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        if !already && turn_id.is_empty() {
            self.finish_run(RunOutcome::Interrupted, reason).await;
        } else if !already {
            self.host.set_run_stop(&self.id, &run_id, false);
            self.interrupt_or_fence(&turn_id).await;
        }
        InterruptOutcome {
            status: InterruptStatus::Interrupted,
            run_id: Some(run_id),
            stop_cascade: cascade,
            children_stopped,
        }
    }

    #[inline(never)]
    fn stop(&mut self, hold: bool) -> BoxFuture<'_, Result<Option<RunId>, Refusal>> {
        self.stop_inner(hold, hold, false)
    }

    #[inline(never)]
    fn stop_inner(
        &mut self,
        hold: bool,
        mark_person: bool,
        cascade_hold: bool,
    ) -> BoxFuture<'_, Result<Option<RunId>, Refusal>> {
        self.stop_inner_fenced(hold, mark_person, cascade_hold, None)
    }

    #[inline(never)]
    fn stop_inner_fenced<'a>(
        &'a mut self,
        hold: bool,
        mark_person: bool,
        cascade_hold: bool,
        expected_run: Option<&'a RunId>,
    ) -> BoxFuture<'a, Result<Option<RunId>, Refusal>> {
        Box::pin(self.stop_inner_fenced_body(hold, mark_person, cascade_hold, expected_run))
    }

    async fn stop_inner_fenced_body(
        &mut self,
        hold: bool,
        mark_person: bool,
        cascade_hold: bool,
        expected_run: Option<&RunId>,
    ) -> Result<Option<RunId>, Refusal> {
        if matches!(self.phase, Phase::Running(_)) {
            self.stop_screen().await?;
        }
        let active = match &self.phase {
            Phase::Running(run) => Some(&run.run_id),
            _ => None,
        };
        if !stop_fence_matches(expected_run, active) {
            return Ok(None);
        }
        if mark_person {
            crate::bot::guards::child_reports_answered_by_thread(&self.host, &self.id);
        }
        // A queued start not begun yet does not happen: its input stays queued.
        self.start_only = None;
        if hold {
            self.set_held(true);
        }
        // Whether an earlier stop (a parent's thread.stop, the cascade to wait children, an
        // interrupt) already reached this run: the person's Stop then marks nothing.
        let already_stopping = match &mut self.phase {
            Phase::Running(run) => std::mem::replace(&mut run.stopping, true),
            _ => false,
        };
        if matches!(&self.phase, Phase::Running(_)) {
            self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        }
        Ok(match &mut self.phase {
            // Preparing a workspace is work that has not started yet either (v1 ChildNeedsStop
            // counts preparing): hold, so the input waits, and stop the preparation. A checkout
            // being made finishes and is recorded and unlocked first; a running setup script is
            // killed. The attempt then settles failed with Retry (or ready, if it already was).
            Phase::Idle if self.preparing => {
                self.set_held(true);
                self.cancel_preparation();
                None
            }
            Phase::Idle => None,
            // Not running yet: do not start (v1 ChildNeedsStop.ts:10 counts queued, preparing and
            // starting work). Inputs stay queued under a hold; a late permit or process start is
            // ignored (phase/pgen fence).
            Phase::WaitingPermit | Phase::Starting(_) => {
                self.set_held(true);
                // Withdraw a pending slot request: the thread no longer reads as waiting.
                if let Some(wait) = self.permit_wait.take() {
                    wait.abort();
                }
                if let Some(wait) = self.plan_probe_wait.take() {
                    wait.abort();
                }
                self.host.inner.sched.withdraw(&self.id);
                if matches!(self.phase, Phase::Starting(_)) {
                    self.pgen += 1;
                    self.host.revoke_tokens(&self.id);
                }
                self.host.clear_start_hold_pending(&self.id, None);
                self.phase = Phase::Idle;
                self.workspace_hold = None;
                self.fail_pending_goal_control(Reason::NotAllowed, "stopped");
                // The start does not happen: its inputs stay queued under the hold.
                self.withdraw_starts();
                None
            }
            Phase::Running(run) => {
                // `hold` is the person's Stop button (stop_thread); a parent's thread.stop and
                // the cascade to wait children stop without it and are not marked. The first
                // stopper wins: a Stop pressed while an earlier, unmarked stop is still ending
                // the turn does not mark it, nor does it replace an interrupt's InterruptedBy.
                if mark_person && !already_stopping && run.interrupted_by.is_none() {
                    run.interrupted_by = Some(Box::new(InterruptedBy {
                        reason: None,
                        stopped_by: Some(goat2_contracts::StoppedBy::Person),
                    }));
                }
                if cascade_hold {
                    run.cascade_hold = true;
                }
                let (run_id, turn_id) = (run.run_id.clone(), run.turn_id.clone());
                if mark_person && !already_stopping {
                    crate::bot::guards::child_reports_stopped(&self.host, &run_id);
                }
                self.stop_wait_children_with_hold(&run_id, cascade_hold);
                // A fenced watchdog Stop acknowledges the already-stopping run without sending
                // a second interrupt, which could fail and tear down the engine session.
                if already_stopping && expected_run.is_some() {
                    return Ok(Some(run_id));
                }
                if turn_id.is_empty() {
                    self.finish_run(RunOutcome::Interrupted, Some("stopped".to_owned()))
                        .await;
                } else {
                    self.host.set_run_stop(&self.id, &run_id, false);
                    self.interrupt_or_fence(&turn_id).await;
                }
                Some(run_id)
            }
        })
    }

    #[inline(never)]
    fn cancel_task(
        &mut self,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
    ) -> BoxFuture<'_, Result<CancelTaskOutcome, Refusal>> {
        Box::pin(self.cancel_task_inner(reason, stopped_by))
    }

    async fn cancel_task_inner(
        &mut self,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
    ) -> Result<CancelTaskOutcome, Refusal> {
        if matches!(self.phase, Phase::Running(_)) {
            self.stop_screen().await?;
        }
        self.start_only = None;
        let already_stopping = match &mut self.phase {
            Phase::Running(run) => std::mem::replace(&mut run.stopping, true),
            _ => false,
        };
        if matches!(&self.phase, Phase::Running(_)) {
            self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        }
        Ok(match &mut self.phase {
            Phase::Idle if self.preparing => {
                self.set_held(true);
                self.cancel_preparation();
                CancelTaskOutcome {
                    cancelled: true,
                    status: "cancelled_before_start",
                    stopped_run_id: None,
                }
            }
            Phase::WaitingPermit | Phase::Starting(_) => {
                self.set_held(true);
                if let Some(wait) = self.permit_wait.take() {
                    wait.abort();
                }
                if let Some(wait) = self.plan_probe_wait.take() {
                    wait.abort();
                }
                self.host.inner.sched.withdraw(&self.id);
                if matches!(self.phase, Phase::Starting(_)) {
                    self.pgen += 1;
                    self.host.revoke_tokens(&self.id);
                }
                self.host.clear_start_hold_pending(&self.id, None);
                self.phase = Phase::Idle;
                self.workspace_hold = None;
                self.fail_pending_goal_control(Reason::NotAllowed, "cancelled");
                self.withdraw_starts();
                CancelTaskOutcome {
                    cancelled: true,
                    status: "cancelled_before_start",
                    stopped_run_id: None,
                }
            }
            Phase::Idle => {
                let has_unheld_queued = !self.held
                    && self
                        .host
                        .inner
                        .store
                        .fold(&self.id)
                        .is_some_and(|f| !pending_in(&f).is_empty());
                if has_unheld_queued {
                    self.set_held(true);
                    CancelTaskOutcome {
                        cancelled: true,
                        status: "cancelled_queued",
                        stopped_run_id: None,
                    }
                } else {
                    CancelTaskOutcome {
                        cancelled: false,
                        status: "not_running",
                        stopped_run_id: None,
                    }
                }
            }
            Phase::Running(run) => {
                if !already_stopping && run.interrupted_by.is_none() && reason.is_some() {
                    run.interrupted_by = Some(Box::new(InterruptedBy {
                        reason: reason.clone(),
                        stopped_by: stopped_by.clone(),
                    }));
                }
                let (run_id, turn_id) = (run.run_id.clone(), run.turn_id.clone());
                if stopped_by.is_some() {
                    self.set_held(true);
                }
                self.stop_wait_children(&run_id);
                if !already_stopping {
                    if turn_id.is_empty() {
                        self.finish_run(
                            RunOutcome::Interrupted,
                            reason.or_else(|| Some("cancelled".to_owned())),
                        )
                        .await;
                    } else {
                        self.host.set_run_stop(&self.id, &run_id, false);
                        self.interrupt_or_fence(&turn_id).await;
                    }
                }
                CancelTaskOutcome {
                    cancelled: true,
                    status: "cancelled",
                    stopped_run_id: Some(run_id),
                }
            }
        })
    }

    #[inline(never)]
    fn resolve(&mut self, r: Resolution) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.resolve_inner(r))
    }

    async fn resolve_inner(&mut self, r: Resolution) -> Result<(), Refusal> {
        if crate::bot::escalation::is_request(&r.request_id) && r.answered_by.is_some() {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "this approval requires a person in the local app",
            ));
        }
        let fold = self
            .host
            .inner
            .store
            .fold(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let request = fold
            .open_requests
            .iter()
            .find(|q| q.request_id == r.request_id)
            .cloned()
            .ok_or_else(|| Refusal::new(Reason::RequestNotFound, "request is not open"))?;
        let message_mode = request.kind == RequestKind::Question
            && request.response_mode == Some(goat2_contracts::RequestResponseMode::Message)
            && request.resumed_after_restart == Some(true);
        // An agent's own ask past its expiresAt takes no answer (v1 DecisionInbox answers only
        // "expires_at > now"): it closes as expired now, then the answer is refused.
        if r.outcome != RequestOutcome::Expired
            && (crate::bot::asks::is_agent_ask(&request)
                || crate::bot::escalation::is_request(&request.request_id))
            && crate::bot::asks::expired(&request)
        {
            let expire = Resolution {
                request_id: r.request_id.clone(),
                outcome: RequestOutcome::Expired,
                option_id: None,
                text: None,
                answers: None,
                answered_by: None,
            };
            Box::pin(self.resolve(expire)).await?;
            return Err(Refusal::new(
                Reason::NotAllowed,
                "this ask expired before it was answered",
            ));
        }
        // An agent's own ask closes `expired` only once its expiresAt passed (the host's
        // expiry timer, v1 DecisionInbox.expire); nobody answers it that way early.
        let expiring = r.outcome == RequestOutcome::Expired
            && (crate::bot::asks::is_agent_ask(&request)
                || crate::bot::escalation::is_request(&request.request_id))
            && crate::bot::asks::expired(&request);
        let allowed = expiring
            || match &request.kind {
                RequestKind::Resend => {
                    matches!(r.outcome, RequestOutcome::Resend | RequestOutcome::Dropped)
                }
                RequestKind::Decision => {
                    // `answered`: the answer in the answerer's own words (lane
                    // goat2_decision_free_text), checked below.
                    matches!(
                        r.outcome,
                        RequestOutcome::Decided | RequestOutcome::Answered | RequestOutcome::Cancel
                    )
                }
                RequestKind::Approval => {
                    if request.code_cell_approval.is_some() {
                        matches!(
                            r.outcome,
                            RequestOutcome::Accept
                                | RequestOutcome::Decline
                                | RequestOutcome::Cancel
                        )
                    } else {
                        matches!(
                            r.outcome,
                            RequestOutcome::Accept
                                | RequestOutcome::AcceptForSession
                                | RequestOutcome::Decline
                                | RequestOutcome::Cancel
                        )
                    }
                }
                RequestKind::Signin => matches!(
                    r.outcome,
                    RequestOutcome::Accept
                        | RequestOutcome::AcceptForSession
                        | RequestOutcome::AcceptAlways
                        | RequestOutcome::Answered
                        | RequestOutcome::Cancel
                        | RequestOutcome::Decline
                ),
                RequestKind::Unknown(_) => matches!(r.outcome, RequestOutcome::Cancel),
                // A person hands the screen back (accept) or dismisses the ask (cancel); a Stop, the
                // deadline and the asking turn ending are the host's own closes (lane P3-V stage 0).
                RequestKind::Handoff => {
                    matches!(r.outcome, RequestOutcome::Accept | RequestOutcome::Cancel)
                }
                // A secret is answered through answer_secret_request, and a usage limit is closed by
                // the host when it clears (step 3h-2); resolve_request takes neither.
                RequestKind::Secret | RequestKind::UsageLimit => false,
                RequestKind::Question => {
                    matches!(
                        r.outcome,
                        RequestOutcome::Answered | RequestOutcome::Cancel | RequestOutcome::Decline
                    )
                }
            };
        if !allowed {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                format!(
                    "outcome {:?} does not fit a {:?} request",
                    r.outcome, request.kind
                ),
            ));
        }
        // A typed answer to a decision: words in `text` (trimmed, 1 to DECISION_ANSWER_MAX_CHARS
        // characters, as `decision.answer`'s `text`), never with an option or structured answers,
        // so the log and the asking thread read one answer.
        let mut r = r;
        if request.kind == RequestKind::Decision && r.outcome == RequestOutcome::Answered {
            let words = r
                .text
                .as_deref()
                .map(|t| t.trim_matches(goat2_contracts::serde_util::is_ecmascript_whitespace))
                .unwrap_or_default();
            let max = goat2_contracts::limits::DECISION_ANSWER_MAX_CHARS;
            if r.option_id.is_some()
                || r.answers.is_some()
                || words.is_empty()
                || words.chars().nth(max).is_some()
            {
                return Err(Refusal::new(
                    Reason::InvalidRequest,
                    format!(
                        "a typed answer to a decision is text of 1 to {max} characters, without optionId or answers"
                    ),
                ));
            }
            r.text = Some(words.to_owned());
        }
        let chosen =
            if request.kind == RequestKind::Decision && r.outcome == RequestOutcome::Decided {
                let options = request.options.clone().unwrap_or_default();
                let id = r.option_id.clone().unwrap_or_default();
                Some(options.into_iter().find(|o| o.id == id).ok_or_else(|| {
                    Refusal::new(Reason::InvalidRequest, "optionId is not one of the options")
                })?)
            } else {
                None
            };
        let resolved = RequestResolved {
            request_id: r.request_id.clone(),
            outcome: r.outcome.clone(),
            option_id: r.option_id.clone(),
            text: r.text.clone(),
            answers: r.answers.clone(),
        };
        // The log takes no line over its limit, and after the engine has the answer a refused
        // line would fence the thread: an answer too large to record is refused before the engine
        // sees it.
        if serde_json::to_vec(&LogEvent::RequestResolved(resolved.clone())).map_or(true, |line| {
            line.len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES
        }) {
            return Err(Refusal::new(
                Reason::PayloadTooLarge,
                "the answer is larger than 64 KB",
            ));
        }
        if request.kind == RequestKind::Signin
            && let Some(index) = self
                .signin_keys
                .iter()
                .position(|(id, _)| id == &r.request_id)
        {
            let key = self.signin_keys[index].1.clone();
            let session = self
                .session
                .as_ref()
                .ok_or_else(|| Refusal::new(Reason::NotAllowed, "the engine has stopped"))?;
            let outcome = if matches!(r.outcome, RequestOutcome::Decline | RequestOutcome::Cancel) {
                RequestOutcome::Decline
            } else {
                RequestOutcome::Accept
            };
            session
                .session
                .answer_request(
                    &key,
                    RequestAnswer {
                        outcome,
                        text: None,
                        answers: None,
                    },
                )
                .await
                // The engine's error text can name the key; neither the reply nor the log carries it.
                .map_err(|_| {
                    tracing::warn!(thread = %self.id, "the engine did not take the sign-in answer");
                    Refusal::new(
                        Reason::Internal,
                        "the engine did not take the sign-in answer",
                    )
                })?;
            self.signin_keys.remove(index);
            self.undeclined_signin_keys.retain(|k| k != &key);
            self.settled_signin_keys.insert(key);
        }
        // Engine request of the running turn, or a runless request of this session: answer the
        // engine first.
        let engine_key = match &self.phase {
            Phase::Running(run) => run
                .engine_requests
                .iter()
                .find(|(_, id)| id == &r.request_id)
                .map(|(k, _)| k.clone()),
            _ => None,
        }
        .or_else(|| {
            self.session_requests
                .iter()
                .find(|(_, id)| id == &r.request_id)
                .map(|(k, _)| k.clone())
        });
        if let (Some(key), Some(session)) = (&engine_key, &self.session) {
            session
                .session
                .answer_request(
                    key,
                    RequestAnswer {
                        outcome: r.outcome.clone(),
                        text: r.text.clone(),
                        answers: r.answers.clone(),
                    },
                )
                .await
                .map_err(|_| {
                    // The engine's error can name the request key: a fixed message only.
                    tracing::warn!(thread = %self.id, "the engine did not take the answer");
                    Refusal::new(Reason::Internal, "the engine did not take the answer")
                })?;
            if let Phase::Running(run) = &mut self.phase {
                run.engine_requests.retain(|(k, _)| k != key);
            }
            if self.session_requests.iter().any(|(k, _)| k == key) {
                self.session_requests.retain(|(k, _)| k != key);
                self.settled_session_keys.insert(key.clone());
            }
        } else if !message_mode
            && request.item_id.is_some()
            && !matches!(request.kind, RequestKind::Resend | RequestKind::Signin)
            && !crate::bot::asks::is_agent_ask(&request)
            && r.outcome != RequestOutcome::Cancel
        {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "the engine that asked has stopped; the request can only be cancelled",
            ));
        }
        // An agent's own ask (MCP request.ask / decision.request): the answer, or that it was
        // withdrawn or expired, comes back as an input in v1's delivery format, written in the
        // same append as the resolution (one write; lane A's tail repair can still keep a
        // complete prefix of a torn append, so all-or-nothing is lane A's store contract).
        let answer_input = if message_mode && r.outcome == RequestOutcome::Answered {
            let questions = request.restart_questions.clone().unwrap_or_else(|| {
                request
                    .item
                    .as_ref()
                    .and_then(|item| match &item.body {
                        TurnItemBody::UserInputRequest { questions, .. } => Some(questions.clone()),
                        _ => None,
                    })
                    .or_else(|| {
                        request
                            .item_id
                            .as_ref()
                            .map(|id| crate::bot::asks::questions_of(&self.host, &self.id, id))
                    })
                    .unwrap_or_default()
            });
            let text = super::restart_recovery_helpers::message_answer(
                &questions,
                r.answers.as_ref(),
                r.text.as_deref(),
            )
            .ok_or_else(|| {
                Refusal::new(Reason::InvalidRequest, "the question or answer is missing")
            })?;
            Some(NewInput {
                caller_run: None,
                from: InputSource::User,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text,
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: Some(InputMode::Followup),
                client_request_id: format!("answer:{}", r.request_id),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
            })
        } else if crate::bot::asks::is_agent_ask(&request)
            && !matches!(request.kind, RequestKind::Resend | RequestKind::Signin)
        {
            let questions = match &request.item_id {
                Some(item) => crate::bot::asks::questions_of(&self.host, &self.id, item),
                None => Vec::new(),
            };
            let answer = (!matches!(r.outcome, RequestOutcome::Cancel | RequestOutcome::Expired))
                .then(|| match (&chosen, &r.answers, &r.text) {
                    (Some(option), _, _) => option.label.clone(),
                    (None, Some(answers), _) if !questions.is_empty() => {
                        crate::bot::asks::answers_text(&questions, answers, r.text.as_deref())
                    }
                    (None, _, Some(text)) => text.clone(),
                    (None, _, None) => format!("{:?}", r.outcome).to_lowercase(),
                });
            let text = crate::bot::asks::delivery_text(
                &request,
                &self.id,
                answer.as_deref(),
                r.answered_by.as_deref(),
                expiring,
            );
            Some(NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text,
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: Some(InputMode::Followup),
                client_request_id: format!("answer:{}", r.request_id),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
            })
        } else {
            None
        };
        if let Some(input) = answer_input {
            self.accept_with(input, vec![LogEvent::RequestResolved(resolved)], false)
                .await?;
        } else {
            // v1 Orchestrator.ts:8333-8347: answering an engine's question ends a snooze (a
            // cancelled or declined question leaves it), decided on the card the batch commits
            // on and never lost to another writer.
            let answered_engine_question = engine_key.is_some()
                && request.kind == RequestKind::Question
                && r.outcome == RequestOutcome::Answered;
            self.write_on_card(|card| {
                let mut events = Vec::new();
                if answered_engine_question && card.snoozed_until.is_some() {
                    events.push(LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            snoozed_until: Some(None),
                            snoozed_at: card.snoozed_at.as_ref().map(|_| None),
                            ..goat2_contracts::ThreadChanged::default()
                        },
                    )));
                }
                events.push(LogEvent::RequestResolved(resolved.clone()));
                events
            })?;
        }
        if request.kind == RequestKind::Signin {
            self.preserved_signins.retain(|id| id != &r.request_id);
            self.host.forget_signin_link(&r.request_id);
        }
        Ok(())
    }

    /// A thread action, decided once on the card and fold read under the thread's write lock
    /// (writers outside this actor, such as a pin, an archive, an agent's request.ask or the
    /// auto-settle sweep, either land before that read and are seen, or after the commit). One
    /// append carries everything it does: withdrawn questions (`request.resolved` cancel),
    /// dropped automatic inputs (`input.changed` cancelled) and its `thread.changed`. Telling the
    /// engine about a withdrawn question comes after the commit; a failure there is logged and
    /// changes nothing in the log (the question is closed either way, and settling leaves the
    /// session to its idle stop).
    #[inline(never)]
    fn organize(
        &mut self,
        op: crate::thread_actions::OrganizeOp,
    ) -> BoxFuture<'_, Result<goat2_contracts::ThreadCard, Refusal>> {
        self.organize_with_ceiling(op, None)
    }

    #[inline(never)]
    fn organize_with_ceiling(
        &mut self,
        op: crate::thread_actions::OrganizeOp,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> BoxFuture<'_, Result<goat2_contracts::ThreadCard, Refusal>> {
        Box::pin(self.organize_with_ceiling_inner(op, runtime_mode_ceiling))
    }

    async fn organize_with_ceiling_inner(
        &mut self,
        op: crate::thread_actions::OrganizeOp,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> Result<goat2_contracts::ThreadCard, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let store = self.host.inner.store.clone();
        let id = self.id.clone();
        let running = !matches!(self.phase, Phase::Idle);
        let automatic: Vec<InputId> = self.continuations.iter().map(|(i, _)| i.clone()).collect();
        let engine_requests: Vec<RequestId> = self
            .session_requests
            .iter()
            .map(|(_, r)| r.clone())
            .collect();
        // Only a settle that names the run it expects needs the latest run (a log read on an
        // idle thread, never in a sweep).
        let latest_run_id = match &op {
            crate::thread_actions::OrganizeOp::Settle {
                expected_latest_run_id: Some(_),
                ..
            } => self.latest_run_id()?,
            _ => None,
        };
        let mut outcome: Option<Result<crate::thread_actions::Plan, Refusal>> = None;
        let written = self.host.append_decided(&self.id, |card| {
            if let Some(ref ceiling) = runtime_mode_ceiling
                && crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
            {
                outcome = Some(Err(Refusal::new(
                    Reason::RuntimeModeEscalationDenied,
                    format!(
                        "Thread {} runs in {} mode, above caller ceiling {}.",
                        self.id,
                        card.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                )));
                return Vec::new();
            }
            let Some(fold) = store.fold(&id) else {
                outcome = Some(Err(Refusal::new(
                    Reason::ThreadNotFound,
                    "thread not found",
                )));
                return Vec::new();
            };
            let pending: Vec<QueuedInput> = fold
                .queued_inputs
                .iter()
                .filter(|q| !fold.active_run_input_ids.contains(&q.input_id))
                .cloned()
                .collect();
            let facts = crate::thread_actions::ActorFacts {
                running,
                pending,
                automatic: automatic.clone(),
                latest_run_id: latest_run_id.clone(),
                engine_requests: engine_requests.clone(),
            };
            match crate::thread_actions::decide(
                &op,
                card,
                &fold,
                &facts,
                crate::thread_actions::now_ms(),
            ) {
                Err(refusal) => {
                    outcome = Some(Err(refusal));
                    Vec::new()
                }
                Ok(plan) => {
                    let mut events: Vec<LogEvent> = plan
                        .cancel_requests
                        .iter()
                        .map(|request_id| {
                            LogEvent::RequestResolved(RequestResolved {
                                request_id: request_id.clone(),
                                outcome: RequestOutcome::Cancel,
                                option_id: None,
                                text: None,
                                answers: None,
                            })
                        })
                        .collect();
                    events.extend(plan.cancel_inputs.iter().map(|input_id| {
                        LogEvent::InputChanged(InputChanged {
                            input_id: input_id.clone(),
                            text: None,
                            mode: None,
                            cancelled: Some(true),
                            position: None,
                            starts_run: None,
                        })
                    }));
                    if let Some(change) = &plan.change {
                        events.push(LogEvent::ThreadChanged(Box::new(change.clone())));
                    }
                    outcome = Some(Ok(plan));
                    events
                }
            }
        });
        let appended = match written {
            Ok(appended) => appended,
            Err(err) => {
                tracing::error!(thread = %self.id, %err, "write failed: fencing the thread");
                self.trip_fence();
                return Err(fenced_refusal());
            }
        };
        let plan = match outcome {
            Some(Ok(plan)) => plan,
            Some(Err(refusal)) => return Err(refusal),
            None => return Err(Refusal::new(Reason::ThreadNotFound, "thread not found")),
        };
        // After the commit, dropped continuations are forgotten. Withdrawn questions are only
        // the agent's own (MCP request.ask): a request the engine has open refuses the settle,
        // so the engine is never told about a withdrawal.
        self.continuations
            .retain(|(input, _)| !plan.cancel_inputs.contains(input));
        // v1 detaches the provider sessions on `thread.settle` (Orchestrator.ts:2884-2888;
        // owner parity decision 2026-11-29): the engine stops now, not at the idle timeout. A
        // settle is admitted only on an idle thread with no engine request open.
        if matches!(op, crate::thread_actions::OrganizeOp::Settle { .. }) {
            if matches!(self.phase, Phase::Idle) && self.session.is_some() {
                self.stop_session("settled").await;
            }
            if appended.is_some() {
                crate::projects::scripts::on_thread_settled(&self.host, self.id.clone());
            }
        }
        match appended {
            Some(appended) => Ok(appended.card),
            None => self
                .host
                .inner
                .store
                .card(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found")),
        }
    }

    /// Promotes a child thread by detaching it from its parent into a top-level thread.
    async fn promote(&mut self) -> Result<goat2_contracts::ThreadCard, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let running = !matches!(self.phase, Phase::Idle) || self.preparing;
        let active_run = self
            .host
            .runtime_of(&self.id)
            .and_then(|rt| rt.active_run)
            .is_some();
        let mut outcome: Option<Result<Option<ThreadKind>, Refusal>> = None;
        let written = self.host.append_decided(&self.id, |card| {
            if card.archived_at.is_some() {
                outcome = Some(Err(Refusal::new(
                    Reason::NotAllowed,
                    format!("Thread {} is archived.", card.id),
                )));
                return Vec::new();
            }
            if card.parent.is_none() {
                outcome = Some(Err(Refusal::new(
                    Reason::NotAllowed,
                    format!("Thread {} is already a top-level thread.", card.id),
                )));
                return Vec::new();
            }
            if running || active_run || card.status == goat2_contracts::ThreadStatus::Running {
                outcome = Some(Err(Refusal::new(
                    Reason::NotAllowed,
                    format!(
                        "Thread {} is still running. Stop it before promoting.",
                        card.id
                    ),
                )));
                return Vec::new();
            }
            let next_kind = (card.kind == ThreadKind::Worker).then_some(ThreadKind::User);
            let change = goat2_contracts::ThreadChanged {
                parent: Some(None),
                kind: next_kind.clone(),
                ..goat2_contracts::ThreadChanged::default()
            };
            outcome = Some(Ok(next_kind));
            vec![LogEvent::ThreadChanged(Box::new(change))]
        });
        let appended = match written {
            Ok(appended) => appended,
            Err(err) => {
                tracing::error!(thread = %self.id, %err, "write failed: fencing the thread");
                self.trip_fence();
                return Err(fenced_refusal());
            }
        };
        let next_kind = match outcome {
            Some(Ok(kind)) => kind,
            Some(Err(refusal)) => return Err(refusal),
            None => return Err(Refusal::new(Reason::ThreadNotFound, "thread not found")),
        };
        self.parent = None;
        self.host.runtime_update(&self.id, |rt| {
            rt.parent = None;
            if let Some(kind) = next_kind {
                rt.kind = Some(kind);
            }
        });
        self.host.detach_child_waiters(&self.id);
        if matches!(self.phase, Phase::Idle) && self.session.is_some() {
            self.stop_session("promoted").await;
        }
        match appended {
            Some(appended) => Ok(appended.card),
            None => self
                .host
                .inner
                .store
                .card(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found")),
        }
    }

    /// The thread's latest run: the active one, else the last `run.started` in the log (read
    /// backwards a page at a time; only for a settle that names its expected run).
    /// A failed read is an internal refusal, never a `stale_run` the run did not earn.
    fn latest_run_id(&self) -> Result<Option<RunId>, Refusal> {
        if let Phase::Running(run) = &self.phase {
            return Ok(Some(run.run_id.clone()));
        }
        self.host
            .inner
            .store
            .latest_run_started(&self.id)
            .map_err(|err| {
                tracing::warn!(thread = %self.id, %err, "could not read the latest run");
                Refusal::new(Reason::Internal, "could not read the thread's latest run")
            })
    }

    #[inline(never)]
    fn edit_queue(&mut self, edit: QueueEdit) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.edit_queue_inner(edit))
    }

    async fn edit_queue_inner(&mut self, edit: QueueEdit) -> Result<(), Refusal> {
        let pending = self.pending();
        let is_queued = |id: &InputId| pending.iter().any(|q| &q.input_id == id);
        let not_queued = || Refusal::new(Reason::NotQueued, "the input is no longer queued");
        // An engine continuation resumes the turn the engine holds: its text is never a prompt
        // (no steer) and is the engine's own (no edit). Cancel and reorder apply as usual.
        let continuation = |id: &InputId| self.continuations.iter().any(|(c, _)| c == id);
        let change = |input_id: InputId| InputChanged {
            input_id,
            text: None,
            mode: None,
            cancelled: None,
            position: None,
            starts_run: None,
        };
        let events = match edit {
            QueueEdit::Edit { input_id, text } => {
                let q = pending
                    .iter()
                    .find(|q| q.input_id == input_id)
                    .ok_or_else(not_queued)?;
                super::queue_policy::editable(q, Some(&text))?;
                if continuation(&input_id) {
                    return Err(Refusal::new(
                        Reason::NotAllowed,
                        "an engine continuation cannot be edited",
                    ));
                }
                vec![LogEvent::InputChanged(InputChanged {
                    text: Some(text),
                    ..change(input_id)
                })]
            }
            QueueEdit::Cancel { input_id } => {
                let q = pending
                    .iter()
                    .find(|q| q.input_id == input_id)
                    .ok_or_else(not_queued)?;
                super::queue_policy::editable(q, None)?;
                let events = vec![LogEvent::InputChanged(InputChanged {
                    cancelled: Some(true),
                    ..change(input_id.clone())
                })];
                self.write_command(events)?;
                // A cancelled continuation is gone: its key is never started.
                self.continuations.retain(|(id, _)| *id != input_id);
                // Discarding the last held queued input clears the Stop hold so future wakes
                // are not silently stuck behind an empty queue.
                if self.held && self.pending().is_empty() {
                    self.set_held(false);
                }
                return Ok(());
            }
            QueueEdit::Reorder { input_ids } => {
                if input_ids.iter().any(|id| !is_queued(id)) {
                    return Err(not_queued());
                }
                let fold = self.host.inner.store.fold(&self.id).unwrap_or_default();
                // Positions are indexes in the whole queue (including the active run's inputs).
                let offset = fold.queued_inputs.len() - pending.len();
                // A screen lists only waiting inputs: inputs starting the next run keep their
                // place at the front unless the reorder names them.
                let starting: Vec<InputId> = pending
                    .iter()
                    .map(|q| q.input_id.clone())
                    .filter(|id| fold.starting_input_ids.contains(id) && !input_ids.contains(id))
                    .collect();
                let moved: Vec<_> = starting.into_iter().chain(input_ids).collect();
                super::queue_policy::reorder(&pending, &moved)?;
                moved
                    .into_iter()
                    .enumerate()
                    .map(|(i, id)| {
                        LogEvent::InputChanged(InputChanged {
                            position: Some((offset + i) as u32),
                            ..change(id)
                        })
                    })
                    .collect()
            }
            QueueEdit::PromoteToSteer { input_id } => {
                let run = match &self.phase {
                    Phase::Running(run) => Some(run),
                    _ => None,
                };
                let steerable = self.session.is_some()
                    && self
                        .host
                        .inner
                        .store
                        .card(&self.id)
                        .is_some_and(|card| self.engine_steers_now(&card));
                let q = pending.iter().find(|q| q.input_id == input_id);
                if q.is_some_and(|q| q.model_override.is_some()) {
                    return Err(Refusal::new(
                        Reason::InvalidRequest,
                        "This message runs on its own model for one reply, so it cannot be steered into the running turn.",
                    ));
                }
                super::queue_policy::promote(
                    q,
                    super::queue_policy::PromoteState {
                        continuation: continuation(&input_id),
                        running: run.is_some(),
                        stopping: run.is_some_and(|run| run.stopping),
                        resend_blocked: self.resend_blocked(),
                        steerable,
                        turn_ready: run.is_some_and(|run| !run.turn_id.is_empty()),
                    },
                )?;
                // InputSteering persists the send boundary. A decline restores the original
                // input and mode, while an accepted steer is removed by InputDelivered.
                self.steer_now(q.expect("promote checked queued input"))
                    .await?;
                return Ok(());
            }
        };
        self.write_command(events)?;
        Ok(())
    }

    // ------------------------------------------------------------------ session lifetime

    /// After the fence tripped: stop the engine (its session sign-ins close with it) and settle
    /// the run phase in memory. No `run.finished` is faked: the store settles the run at the
    /// next start like any run cut off by a crash.
    #[inline(never)]
    fn settle_fenced(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.settle_fenced_inner())
    }

    async fn settle_fenced_inner(&mut self) {
        // Internal (a failed log write), never inside a fenced message: it always stops.
        let _ = self.stop_screen().await;
        if self.session.is_some() {
            self.stop_session("the thread log could not be written")
                .await;
            // Text that was streaming will never complete: later subscribers must not see it.
            self.host.stream_clear(&self.id);
        }
        if !matches!(self.phase, Phase::Idle) {
            let run_id = match &self.phase {
                Phase::Running(run) => Some(run.run_id.clone()),
                _ => None,
            };
            // Dropping the permit (Running, Starting) or abandoning the wait releases the slot.
            self.phase = Phase::Idle;
            self.workspace_hold = None;
            self.fail_pending_goal_control(
                Reason::RestartRequired,
                "this thread could not save its log; restart GOAT to continue",
            );
            self.host.runtime_update(&self.id, |rt| {
                rt.active_run = None;
                rt.stopping = false;
                rt.run_slot = None;
                rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
            });
            if let Some(run_id) = run_id {
                // The run gets no run.finished (the log takes no writes until restart), but a
                // waiting parent must not wait for a restart: it is told now that the run
                // failed, its wait-mode children stop, and the wait mode is forgotten.
                self.stop_wait_children(&run_id);
                self.host.forget_wait_mode(&run_id);
                self.after_run(
                    Some(run_id),
                    ChildResultStatus::Failed,
                    Some("the thread log could not be written"),
                )
                .await;
            }
        }
    }

    fn arm_idle(&mut self) {
        self.idle_gen += 1;
        let (gen_, tx, after) = (
            self.idle_gen,
            self.tx.clone(),
            self.host.inner.opts.idle_stop,
        );
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(Msg::IdleCheck(gen_));
        });
    }

    /// Decline one engine sign-in request while the session lives. The engine's error text can
    /// name the key, so only the reason is logged.
    /// A failed decline keeps the key for [Self::retry_undeclined_signin_keys].
    /// Callers remove their own entry first; a key that another open sign-in still holds (the
    /// session and a run can share one) is never declined.
    async fn decline_signin_key(&mut self, key: &str, why: &str) {
        if self.signin_keys.iter().any(|(_, live)| live == key)
            || self.settled_signin_keys.contains(key)
        {
            return;
        }
        let Some(session) = &self.session else { return };
        let answer = RequestAnswer {
            outcome: RequestOutcome::Decline,
            text: None,
            answers: None,
        };
        if session.session.answer_request(key, answer).await.is_err() {
            tracing::warn!(thread = %self.id, why, "failed to decline a sign-in; will retry");
            if !self.undeclined_signin_keys.iter().any(|k| k == key) {
                self.undeclined_signin_keys.push(key.to_owned());
            }
        } else {
            self.undeclined_signin_keys.retain(|k| k != key);
            self.settled_signin_keys.insert(key.to_owned());
        }
    }

    /// Retry the declines that failed earlier; a key that fails again stays for the next try.
    async fn retry_undeclined_signin_keys(&mut self) {
        for key in std::mem::take(&mut self.undeclined_signin_keys) {
            // Never decline a key that belongs to an open sign-in again.
            if self.signin_keys.iter().any(|(_, live)| live == &key) {
                continue;
            }
            self.decline_signin_key(&key, "retrying an earlier decline")
                .await;
        }
    }

    fn drop_session(&mut self) {
        self.host.running_items_clear(&self.id);
        self.signin_keys.clear();
        self.undeclined_signin_keys.clear();
        self.settled_signin_keys.clear();
        self.turn_runs.clear();
        self.cut_items.clear();
        self.live_subagents.clear();
        let signins = std::mem::take(&mut self.session_signins);
        let mut closed = self.close_signins(&signins, "the engine stopped");
        let preserved = std::mem::take(&mut self.preserved_signins);
        closed.extend(self.close_signins(&preserved, "the engine stopped"));
        // Runless requests live only as long as the session that raised them.
        self.settled_session_keys.clear();
        let requests: Vec<RequestId> = self.session_requests.drain(..).map(|(_, id)| id).collect();
        closed.extend(self.close_signins(&requests, "the engine stopped"));
        if !closed.is_empty() {
            self.append(closed);
        }
        // A continuation the session held is gone with it: dropped, never sent as a prompt.
        let continuations: Vec<InputId> = self.continuations.drain(..).map(|(id, _)| id).collect();
        self.cancel_queued(&continuations);
        if let Some(s) = self.session.take() {
            self.host.inner.memory.on_session_ended();
            let mut sessions = self.host.inner.sessions.lock().expect("sessions");
            if sessions.get(&self.id).is_some_and(|(p, _)| *p == s.pgen) {
                sessions.remove(&self.id);
            }
            drop(sessions);
            self.host.engine_groups_changed();
            // What this session reported last, with nothing newer, now reads as stale.
            self.host.inner.providers.usage_session_ended(
                &self.host,
                &crate::providers::UsageProducer::new(self.id.clone(), s.pgen),
            );
        }
        self.host.revoke_tokens(&self.id);
        let mut refreshed = false;
        self.host.runtime_update(&self.id, |rt| {
            rt.session_alive = false;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            if rt.start_hold.take().is_some() {
                refreshed = true;
            }
            if rt.run_stop.take().is_some() {
                refreshed = true;
            }
        });
        if refreshed {
            self.host.refresh_overlay_card(&self.id);
        }
    }

    /// PRD providers P9: the live session runs a program that changed since it started
    /// ([EngineSession::program_status] is Stale) and may stop now under the idle stop's
    /// conditions: no open runless request (the person may still answer it through this
    /// session) and no engine subagent still running or delivering. An open session-level
    /// sign-in keeps it for the same reason as a runless request: the person may still be
    /// finishing that login, and stopping would decline it. A queued engine continuation also
    /// keeps the session: only this session can run it, and stopping would drop it. Callers
    /// check the phase; a running turn is never stopped for this.
    /// P0-01.8 (v1 #3973; coordinator decision 2026-12-04): the live session carries frozen
    /// `<goat_memory>` gathered under a memory policy that no longer holds (memory turned off,
    /// the thread's ceiling changed): it takes no further turn, because some engines send the
    /// session's instructions again with every turn (Codex: turn/start additionalContext).
    /// Callers stop it and start a fresh session without that memory (resuming the same
    /// conversation); like a bot rotation, this stops it whatever else it still holds.
    fn session_memory_withdrawn(&self) -> bool {
        self.session.as_ref().is_some_and(|s| {
            s.frozen_l1.is_some()
                && s.memory_policy.is_none_or(|(generation, ceiling)| {
                    !memory_send_allowed(&self.host, &self.id, generation, ceiling)
                })
        })
    }

    /// P0-01.8 (v1 #3973; [crate::core::memory_withdraw]): the live session carries withdrawn
    /// memory ([Self::session_memory_withdrawn]) and the engine may keep a copy of it outside the
    /// host's gated writes (OpenCode 2's server-side instructions entry): replace that copy with
    /// the instructions built without memory, once per session. The call runs on its own task,
    /// bounded, so this actor and every other session go on meanwhile; on an error or no answer
    /// in time the session is stopped ([Msg::MemoryWithdrawalFailed]). The session is restarted
    /// before its next turn either way.
    fn withdraw_session_memory(&mut self) {
        if !self.session_memory_withdrawn() {
            return;
        }
        let Some(live) = self.session.as_mut() else {
            return;
        };
        if live.memory_withdrawal.is_some() {
            return;
        }
        let (ended_tx, ended) = tokio::sync::watch::channel(false);
        let host_stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        live.memory_withdrawal = Some(SessionWithdrawal {
            ended,
            host_stopped: host_stopped.clone(),
        });
        let (session, replacement, pgen) = (
            live.session.clone(),
            live.memory_free_instructions.clone(),
            live.pgen,
        );
        let (host, thread, tx) = (self.host.clone(), self.id.clone(), self.tx.clone());
        let withdrawals = &self.host.inner.memory_withdrawals;
        let bound = withdrawals.bound();
        withdrawals.begin(&thread, pgen);
        tokio::spawn(async move {
            let failure =
                match tokio::time::timeout(bound, session.withdraw_memory(replacement)).await {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error.to_string()),
                    Err(_) => Some(format!("no answer within {} ms", bound.as_millis())),
                };
            // Review R1 P3: a failure that follows the host's own shutdown of the session (sent
            // only once a stop gave up waiting for this call) is that stop's doing, not the
            // engine's: not counted.
            let cut_by_stop =
                failure.is_some() && host_stopped.load(std::sync::atomic::Ordering::SeqCst);
            host.inner
                .memory_withdrawals
                .ended(&thread, pgen, failure.is_none() || cut_by_stop);
            let _ = ended_tx.send(true);
            match failure {
                Some(why) if cut_by_stop => tracing::info!(
                    thread = %thread,
                    why,
                    "the memory withdrawal ended with the host's stop of the engine session"
                ),
                Some(why) => {
                    tracing::warn!(
                        thread = %thread,
                        why,
                        "could not withdraw memory from the engine session"
                    );
                    // Stops the session if it is still the live one.
                    let _ = tx.send(Msg::MemoryWithdrawalFailed { pgen });
                }
                None => {}
            }
        });
    }

    /// P0-01.8 (review R1 P2-1): a session whose memory is withdrawn is about to stop. A stop
    /// (the restart before the next turn, a refused turn, idle, delete, ...) can reach this actor
    /// before [Msg::WithdrawMemory], and the engine's shutdown cancels a withdrawal still in
    /// flight (OpenCode 2 aborts its entry write), leaving an external server's copy with the
    /// memory. So: start the withdrawal if none was asked for this session, and wait for its
    /// verdict (bounded by [crate::core::memory_withdraw::MemoryWithdrawals::bound], which the
    /// call itself also obeys) before the caller sends the shutdown. An error or timeout is
    /// counted failed by the call and the stop goes on.
    async fn withdraw_before_stop(&mut self) {
        if !self.session_memory_withdrawn() {
            return;
        }
        self.withdraw_session_memory();
        let Some(SessionWithdrawal {
            ended,
            host_stopped,
        }) = self
            .session
            .as_ref()
            .and_then(|s| s.memory_withdrawal.clone())
        else {
            return;
        };
        let mut ended = ended;
        // The call answers within the bound; the margin only covers a call task that never got
        // to run. A wait that ends there marks the stop as the cause of any later failure.
        let wait = self.host.inner.memory_withdrawals.bound() + std::time::Duration::from_secs(1);
        if tokio::time::timeout(wait, ended.wait_for(|ended| *ended))
            .await
            .is_err()
        {
            host_stopped.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn stale_session_restartable(&mut self) -> bool {
        let Some(s) = &self.session else {
            return false;
        };
        if s.session.program_status() != ProgramStatus::Stale {
            return false;
        }
        self.prune_ended_subagents();
        self.session_requests.is_empty()
            && !self.session_signins.iter().any(|id| self.is_open(id))
            && !self.preserved_signins.iter().any(|id| self.is_open(id))
            && self.live_subagents.is_empty()
            && self.continuations.is_empty()
    }

    #[inline(never)]
    fn stop_session<'a>(&'a mut self, why: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(self.stop_session_inner(why))
    }

    async fn stop_session_inner(&mut self, why: &str) {
        // P0-01.8: withdrawn memory leaves the engine's copy before the engine stops.
        self.withdraw_before_stop().await;
        // Last chance for declines that failed earlier; the session ends after this.
        self.retry_undeclined_signin_keys().await;
        if let Some(s) = &self.session {
            let mut declined: Vec<&String> = Vec::new();
            for (id, key) in &self.signin_keys {
                // Each key is declined once; the engine's error text can name it, so it is not
                // logged.
                if declined.contains(&key) || self.settled_signin_keys.contains(key) {
                    continue;
                }
                declined.push(key);
                if self.is_open(id)
                    && s.session
                        .answer_request(
                            key,
                            RequestAnswer {
                                outcome: RequestOutcome::Decline,
                                text: None,
                                answers: None,
                            },
                        )
                        .await
                        .is_err()
                {
                    tracing::warn!(thread = %self.id, "failed to decline a sign-in before stopping the engine");
                }
            }
            tracing::info!(thread = %self.id, why, "stopping engine process");
            s.session.shutdown().await;
        }
        self.drop_session();
        // Events from the stopped process are ignored from here on.
        self.pgen += 1;
        let pgen = self.pgen;
        self.host.runtime_update(&self.id, |rt| {
            rt.session_alive = false;
            rt.process_generation = pgen;
        });
    }
}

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
mod first_report_tests {
    #[test]
    fn a_refusal_is_reported_once_until_it_changes() {
        let mut last = None;
        assert!(super::first_report(&mut last, ("cursor", "provider off")));
        assert!(!super::first_report(&mut last, ("cursor", "provider off")));
        assert!(super::first_report(&mut last, ("cursor", "model gone")));
        assert!(!super::first_report(&mut last, ("cursor", "model gone")));
        last = None;
        assert!(super::first_report(&mut last, ("cursor", "model gone")));
    }
}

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
        let fence = host.inner.memory.send_fence_read().await;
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
        host.inner.memory.policy_generation_for(thread) == generation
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
    let memory = &host.inner.memory;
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
pub(crate) fn resolve_thread_scratch_dir(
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
mod authored_input_tests {
    use super::*;

    fn queued(source: InputSource, text: &str) -> QueuedInput {
        QueuedInput {
            input_id: "input".into(),
            text: text.into(),
            mode: InputMode::Followup,
            source,
            attachments: vec![],
            context_records: vec![],
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            model_override: None,
        }
    }

    #[test]
    fn authored_text_excludes_reference_context_and_untrusted_inputs() {
        let user = queued(InputSource::User, "Question $chosen");
        let system = queued(InputSource::System, "Wake $untrusted");
        let child = queued(
            InputSource::Child {
                thread_id: "child".into(),
            },
            "Report $child",
        );
        let mut inputs = [
            crate::core::side_chat::queued_engine_input(
                &user,
                "<parent_thread>Question $chosen</parent_thread>\n",
            ),
            crate::core::side_chat::queued_engine_input(&system, ""),
            crate::core::side_chat::queued_engine_input(&child, ""),
        ];
        assert_eq!(inputs[0].authored_text.as_deref(), Some("Question $chosen"));
        assert_eq!(inputs[1].authored_text, None);
        assert_eq!(inputs[2].authored_text, None);
        // Subsequent injected or appended content cannot change the captured original.
        inputs[0]
            .text
            .push_str("\n<goat_skill>$injected</goat_skill>");
        assert_eq!(inputs[0].authored_text.as_deref(), Some("Question $chosen"));
        assert_eq!(
            inputs[0]
                .verified_authored_range()
                .unwrap()
                .map(|r| &inputs[0].text[r]),
            Some("Question $chosen")
        );
    }

    #[test]
    fn batched_unicode_ranges_ignore_duplicate_injected_suffix() {
        let one = queued(InputSource::User, "한글 $review");
        let two = queued(InputSource::User, "둘 $finish");
        let mut inputs = [
            crate::core::side_chat::queued_engine_input(&one, "한글 $review\n"),
            crate::core::side_chat::queued_engine_input(&two, "둘 $finish\n"),
        ];
        inputs[0].text.push_str("\n한글 $review");
        inputs[1].text.push_str("\n둘 $finish");
        for (input, expected) in inputs.iter().zip(["한글 $review", "둘 $finish"]) {
            let range = input.verified_authored_range().unwrap().unwrap();
            assert_eq!(&input.text[range.clone()], expected);
            assert!(range.end < input.text.len());
        }
    }

    #[test]
    fn unmapped_source_disables_native_dispatch_without_discarding_the_prompt() {
        let original = queued(InputSource::User, "ordinary $review");
        let mut input = crate::core::side_chat::queued_engine_input(&original, "context\n");
        let prompt = input.text.clone();
        input.source_range = Some(0..7);
        let (range, can_dispatch) = prepare_turn_source(&mut input, &original.text);
        assert_eq!(range, None);
        assert!(!can_dispatch);
        assert_eq!(input.text, prompt);
        assert_eq!(input.verified_authored_range(), Ok(None));
    }
}

#[cfg(test)]
mod preparation_fence_tests {
    use super::*;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use crate::worktree::prepare::{CreatedCheckout, PreparationFailure, Prepared};
    use goat2_contracts::{
        PreparationFailureReason, ThreadCreated, ThreadKind, ThreadWorkspace, WorktreePreparation,
    };
    use std::sync::Arc;

    async fn host_with_thread(dir: &std::path::Path, id: &ThreadId) -> Host {
        let (store, _) = LaneAStore::open(dir).unwrap();
        let fixture: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        store
            .create(
                id,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "preparation".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: fixture.engine,
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        let host = Host::open(
            HostOptions::new(dir.to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host
    }

    fn preparing_workspace(dir: &std::path::Path) -> ThreadWorkspace {
        let strategy = serde_json::from_value(serde_json::json!({
            "type": "worktree", "baseRef": "main"
        }))
        .unwrap();
        let mut workspace = crate::worktree::prepare::initial_workspace(dir, &strategy);
        workspace.preparation = Some(WorktreePreparation::Preparing);
        workspace
    }

    /// Puts the actor in a running preparation attempt (generation 1) without starting a task.
    async fn begin_attempt(actor: &mpsc::UnboundedSender<Msg>, workspace: ThreadWorkspace) {
        let (tx, rx) = oneshot::channel();
        actor
            .send(Msg::InspectPreparation(Box::new(move |actor| {
                actor
                    .append(vec![crate::worktree::wiring::workspace_changed(workspace)])
                    .unwrap();
                actor.preparing = true;
                actor.preparation_gen = 1;
                actor.preparation_cancel = Some(tokio::sync::watch::channel(false).0);
                tx.send(()).unwrap();
            })))
            .unwrap();
        rx.await.unwrap();
    }

    async fn stop(actor: &mpsc::UnboundedSender<Msg>) {
        let (tx, rx) = oneshot::channel();
        actor
            .send(Msg::Stop {
                hold: true,
                reply: Some(tx),
            })
            .unwrap();
        rx.await.unwrap().unwrap();
    }

    fn card_workspace(actor: &Actor) -> ThreadWorkspace {
        actor
            .host
            .inner
            .store
            .card(&actor.id)
            .unwrap()
            .workspace
            .unwrap()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelled_attempt_cannot_overwrite_retry() {
        let dir = tempfile::tempdir().unwrap();
        let id = ThreadId::new("preparation-generation");
        let host = host_with_thread(dir.path(), &id).await;
        let actor = host.actor(&id).unwrap();
        begin_attempt(&actor, preparing_workspace(dir.path())).await;
        stop(&actor).await;
        actor
            .send(Msg::Prepared(
                1,
                Err(PreparationFailure {
                    error: "stopped".into(),
                    can_retry: true,
                    reason: PreparationFailureReason::SetupScript,
                    log: None,
                    created: None,
                    setup_script_approval: None,
                }),
            ))
            .unwrap();
        let (retry_tx, retry_rx) = oneshot::channel();
        actor
            .send(Msg::RetryPreparation(false, None, retry_tx))
            .unwrap();
        // The retry runs as generation 2. Its task cannot run before this mailbox yields on the
        // current-thread runtime, so the messages below reach the actor first.
        actor
            .send(Msg::InspectPreparation(Box::new(|actor| {
                assert!(actor.preparation_blocks());
                assert_eq!(actor.preparation_gen, 2);
            })))
            .unwrap();
        let current = CreatedCheckout {
            path: "/new/checkout".into(),
            branch: "new-branch".into(),
        };
        actor
            .send(Msg::PreparationCreated(2, current.clone()))
            .unwrap();
        let stale = CreatedCheckout {
            path: "/old/checkout".into(),
            branch: "old-branch".into(),
        };
        actor
            .send(Msg::PreparationCreated(1, stale.clone()))
            .unwrap();
        let (created_tx, created_rx) = oneshot::channel();
        actor
            .send(Msg::InspectPreparation(Box::new(move |actor| {
                created_tx.send(card_workspace(actor)).unwrap();
            })))
            .unwrap();
        let mut old_workspace = preparing_workspace(dir.path());
        old_workspace.preparation = Some(WorktreePreparation::Ready);
        old_workspace.worktree_path = Some(stale.path);
        old_workspace.branch = Some(stale.branch);
        actor
            .send(Msg::Prepared(
                1,
                Ok(Prepared {
                    started_from_origin: false,
                    workspace: old_workspace,
                }),
            ))
            .unwrap();
        let (done_tx, done_rx) = oneshot::channel();
        actor
            .send(Msg::InspectPreparation(Box::new(move |actor| {
                let registered = actor
                    .host
                    .inner
                    .preparations
                    .lock()
                    .unwrap()
                    .contains_key(&actor.id);
                done_tx
                    .send((
                        card_workspace(actor),
                        actor.preparing,
                        actor.preparation_cancel.is_some(),
                        registered,
                    ))
                    .unwrap();
            })))
            .unwrap();
        retry_rx.await.unwrap().unwrap();
        let created = created_rx.await.unwrap();
        assert_eq!(created.preparation, Some(WorktreePreparation::Preparing));
        assert_eq!(
            created.worktree_path.as_deref(),
            Some(current.path.as_str())
        );
        assert_eq!(created.branch.as_deref(), Some(current.branch.as_str()));
        // The stale attempt's late success changed nothing: generation 2 still runs.
        let (after_stale, preparing, cancellation, registered) = done_rx.await.unwrap();
        assert_eq!(after_stale, created);
        assert!(preparing && cancellation && registered);
        host.shutdown().await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn stop_after_async_setup_handoff_keeps_workspace_ready() {
        let dir = tempfile::tempdir().unwrap();
        let id = ThreadId::new("preparation-handoff");
        let host = host_with_thread(dir.path(), &id).await;
        let actor = host.actor(&id).unwrap();
        let workspace = preparing_workspace(dir.path());
        let mut ready = workspace.clone();
        ready.preparation = Some(WorktreePreparation::Ready);
        ready.worktree_path = Some("/checkout".into());
        ready.branch = Some("branch".into());
        begin_attempt(&actor, workspace).await;
        stop(&actor).await;
        actor
            .send(Msg::Prepared(
                1,
                Ok(Prepared {
                    workspace: ready,
                    started_from_origin: false,
                }),
            ))
            .unwrap();
        let (done_tx, done_rx) = oneshot::channel();
        actor
            .send(Msg::InspectPreparation(Box::new(move |actor| {
                done_tx
                    .send((
                        card_workspace(actor).preparation,
                        actor.preparing,
                        actor.held,
                    ))
                    .unwrap();
            })))
            .unwrap();
        assert_eq!(
            done_rx.await.unwrap(),
            (Some(WorktreePreparation::Ready), false, true)
        );
        host.shutdown().await;
    }

    /// Records a preparing workspace on the card the way a start stages it (its strategy is
    /// known to this process), without queueing any input or starting a preparation.
    async fn stage_preparing(
        host: &Host,
        actor: &mpsc::UnboundedSender<Msg>,
        dir: &std::path::Path,
    ) {
        let workspace = preparing_workspace(dir);
        let strategy = crate::worktree::prepare::strategy_of(&workspace).unwrap();
        let (tx, rx) = oneshot::channel();
        let staged = workspace.clone();
        actor
            .send(Msg::InspectPreparation(Box::new(move |actor| {
                actor
                    .host
                    .inner
                    .workspace_strategies
                    .lock()
                    .unwrap()
                    .insert(actor.id.clone(), strategy);
                actor
                    .append(vec![crate::worktree::wiring::workspace_changed(staged)])
                    .unwrap();
                tx.send(()).unwrap();
            })))
            .unwrap();
        rx.await.unwrap();
        let _ = host;
    }

    /// The card's preparation state once it is no longer `preparing`, polled for up to 10 s.
    async fn settled_preparation(host: &Host, id: &ThreadId) -> Option<WorktreePreparation> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let preparation = host
                .inner
                .store
                .card(id)
                .and_then(|c| c.workspace)
                .and_then(|w| w.preparation);
            if preparation != Some(WorktreePreparation::Preparing)
                || tokio::time::Instant::now() >= deadline
            {
                return preparation;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// P0-03.3: a preparation task that panics settles as a failed preparation with Retry (it
    /// used to leave the card `preparing` and the actor waiting for a result that never came).
    #[tokio::test(flavor = "current_thread")]
    async fn a_panicking_preparation_settles_failed_with_retry() {
        let dir = tempfile::tempdir().unwrap();
        let id = ThreadId::new("preparation-panic");
        let host = host_with_thread(dir.path(), &id).await;
        let actor = host.actor(&id).unwrap();
        stage_preparing(&host, &actor, dir.path()).await;
        PANIC_PREPARATION.lock().unwrap().insert(id.clone());
        let (tx, rx) = oneshot::channel();
        let workspace = preparing_workspace(dir.path());
        actor
            .send(Msg::InspectPreparation(Box::new(move |actor| {
                actor.start_preparation(&workspace);
                tx.send(()).unwrap();
            })))
            .unwrap();
        rx.await.unwrap();
        let settled = settled_preparation(&host, &id).await;
        assert_eq!(settled, Some(WorktreePreparation::Failed), "{settled:?}");
        let (done_tx, done_rx) = oneshot::channel();
        actor
            .send(Msg::InspectPreparation(Box::new(move |actor| {
                let registered = actor
                    .host
                    .inner
                    .preparations
                    .lock()
                    .unwrap()
                    .contains_key(&actor.id);
                done_tx.send((actor.preparing, registered)).unwrap();
            })))
            .unwrap();
        let (preparing, registered) = done_rx.await.unwrap();
        assert!(!preparing && !registered, "{preparing} {registered}");
        host.shutdown().await;
    }
}

#[cfg(test)]
mod native_subagent_limit_tests {
    use super::native_subagent_limit;
    use goat2_contracts::ThreadKind;

    /// v1 goatclaw maxLanes as nativeSubagentLimit (goatSessionConfig.ts:10-26 @ 916b5ccc1b2), as
    /// v1 with goatclaw on: a person's thread its child budget, a worker v1's worker profile (3,
    /// permissionProfiles.ts:43), a bot thread (v1 bot session 0) and an unknown kind none.
    #[test]
    fn the_limit_follows_v1s_profiles() {
        assert_eq!(native_subagent_limit(&ThreadKind::User, 4), 4);
        assert_eq!(native_subagent_limit(&ThreadKind::Worker, 4), 3);
        assert_eq!(native_subagent_limit(&ThreadKind::Bot, 4), 0);
        assert_eq!(
            native_subagent_limit(&ThreadKind::Unknown("team".into()), 4),
            0
        );
    }
}

#[cfg(test)]
mod fork_guard_tests {
    use super::*;
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use std::sync::Arc;
    use std::time::Duration;

    fn queued_plan_fixture(starts_run: bool) -> (tempfile::TempDir, Host, FakeEngine, ThreadId) {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let id = ThreadId::new("probe-pending-plan");
        let fixture: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        let mut engine = fixture.engine;
        engine.provider_instance_id = "codex".into();
        engine.model_selection.instance_id = "codex".into();
        engine.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Plan);
        engine.cwd = "/tmp".into();
        store
            .create(
                &id,
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "plan".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        store
            .append(
                &id,
                vec![LogEvent::InputAccepted(InputAccepted {
                    input_id: InputId::new("pending"),
                    from: InputSource::User,
                    mode: InputMode::Followup,
                    text: "queued".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: "pending".into(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run,
                    model_override: None,
                })],
            )
            .unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
            "installed":true,"version":"1","status":"ready",
            "auth":{"status":"authenticated"},"models":[],"checkedAt":"2026-12-02T00:00:00Z"
        }))
        .unwrap()));
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
        opts.plan_mode_enabled = true;
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        (dir, host, fake, id)
    }

    async fn wait_for_probe(fake: &FakeEngine) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("probe started");
    }

    #[tokio::test]
    async fn queued_start_probes_unknown_plan_support_before_admission() {
        for supported in [true, false] {
            let (_dir, host, fake, id) = queued_plan_fixture(false);
            fake.set_supports_plan_mode(supported);
            host.set_queue_held(&id, true);
            host.start(&[]).await.unwrap();
            let result = host.start_queued_input(&id, &InputId::new("pending")).await;
            assert!(fake.probes() > 0, "unknown support must be probed");
            if supported {
                assert!(result.is_ok(), "supported Plan was refused: {result:?}");
            } else {
                let refusal = result.unwrap_err();
                assert_eq!(refusal.code, Reason::NotAllowed);
                assert!(refusal.message.contains("plan_mode_unsupported"));
                assert!(!fake.calls().iter().any(|c| matches!(c, crate::engine::fake::FakeCall::Turn { thread_id, .. } if thread_id == &id)));
            }
            host.shutdown().await;
        }
    }

    #[tokio::test]
    async fn queued_start_rechecks_cancel_after_probe_without_blocking_actor() {
        let (_dir, host, fake, id) = queued_plan_fixture(false);
        host.set_queue_held(&id, true);
        host.start(&[]).await.unwrap();
        let stop = serde_json::json!({"type":"stop_thread","reqId":"r","clientRequestId":"stop","threadId":id});
        host.command(serde_json::from_value(stop).unwrap())
            .await
            .unwrap();
        let hold = fake.hold_probes();
        let pending_host = host.clone();
        let pending_id = id.clone();
        let start = tokio::spawn(async move {
            pending_host
                .start_queued_input(&pending_id, &InputId::new("pending"))
                .await
        });
        wait_for_probe(&fake).await;
        let cancel = serde_json::json!({"type":"cancel_queued","reqId":"r","clientRequestId":"cancel","threadId":id,"inputId":"pending"});
        tokio::time::timeout(
            Duration::from_secs(3),
            host.command(serde_json::from_value(cancel).unwrap()),
        )
        .await
        .expect("cancel progresses while probe is held")
        .unwrap();
        hold.release();
        let refusal = tokio::time::timeout(Duration::from_secs(10), start)
            .await
            .expect("start completes")
            .unwrap()
            .unwrap_err();
        // An empty queue no longer retains its persisted Stop hold.
        assert_eq!(refusal.code, Reason::ThreadRunning);
        assert!(!fake.calls().iter().any(|c| matches!(c, crate::engine::fake::FakeCall::Turn { thread_id, .. } if thread_id == &id)));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn held_plan_probe_leaves_actor_and_command_lock_available() {
        let (_dir, host, fake, id) = queued_plan_fixture(true);
        let hold = fake.hold_probes();
        host.start(&[]).await.unwrap();
        wait_for_probe(&fake).await;
        let stop = serde_json::json!({"type":"stop_thread","reqId":"r","clientRequestId":"stop-held","threadId":id});
        tokio::time::timeout(
            Duration::from_secs(2),
            host.command(serde_json::from_value(stop).unwrap()),
        )
        .await
        .expect("actor-mediated stop progresses during probe")
        .unwrap();
        let other = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"other","kind":"user","modelSelection":{"instanceId":"codex","model":"m"}});
        tokio::time::timeout(
            Duration::from_secs(2),
            host.command(serde_json::from_value(other).unwrap()),
        )
        .await
        .expect("unrelated command progresses during probe")
        .unwrap();
        hold.release();
        host.shutdown().await;
    }

    #[tokio::test]
    async fn plan_probe_revalidates_thread_configuration_before_start() {
        let (_dir, host, fake, id) = queued_plan_fixture(true);
        let hold = fake.hold_probes();
        host.start(&[]).await.unwrap();
        wait_for_probe(&fake).await;
        let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"change-held","threadId":id,"interactionMode":"default"});
        tokio::time::timeout(
            Duration::from_secs(2),
            host.command(serde_json::from_value(change).unwrap()),
        )
        .await
        .expect("configuration change progresses during probe")
        .unwrap();
        hold.release();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let lines = host.inner.store.read_after(&id, 0).unwrap();
                if lines.iter().any(|line| matches!(&line.event, LogEvent::RunFinished(f) if f.reason.as_deref().is_some_and(|e| e.contains("configuration changed")))) { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("stale probe result rejected");
        assert!(!fake.calls().iter().any(|c| matches!(c, crate::engine::fake::FakeCall::Turn { thread_id, .. } if thread_id == &id)));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn persisted_unsupported_plan_refuses_before_engine_and_default_recovers() {
        use crate::engine::{EngineFactory, fake::FakeCall};
        use goat2_contracts::{
            ClientFrame, ProviderInteractionMode, ProviderProbeResult, RuntimeMode,
        };
        use std::collections::BTreeMap;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let fixture: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        let mut ids = Vec::new();
        for (name, provider, legacy) in [
            ("cursor", "cursor", false),
            ("codex", "codex", false),
            ("legacy", "cursor", true),
        ] {
            let id = ThreadId::new(format!("persisted-plan-{name}"));
            let mut engine = fixture.engine.clone();
            engine.provider_instance_id = provider.into();
            engine.model_selection.instance_id = provider.into();
            engine.model_selection.options = legacy.then(|| {
                vec![goat2_contracts::ProviderOptionSelection {
                    id: "interactionMode".into(),
                    value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".into()),
                }]
            });
            engine.interaction_mode = (!legacy).then_some(ProviderInteractionMode::Plan);
            engine.cwd = "/tmp".into();
            store
                .create(
                    &id,
                    goat2_contracts::ThreadCreated {
                        capability_ceiling: None,
                        kind: ThreadKind::User,
                        title: format!("stored {provider}"),
                        project_id: None,
                        bot_id: None,
                        parent: None,
                        launched_by: None,
                        side_chat_of: None,
                        forked_from: None,
                        engine_ref: None,
                        workspace: None,
                        client_request_id: None,
                        request_hash: None,
                        engine,
                        follow_up_mode: goat2_contracts::FollowUpMode::Followup,
                        bot_work_kind: None,
                    },
                )
                .unwrap();
            ids.push(id);
        }
        store
            .append(
                &ids[2],
                vec![LogEvent::InputAccepted(InputAccepted {
                    input_id: InputId::new("persisted-queued"),
                    from: InputSource::User,
                    mode: InputMode::Followup,
                    text: "queued before restart".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: "persisted-queued".into(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: true,
                    model_override: None,
                })],
            )
            .unwrap();
        store
            .append(
                &ids[1],
                vec![LogEvent::InputAccepted(InputAccepted {
                    input_id: InputId::new("persisted-codex-plan"),
                    from: InputSource::User,
                    mode: InputMode::Followup,
                    text: "queued Codex Plan before restart".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: "persisted-codex-plan".into(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: true,
                    model_override: None,
                })],
            )
            .unwrap();
        drop(store);
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
            "installed":true, "version":"1", "status":"ready", "auth":{"status":"authenticated"},
            "models":[], "checkedAt":"2026-12-02T00:00:00Z"
        }))
        .unwrap();
        let cursor = FakeEngine::new(FakeScript::default());
        cursor.set_probe(Ok(probe.clone()));
        cursor.set_supports_plan_mode(true);
        let codex = FakeEngine::new(FakeScript::default());
        codex.set_probe(Ok(probe));
        codex.set_supports_plan_mode(true);
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [
            (
                "cursor".into(),
                Arc::new(cursor.clone()) as Arc<dyn EngineFactory>,
            ),
            (
                "codex".into(),
                Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
            ),
        ]
        .into();
        let host = Host::open_with_factories(
            HostOptions {
                plan_mode_enabled: true,
                ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
            },
            store.clone(),
            factories,
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !codex.calls().iter().any(
                |call| matches!(call, FakeCall::Turn { thread_id, input_ids, .. } if thread_id == &ids[1] && input_ids.iter().any(|id| id == "persisted-codex-plan")),
            ) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("queued Codex Plan reaches the engine without a provider refresh");
        let legacy_failure = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let lines = store.read_after(&ids[2], 0).unwrap();
                if let Some(reason) = lines.iter().find_map(|line| match &line.event {
                    LogEvent::RunFinished(run) if run.outcome == RunOutcome::Failed => {
                        run.reason.clone()
                    }
                    _ => None,
                }) {
                    break reason;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("queued legacy Plan run is refused");
        assert!(
            legacy_failure.starts_with("plan_mode_unsupported:")
                && legacy_failure.contains("cursor"),
            "{legacy_failure}"
        );
        assert_eq!(store.card(&ids[2]).unwrap().engine.interaction_mode, None);
        assert!(crate::core::is_plan_mode_card(
            &store.card(&ids[2]).unwrap()
        ));
        assert!(
            store
                .fold(&ids[2])
                .unwrap()
                .open_requests
                .iter()
                .any(|request| request.kind == RequestKind::Resend)
        );
        assert!(!cursor.calls().iter().any(|call| matches!(call, FakeCall::Start { thread_id, .. } | FakeCall::Turn { thread_id, .. } if thread_id == &ids[2])));
        let send = |id: ThreadId, key: &str| ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            thread_id: id,
            text: "work".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        };
        let refusal = host
            .command(send(ids[0].clone(), "cursor-plan-input"))
            .await
            .unwrap_err();
        assert_eq!(refusal.reason, "not_allowed");
        assert_eq!(refusal.code, Reason::NotAllowed.code());
        assert!(refusal.message.contains("cursor"), "{refusal:?}");
        assert_eq!(
            store.card(&ids[0]).unwrap().engine.interaction_mode,
            Some(ProviderInteractionMode::Plan)
        );
        assert!(!cursor.calls().iter().any(|call| matches!(call, FakeCall::Start { thread_id, .. } | FakeCall::Turn { thread_id, .. } if thread_id == &ids[0])));
        host.command(ClientFrame::ChangeThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "cursor-default".into(),
            thread_id: ids[0].clone(),
            model_selection: None,
            runtime_mode: Some(RuntimeMode::FullAccess),
            interaction_mode: Some(ProviderInteractionMode::Default),
            follow_up_mode: None,
        })
        .await
        .unwrap();
        host.command(send(ids[0].clone(), "cursor-default-input"))
            .await
            .unwrap();
        host.command(send(ids[1].clone(), "codex-plan-input"))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let cursor_started = cursor.calls().iter().any(
                    |call| matches!(call, FakeCall::Turn {thread_id,..} if thread_id == &ids[0]),
                );
                let codex_started = codex.calls().iter().any(
                    |call| matches!(call, FakeCall::Turn {thread_id,..} if thread_id == &ids[1]),
                );
                if cursor_started && codex_started {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("Default cursor and supported Plan codex start");
        assert_eq!(
            store.card(&ids[0]).unwrap().engine.interaction_mode,
            Some(ProviderInteractionMode::Default)
        );
        assert_eq!(
            store.card(&ids[1]).unwrap().engine.interaction_mode,
            Some(ProviderInteractionMode::Plan)
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn merge_back_input_persists_metadata_and_keeps_stop_hold() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let id = ThreadId::new("merge-back-actor");
        let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        store
            .create(
                &id,
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: goat2_contracts::ThreadKind::User,
                    title: "merge target".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: card.engine,
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        let host = Host::open(
            options,
            store.clone(),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let actor = host.actor(&id).unwrap();
        let (reply, received) = oneshot::channel();
        actor
            .send(Msg::Stop {
                hold: true,
                reply: Some(reply),
            })
            .unwrap();
        received.await.unwrap().unwrap();
        let source = MergeBackSource {
            thread_id: ThreadId::new("merge-source"),
            epoch: goat2_contracts::Epoch::new("123e4567-e89b-42d3-a456-426614174000"),
            seq: 42,
            run_id: None,
        };
        let hash = "a".repeat(64);
        let boundary = store.recovery_boundary(&id).unwrap();
        store
            .append(
                &id,
                vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        archived_at: Some(Some("2026-11-29T00:00:00Z".into())),
                        ..Default::default()
                    },
                ))],
            )
            .unwrap();
        let before = store.read_after(&id, 0).unwrap().len();
        let (reply, received) = oneshot::channel();
        actor
            .send(Msg::Input(
                NewInput {
                    caller_run: None,
                    from: InputSource::System,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: "merged result".into(),
                    attachments: vec![],
                    context_records: vec![],
                    mode: Some(InputMode::Followup),
                    client_request_id: "archived-merge-input".into(),
                    kind: Some(InputKind::MergeBack),
                    source: Some(source.clone()),
                    request_hash: Some(hash.clone()),
                    target_boundary: Some(boundary.clone()),
                    model_override: None,
                },
                reply,
            ))
            .unwrap();
        assert!(received.await.unwrap().is_err());
        assert_eq!(store.read_after(&id, 0).unwrap().len(), before);
        store
            .append(
                &id,
                vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        archived_at: Some(None),
                        ..Default::default()
                    },
                ))],
            )
            .unwrap();
        let (reply, received) = oneshot::channel();
        actor
            .send(Msg::Input(
                NewInput {
                    caller_run: None,
                    from: InputSource::System,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: "merged result".into(),
                    attachments: vec![],
                    context_records: vec![],
                    mode: Some(InputMode::Followup),
                    client_request_id: "merge-input".into(),
                    kind: Some(InputKind::MergeBack),
                    source: Some(source.clone()),
                    request_hash: Some(hash.clone()),
                    target_boundary: Some(boundary),
                    model_override: None,
                },
                reply,
            ))
            .unwrap();
        received.await.unwrap().unwrap();
        let lines = store.read_after(&id, 0).unwrap();
        let accepted = lines
            .iter()
            .find_map(|line| match &line.event {
                LogEvent::InputAccepted(input) if input.client_request_id == "merge-input" => {
                    Some(input)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(accepted.kind, Some(InputKind::MergeBack));
        assert_eq!(accepted.source, Some(source));
        assert_eq!(accepted.request_hash.as_deref(), Some(hash.as_str()));
        assert_eq!(accepted.from, InputSource::System);
        assert_eq!(accepted.mode, InputMode::Followup);
        assert!(!accepted.starts_run);
        assert_eq!(store.fold(&id).unwrap().queued_inputs.len(), 1);
        assert!(fake.turn_attempts().is_empty());

        let (reply, received) = oneshot::channel();
        actor
            .send(Msg::Input(
                NewInput {
                    caller_run: None,
                    from: InputSource::System,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: "normal send".into(),
                    attachments: vec![],
                    context_records: vec![],
                    mode: Some(InputMode::Followup),
                    client_request_id: "normal-input".into(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    model_override: None,
                },
                reply,
            ))
            .unwrap();
        received.await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !fake.turn_attempts().iter().any(|(thread, _)| thread == &id) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("ordinary system input releases the Stop hold");
        host.shutdown().await;
    }

    #[tokio::test]
    async fn fork_guard_cancellation_after_mailbox_insertion_releases_same_hold() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let source = goat2_contracts::EngineRef {
            driver: goat2_contracts::EngineDriver::Codex,
            id: "source".into(),
        };
        let task = tokio::spawn(acquire_fork_head(tx, source, 7));
        let (id, reply) = match rx.recv().await.unwrap() {
            Msg::AcquireForkHead {
                id,
                expected_seq,
                reply,
                ..
            } => {
                assert_eq!(expected_seq, 7);
                (id, reply)
            }
            other => panic!("expected acquire, got {other:?}"),
        };
        let mut holds = std::collections::HashSet::new();
        assert!(holds.insert(id.clone()));
        task.abort();
        assert!(task.await.err().unwrap().is_cancelled());
        assert!(reply.send(Ok(())).is_err());
        match rx.recv().await.unwrap() {
            Msg::ReleaseForkHead { id: released } => {
                assert_eq!(released, id);
                assert!(holds.remove(&released));
            }
            other => panic!("expected release, got {other:?}"),
        }
        assert!(holds.is_empty());
    }

    #[tokio::test]
    async fn fork_head_failed_reply_releases_real_actor_hold() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let source = ThreadId::new("fork-failed-reply-source");
        let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        let engine_ref = goat2_contracts::EngineRef {
            driver: goat2_contracts::EngineDriver::Codex,
            id: "fork-failed-reply-native".into(),
        };
        store
            .create(
                &source,
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: goat2_contracts::ThreadKind::User,
                    title: "source".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: Some(engine_ref),
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: card.engine,
                    follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        let host = Host::open(
            options,
            store,
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let actor = host.actor(&source).unwrap();
        let expected_engine_ref = host.store().card(&source).unwrap().engine_ref.unwrap();
        let expected_seq = host.store().last_seq(&source).unwrap();

        // Establish that these exact source values pass the actor's acquisition checks.
        let (reply, received) = oneshot::channel();
        actor
            .send(Msg::AcquireForkHead {
                id: "control-hold".into(),
                expected_engine_ref: expected_engine_ref.clone(),
                expected_seq,
                reply,
            })
            .unwrap();
        received.await.unwrap().unwrap();
        actor
            .send(Msg::ReleaseForkHead {
                id: "control-hold".into(),
            })
            .unwrap();

        let (reply, received) = oneshot::channel();
        drop(received);
        actor
            .send(Msg::AcquireForkHead {
                id: "failed-reply-hold".into(),
                expected_engine_ref,
                expected_seq,
                reply,
            })
            .unwrap();
        host.command(goat2_contracts::ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "fork-failed-reply-req".into(),
            client_request_id: "fork-failed-reply-input".into(),
            thread_id: source.clone(),
            text: "start after failed reply".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !fake.turn_attempts().iter().any(|(id, _)| id == &source) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("source must start after failed acquisition reply");
        host.shutdown().await;
    }
}

#[cfg(test)]
mod external_mcp_session_tests {
    use super::*;
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::engine::{ExternalMcpTransport, ResolvedExternalMcpServer};
    use crate::secrets::{ReferenceReader, SecretValue};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{McpSecretInput, McpServerInput, SecretReference};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::Duration;

    struct StaticRefReader {
        provider: String,
        reference: String,
        value: String,
    }

    async fn revocation_host() -> (
        tempfile::TempDir,
        Host,
        FakeEngine,
        goat2_contracts::BotProfile,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.inner.memory.update_settings(false, false);
        host.inner
            .mcp_servers
            .as_ref()
            .unwrap()
            .upsert(
                &host.inner.settings,
                "private-server",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "private-server".into(),
                    args: vec![],
                    env: BTreeMap::from([(
                        "API_KEY".into(),
                        McpSecretInput::Value {
                            value: "VAULT_REVOCATION_SENTINEL".into(),
                        },
                    )]),
                },
            )
            .unwrap();
        let bot = host
            .bots_snapshot()
            .into_iter()
            .find(|bot| bot.bot_id.as_str() == "goat")
            .unwrap();
        (dir, host, fake, bot)
    }

    async fn send_test_input(host: &Host, thread: &ThreadId, key: &str) {
        let frame = serde_json::from_value(serde_json::json!({"type":"send_input", "reqId":key, "clientRequestId":key, "threadId":thread, "text":"work", "mode":"followup"})).unwrap();
        host.command(frame).await.unwrap();
    }

    async fn revoke_vault(host: &Host, bot: &goat2_contracts::BotProfile) {
        let mut caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
        caps.personal_vaults = false;
        host.command(goat2_contracts::ClientFrame::UpdateBot {
            req_id: "revoke-vault".into(),
            client_request_id: "revoke-vault".into(),
            bot_id: bot.bot_id.clone(),
            name: None,
            purpose: None,
            face: None,
            default_model_selection: None,
            instructions: None,
            exclude_shared_memory: None,
            capabilities: Some(caps),
            tools: None,
            approved_fallbacks: None,
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn sota7a_r2_revocation_stops_bot_and_child_sessions() {
        let (_dir, host, fake, bot) = revocation_host().await;
        let parent = bot.session_thread_id.clone();
        let card = host.inner.store.card(&parent).unwrap();
        let child = super::super::commands::create_thread(
            &host,
            None,
            super::super::commands::NewThread {
                project_id: None,
                kind: ThreadKind::Worker,
                side_chat_of: None,
                title: "child".into(),
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: parent.clone(),
                    by_item_id: ItemId::new("child-item"),
                }),
                launched_by: None,
                engine: card.engine,
                bot_work_kind: None,
            },
        )
        .unwrap()
        .id;
        send_test_input(&host, &parent, "parent-input").await;
        send_test_input(&host, &child, "child-input").await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&parent).is_none() || fake.active_turn(&child).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            fake.start_external_mcp_servers()
                .iter()
                .filter(|servers| !servers.is_empty())
                .count()
                >= 2
        );
        revoke_vault(&host, &bot).await;
        tokio::time::timeout(Duration::from_secs(5), async { loop { let calls = fake.calls(); let stopped = |thread: &ThreadId| calls.iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Shutdown { thread_id } if thread_id == thread)); if stopped(&parent) && stopped(&child) { break; } tokio::time::sleep(Duration::from_millis(10)).await; } }).await.expect("revoking vault access must stop both sessions");
        for thread in [&parent, &child] {
            let lines = host.inner.store.read_after(thread, 0).unwrap();
            assert!(lines.iter().any(|line| matches!(&line.event, LogEvent::RunFinished(done) if done.stopped_by == Some(goat2_contracts::StoppedBy::CapabilitiesChanged) && done.reason.as_deref().is_some_and(|reason| reason.contains("capabilities changed")))), "capability stop must retain its distinct reason");
        }
        host.shutdown().await;
    }

    #[tokio::test]
    async fn sota7a_r2_revocation_during_gated_start_never_delivers_server() {
        let (_dir, host, fake, bot) = revocation_host().await;
        fake.hold_starts(true);
        send_test_input(&host, &bot.session_thread_id, "held-input").await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.starts_in_flight() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let updating_host = host.clone();
        let updating_bot = bot.clone();
        let update = tokio::spawn(async move { revoke_vault(&updating_host, &updating_bot).await });
        tokio::time::timeout(Duration::from_secs(10), async {
            while host
                .bot(&bot.bot_id)
                .unwrap()
                .capabilities
                .is_none_or(|caps| caps.personal_vaults)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        fake.hold_starts(false);
        tokio::time::timeout(Duration::from_secs(10), update)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.starts_in_flight() != 0
                || fake.refused_sends() == 0
                || fake.start_external_mcp_servers().is_empty()
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            fake.start_external_mcp_servers()
                .iter()
                .all(|servers| servers.is_empty()),
            "revoked server reached a provider start"
        );
        host.shutdown().await;
    }

    #[async_trait::async_trait]
    impl ReferenceReader for StaticRefReader {
        async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
            if reference.provider == self.provider && reference.reference == self.reference {
                Ok(SecretValue::new(self.value.clone()))
            } else {
                Err(())
            }
        }
    }

    #[tokio::test]
    async fn actor_injects_external_mcp_servers_and_binds_approval_guards_to_session_lifetime() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let thread_id = ThreadId::new("mcp-session-thread");
        let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        store
            .create(
                &thread_id,
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: goat2_contracts::ThreadKind::User,
                    title: "external mcp test".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: card.engine,
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                },
            )
            .unwrap();

        let stored_secret = "sk-actor-stored-canary-44444";
        let ref_secret = "Bearer op-actor-ref-canary-55555";
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let mut options =
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        options.secret_reader = Some(Arc::new(StaticRefReader {
            provider: "1password".into(),
            reference: "op://Vault/Mcp/actor-token".into(),
            value: ref_secret.into(),
        }));
        let host = Host::open(
            options,
            store,
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        // Configure one stored-secret stdio server and one reference-backed HTTP server.
        let mcp_store = host.inner.mcp_servers.as_ref().unwrap();
        mcp_store
            .upsert(
                &host.inner.settings,
                "filesystem",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["-y".into(), "fs-server".into()],
                    env: BTreeMap::from([(
                        "API_KEY".into(),
                        McpSecretInput::Value {
                            value: stored_secret.into(),
                        },
                    )]),
                },
            )
            .unwrap();
        mcp_store
            .upsert(
                &host.inner.settings,
                "linear",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Reference {
                            reference: SecretReference {
                                provider: "1password".into(),
                                reference: "op://Vault/Mcp/actor-token".into(),
                            },
                        },
                    )]),
                },
            )
            .unwrap();

        // Before session start, neither secret is registered in ApprovalValues.
        assert_eq!(
            host.inner.approval_values.redact(stored_secret),
            stored_secret
        );
        assert_eq!(host.inner.approval_values.redact(ref_secret), ref_secret);

        // Send an input so the actor starts an engine session.
        host.command(goat2_contracts::ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "mcp-send-1".into(),
            client_request_id: "mcp-input-1".into(),
            thread_id: thread_id.clone(),
            text: "hello".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while !fake.turn_attempts().iter().any(|(id, _)| id == &thread_id) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("engine session should start and accept turn");

        // FakeEngine received both resolved external MCP servers in SessionSpec.
        let starts = fake.start_external_mcp_servers();
        assert_eq!(starts.len(), 1);
        assert_eq!(
            starts[0],
            vec![
                ResolvedExternalMcpServer {
                    name: "filesystem".into(),
                    provider_name: "filesystem_goat".into(),
                    transport: ExternalMcpTransport::Stdio {
                        command: "npx".into(),
                        args: vec!["-y".into(), "fs-server".into()],
                        env: BTreeMap::from([("API_KEY".into(), stored_secret.into())]),
                    },
                },
                ResolvedExternalMcpServer {
                    name: "linear".into(),
                    provider_name: "linear_goat".into(),
                    transport: ExternalMcpTransport::Http {
                        url: "https://mcp.linear.app/sse".into(),
                        headers: BTreeMap::from([("Authorization".into(), ref_secret.into())]),
                    },
                },
            ]
        );

        // While the session is alive, ApprovalValues scrubs both resolved secrets.
        assert_eq!(
            host.inner
                .approval_values
                .redact(&format!("env={stored_secret} hdr={ref_secret}")),
            "env=[REDACTED] hdr=[REDACTED]"
        );

        // Finish the running turn cleanly, then stop the engine session (simulated engine exit ->
        // drop_session) and verify the guards drop immediately.
        assert!(fake.finish_turn(&thread_id, "done"));
        tokio::time::timeout(Duration::from_secs(5), async {
            while host
                .runtime_of(&thread_id)
                .is_some_and(|rt| rt.active_run.is_some())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("first turn should finish cleanly");
        assert!(fake.crash(&thread_id, "process ended"));
        tokio::time::timeout(Duration::from_secs(5), async {
            while host
                .runtime_of(&thread_id)
                .is_some_and(|rt| rt.session_alive)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("session should drop after engine exit");

        assert_eq!(
            host.inner.approval_values.redact(stored_secret),
            stored_secret,
            "stored secret guard must drop when session stops"
        );
        assert_eq!(
            host.inner.approval_values.redact(ref_secret),
            ref_secret,
            "reference secret guard must drop when session stops"
        );

        // A failed engine start must also release guards immediately (never leak registrations).
        fake.set_script(FakeScript {
            auto_finish: false,
            fail_start: Some("boom".into()),
            ..FakeScript::default()
        });
        host.command(goat2_contracts::ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "mcp-send-2".into(),
            client_request_id: "mcp-input-2".into(),
            thread_id: thread_id.clone(),
            text: "trigger failed start".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(card) = host.store().card(&thread_id)
                    && card.status == goat2_contracts::ThreadStatus::NeedsYou
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("failed start should settle with a resend request");

        assert_eq!(
            host.inner.approval_values.redact(stored_secret),
            stored_secret,
            "failed start must not retain approval secret guards"
        );
        assert_eq!(
            host.inner.approval_values.redact(ref_secret),
            ref_secret,
            "failed start must not retain reference secret guards"
        );

        host.shutdown().await;
    }
}

#[cfg(test)]
mod switch_blocker_tests {
    use super::*;

    fn request(kind: RequestKind, run: Option<&str>, agent: bool) -> RequestOpened {
        RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: RequestId::new("req"),
            run_id: run.map(RunId::new),
            item_id: None,
            kind,
            summary: "s".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: agent.then_some(goat2_contracts::RequestOrigin::Agent),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        }
    }

    /// G16: the host answers the store's provider.switched in-flight rules (lane A) before
    /// writing, so a refused move never fences the thread.
    #[test]
    fn the_switch_waits_for_what_the_store_would_refuse() {
        let idle = goat2_contracts::Fold::default();
        assert_eq!(switch_blocker(&idle, true), None);
        let mut running = idle.clone();
        running.active_run_id = Some(RunId::new("run"));
        assert!(switch_blocker(&running, true).unwrap().contains("running"));
        let mut resend = idle.clone();
        resend
            .open_requests
            .push(request(RequestKind::Resend, Some("run"), false));
        assert!(
            switch_blocker(&resend, false)
                .unwrap()
                .contains("Resend or drop")
        );
        let mut signin = idle.clone();
        signin
            .open_requests
            .push(request(RequestKind::Signin, None, false));
        assert!(
            switch_blocker(&signin, true)
                .unwrap()
                .contains("open request")
        );
        // Before the old session ends, its own runless requests are not counted (ending it
        // closes them).
        assert_eq!(switch_blocker(&signin, false), None);
        // A usage limit and an agent's own runless ask do not hold the move (the store's rule).
        let mut others = idle.clone();
        others
            .open_requests
            .push(request(RequestKind::UsageLimit, None, false));
        others
            .open_requests
            .push(request(RequestKind::Question, None, true));
        assert_eq!(switch_blocker(&others, true), None);
    }

    #[tokio::test]
    async fn rapid_same_instance_switch_race_preserves_latest_model_selection() {
        use std::time::Duration;

        use goat2_contracts::{
            ClientFrame, ModelSelection, ProviderInstanceId, ProviderOptionSelection,
            ProviderOptionSelectionValue, RuntimeMode,
        };

        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        };
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        host.command(ClientFrame::SetProviderInstance {
            req_id: "r".into(),
            client_request_id: "add-codex-2".into(),
            instance_id: "codex-2".into(),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Account 2".into()),
            config: Default::default(),
            environment: Vec::new(),
            machine: None,
        })
        .await
        .unwrap();

        let thread_id = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "start-race".into(),
                kind: ThreadKind::User,
                title: Some("switch race".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: Some("hello".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while host
                .store()
                .fold(&thread_id)
                .is_none_or(|f| f.counters.runs == 0 || f.active_run_id.is_some())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("initial turn finished");

        let actor = host.actor(&thread_id).unwrap();
        let first_selection = ModelSelection {
            instance_id: ProviderInstanceId::new("codex-2"),
            model: "gpt-6.1-alpha".into(),
            options: None,
        };
        let second_selection = ModelSelection {
            instance_id: ProviderInstanceId::new("codex-2"),
            model: "gpt-6.1-beta".into(),
            options: Some(vec![ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text("high".into()),
            }]),
        };

        // Enqueue both switches back-to-back onto the same actor mailbox: the first moves the
        // thread to `codex-2`, so the second observes `card.engine.provider_instance_id == codex-2`
        // and must preserve `second_selection` instead of dropping it.
        let (tx1, rx1) = oneshot::channel();
        let (tx2, rx2) = oneshot::channel();
        actor
            .send(Msg::SwitchProvider {
                selection: first_selection,
                defer_if_busy: false,
                runtime_mode: None,
                follow_up_mode: None,
                reply: tx1,
            })
            .unwrap();
        actor
            .send(Msg::SwitchProvider {
                selection: second_selection.clone(),
                defer_if_busy: false,
                runtime_mode: Some(RuntimeMode::Auto),
                follow_up_mode: None,
                reply: tx2,
            })
            .unwrap();

        rx1.await.unwrap().expect("first switch succeeds");
        rx2.await.unwrap().expect("second racing switch succeeds");

        let card = host.store().card(&thread_id).unwrap();
        assert_eq!(card.engine.provider_instance_id.as_str(), "codex-2");
        assert_eq!(card.engine.model_selection, second_selection);
        assert_eq!(card.engine.runtime_mode, RuntimeMode::Auto);

        // Even with no accompanying runtime/follow-up mode changes, a same-instance SwitchProvider
        // preserves the new model_selection.
        let third_selection = ModelSelection {
            instance_id: ProviderInstanceId::new("codex-2"),
            model: "gpt-6.1-gamma".into(),
            options: None,
        };
        let (tx3, rx3) = oneshot::channel();
        actor
            .send(Msg::SwitchProvider {
                selection: third_selection.clone(),
                defer_if_busy: false,
                runtime_mode: None,
                follow_up_mode: None,
                reply: tx3,
            })
            .unwrap();
        rx3.await.unwrap().expect("third switch succeeds");
        let card = host.store().card(&thread_id).unwrap();
        assert_eq!(card.engine.model_selection, third_selection);

        host.shutdown().await;
    }

    #[tokio::test]
    async fn goal_control_clears_pending_state_on_cancel_switch_and_allows_held_cold_thread() {
        use std::time::Duration;

        use goat2_contracts::{
            ClientFrame, GoalControlAction, InputMode, ModelSelection, ProviderGoalStatus,
            ProviderInstanceId, RuntimeMode, ThreadKind,
        };
        use tokio::sync::oneshot;

        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let opts = HostOptions {
            max_runs: Some(1),
            idle_stop: Duration::from_millis(120),
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        };
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        host.command(ClientFrame::SetProviderInstance {
            req_id: "r".into(),
            client_request_id: "add-codex-2-goal".into(),
            instance_id: "codex-2".into(),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Account 2".into()),
            config: Default::default(),
            environment: Vec::new(),
            machine: None,
        })
        .await
        .unwrap();

        let start_thread = |cid: &str, title: &str| {
            let host = host.clone();
            let cid = cid.to_owned();
            let title = title.to_owned();
            async move {
                host.command(ClientFrame::StartThread {
                    context_records: None,
                    interaction_mode: None,
                    attachments: None,
                    machine: None,
                    req_id: format!("req-{cid}"),
                    client_request_id: cid,
                    kind: ThreadKind::User,
                    title: Some(title),
                    bot_id: None,
                    parent: None,
                    side_chat_of: None,
                    model_selection: Some(ModelSelection {
                        instance_id: ProviderInstanceId::new("codex"),
                        model: "gpt-6.1-terra".into(),
                        options: None,
                    }),
                    runtime_mode: Some(RuntimeMode::FullAccess),
                    cwd: Some("/tmp".into()),
                    text: Some("hello".into()),
                    mode: None,
                    workspace_strategy: None,
                    project_id: None,
                })
                .await
                .unwrap()
                .thread_id
                .unwrap()
            }
        };

        // Start target thread B, finish its initial turn so it has engine_ref and goes idle.
        let thread_b = start_thread("start-goal-b", "goal target").await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.active_turn(&thread_b).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("thread B started");
        fake.finish_turn(&thread_b, "b-done");
        tokio::time::timeout(Duration::from_secs(5), async {
            while host
                .store()
                .fold(&thread_b)
                .is_none_or(|f| f.counters.runs == 0 || f.active_run_id.is_some())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("thread B finished initial turn");

        // Occupy the sole run slot with thread A so thread B's GoalControl(Resume) parks in WaitingPermit.
        let thread_a = start_thread("start-goal-a", "slot holder").await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.active_turn(&thread_a).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("thread A holds sole permit");

        let actor_b = host.actor(&thread_b).unwrap();

        // 1) CancelTask while GoalControl is in WaitingPermit must fail the pending reply cleanly
        //    and clear pending_goal_control so it never leaks or blocks later requests.
        let (goal_tx1, goal_rx1) = oneshot::channel();
        actor_b
            .send(Msg::GoalControl {
                action: GoalControlAction::Resume,
                reply: goal_tx1,
            })
            .unwrap();
        let (cancel_tx, cancel_rx) = oneshot::channel();
        actor_b
            .send(Msg::CancelTask {
                reason: Some("cancel pending goal".into()),
                stopped_by: None,
                reply: cancel_tx,
            })
            .unwrap();
        let cancel_out = cancel_rx.await.unwrap().expect("cancel succeeds");
        assert!(cancel_out.cancelled);
        let goal_res1 = tokio::time::timeout(Duration::from_secs(2), goal_rx1)
            .await
            .expect("pending goal control must not hang on CancelTask")
            .unwrap();
        assert!(
            goal_res1.is_err(),
            "cancelled GoalControl should return refusal"
        );

        // 2) SwitchProvider while GoalControl is in WaitingPermit must also fail the pending reply
        //    cleanly and clear pending_goal_control.
        let (goal_tx2, goal_rx2) = oneshot::channel();
        actor_b
            .send(Msg::GoalControl {
                action: GoalControlAction::Resume,
                reply: goal_tx2,
            })
            .unwrap();
        let (switch_tx, switch_rx) = oneshot::channel();
        actor_b
            .send(Msg::SwitchProvider {
                selection: ModelSelection {
                    instance_id: ProviderInstanceId::new("codex-2"),
                    model: "gpt-6.1-alpha".into(),
                    options: None,
                },
                defer_if_busy: false,
                runtime_mode: None,
                follow_up_mode: None,
                reply: switch_tx,
            })
            .unwrap();
        switch_rx
            .await
            .unwrap()
            .expect("switch succeeds while WaitingPermit");
        let goal_res2 = tokio::time::timeout(Duration::from_secs(2), goal_rx2)
            .await
            .expect("pending goal control must not hang on SwitchProvider")
            .unwrap();
        assert!(
            goal_res2.is_err(),
            "interrupted GoalControl should return refusal"
        );

        // Release thread A's permit and verify a fresh thread C (held + cold after idle_stop)
        // can still run 1-click GoalControl without being blocked by `self.held` or DiskStartSlot.
        fake.finish_turn(&thread_a, "a-done");
        tokio::time::timeout(Duration::from_secs(5), async {
            while host
                .store()
                .fold(&thread_a)
                .is_none_or(|f| f.counters.runs == 0 || f.active_run_id.is_some())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("thread A finished");

        let thread_c = start_thread("start-goal-c", "held cold thread").await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.active_turn(&thread_c).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("thread C started");
        // Queue a follow-up input and Stop thread C so `self.held == true`, then wait for idle_stop
        // so its engine session exits (cold thread with held queue).
        host.command(ClientFrame::SendInput {
            req_id: "req-c-q".into(),
            client_request_id: "cid-c-q".into(),
            thread_id: thread_c.clone(),
            text: "queued follow-up".into(),
            mode: InputMode::Followup,
            model_override: None,
            workspace_strategy: None,
            context_records: None,
            attachments: None,
            machine: None,
        })
        .await
        .unwrap();
        host.command(ClientFrame::StopThread {
            req_id: "req-c-stop".into(),
            client_request_id: "cid-c-stop".into(),
            thread_id: thread_c.clone(),
            machine: None,
        })
        .await
        .unwrap();
        fake.finish_turn(&thread_c, "c-stopped");
        tokio::time::timeout(Duration::from_secs(5), async {
            while host
                .store()
                .fold(&thread_c)
                .is_none_or(|f| f.active_run_id.is_some())
                || host
                    .runtime_of(&thread_c)
                    .is_some_and(|rt| rt.session_alive)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("thread C stopped and cold");

        // Cold 1-click Pause on the held thread must succeed cleanly (never blocked by `self.held`).
        let paused = host
            .command(ClientFrame::GoalControl {
                req_id: "req-c-pause".into(),
                client_request_id: "cid-c-pause".into(),
                thread_id: thread_c.clone(),
                action: GoalControlAction::Pause,
                machine: None,
            })
            .await
            .expect("cold goal pause on held thread succeeds");
        assert_eq!(
            paused
                .goal_control
                .as_ref()
                .and_then(|r| r.goal.as_ref())
                .map(|g| g.status.clone()),
            Some(ProviderGoalStatus::Paused)
        );

        host.shutdown().await;
    }

    #[tokio::test]
    async fn deferred_bot_switch_interaction_mode_survives_provider_disable() {
        use std::collections::BTreeMap;
        use std::time::Duration;

        use goat2_contracts::{
            BotRole, ClientFrame, ModelSelection, ProviderInstanceId, ProviderProbeResult,
            ServerProviderModel, ThreadStatus,
        };

        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::EngineFactory;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        fn probe(slug: &str) -> ProviderProbeResult {
            let models: Vec<ServerProviderModel> = serde_json::from_value(serde_json::json!([{
                "slug": slug,
                "name": slug.to_uppercase(),
                "isCustom": false,
                "isDefault": true,
                "capabilities": null,
            }]))
            .unwrap();
            serde_json::from_value(serde_json::json!({
                "installed": true,
                "version": "1.0",
                "status": "ready",
                "auth": { "status": "authenticated" },
                "models": models,
                "checkedAt": "2026-12-02T00:00:00Z",
            }))
            .unwrap()
        }

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex.set_supports_plan_mode(true);
        codex.set_probe(Ok(probe("gpt-6.1-terra")));
        let cursor = FakeEngine::new(FakeScript::default());
        cursor.set_supports_plan_mode(true);
        cursor.set_probe(Ok(probe("cursor-model")));
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [
            (
                "codex".to_owned(),
                Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
            ),
            (
                "cursor".to_owned(),
                Arc::new(cursor) as Arc<dyn EngineFactory>,
            ),
        ]
        .into_iter()
        .collect();
        let opts = HostOptions {
            plan_mode_enabled: true,
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        };
        let host = Host::open_with_factories(
            opts,
            Arc::new(store),
            factories,
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "r".into(),
            client_request_id: "rp-drop".into(),
            instance_id: None,
            refresh_models: None,
            machine: None,
        })
        .await
        .unwrap();

        let main = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        let tid = main.session_thread_id.clone();

        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "drop-in-1".into(),
            thread_id: tid.clone(),
            text: "busy on codex".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while codex.active_turn(&tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("codex turn active");

        // Enter Plan on the supported provider before deferring a switch.
        host.command(ClientFrame::ChangeThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "codex-plan-change".into(),
            thread_id: tid.clone(),
            model_selection: None,
            runtime_mode: None,
            interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
            follow_up_mode: None,
        })
        .await
        .unwrap();

        // Defer a switch to cursor while codex is running.
        host.command(ClientFrame::UpdateBot {
            tools: None,
            req_id: "r".into(),
            client_request_id: "drop-ub-1".into(),
            bot_id: main.bot_id.clone(),
            name: None,
            purpose: None,
            face: None,
            default_model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("cursor"),
                model: "cursor-model".into(),
                options: None,
            }),
            instructions: None,
            exclude_shared_memory: None,
            capabilities: None,
            approved_fallbacks: None,
        })
        .await
        .unwrap();

        let refusal = host
            .command(ClientFrame::ChangeThread {
                machine: None,
                req_id: "r".into(),
                client_request_id: "deferred-plan-change".into(),
                thread_id: tid.clone(),
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("cursor"),
                    model: "cursor-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
                follow_up_mode: None,
            })
            .await
            .unwrap_err();
        assert_eq!(refusal.reason, "not_allowed");
        assert_eq!(
            host.store().card(&tid).unwrap().engine.interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        );

        // Disable cursor before the active turn finishes.
        host.command(ClientFrame::SetProviderInstance {
            req_id: "r".into(),
            client_request_id: "drop-disable-cursor".into(),
            instance_id: "cursor".into(),
            driver: "cursor".into(),
            acp_agent_id: None,
            enabled: false,
            display_name: None,
            config: Default::default(),
            environment: Vec::new(),
            machine: None,
        })
        .await
        .unwrap();

        // Finish the turn: the thread stays on codex in Plan, while the person's cursor pick
        // stays the bot's default and its switch stays pending until cursor is back (no silent
        // downgrade, PRD v3 invariant 1: bot/registry.rs sync_bot_after_deferred_switch).
        let cursor_pick = ModelSelection {
            instance_id: ProviderInstanceId::new("cursor"),
            model: "cursor-model".into(),
            options: None,
        };
        assert!(codex.finish_turn(&tid, "done on codex"));
        tokio::time::timeout(Duration::from_secs(5), async {
            while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn finished on codex");

        let card = host.store().card(&tid).unwrap();
        assert_eq!(card.engine.provider_instance_id.as_str(), "codex");
        assert_eq!(
            card.engine.interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        );
        assert_eq!(
            host.bot(&main.bot_id).unwrap().default_model_selection,
            cursor_pick
        );
        assert_eq!(
            crate::bot::registry::persisted_pending_deferred_switch(&host, &card),
            Some(cursor_pick)
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn engine_start_injects_goat_scratch_into_launch_env() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let home = tmp.path().join("home");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("worktrees/repo/feat-scratch");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();

        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        ));
        let mut opts =
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), wt.display().to_string());
        opts.skills_home_dir = Some(home.clone());
        let host = crate::core::Host::open(
            opts,
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let tid = ThreadId::new("thr-engine-scratch");
        host.create(
            &tid,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "Engine Scratch".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(goat2_contracts::ThreadWorkspace {
                    mode: goat2_contracts::ThreadEnvMode::Worktree,
                    root: root.display().to_string(),
                    worktree_path: Some(wt.display().to_string()),
                    branch: Some("feat-scratch".into()),
                    base_ref: Some("main".into()),
                    managed: true,
                    preparation: None,
                    note: None,
                    repository: None,
                    same_repository: None,
                }),
                client_request_id: None,
                request_hash: None,
                engine: goat2_contracts::EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: "codex".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                    cwd: wt.display().to_string(),
                },
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
            },
        )
        .unwrap();

        let _ack = crate::core::commands::ask(&host, &tid, |tx| {
            Msg::Input(
                NewInput {
                    context_records: Vec::new(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    from: InputSource::User,
                    kind: None,
                    source: None,
                    request_hash: None,
                    mode: Some(InputMode::Followup),
                    text: "check scratch".into(),
                    attachments: Vec::new(),
                    client_request_id: "engine-scratch-1".into(),
                    caller_run: None,
                    target_boundary: None,
                    model_override: None,
                },
                tx,
            )
        })
        .await
        .unwrap();

        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while Instant::now() < deadline && fake.start_targets().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let target = fake
            .start_targets()
            .into_iter()
            .next()
            .flatten()
            .expect("engine start target must be captured");
        let launch = target
            .launch
            .expect("engine launch spec must include GOAT_SCRATCH");
        let expected = crate::worktree::directory::resolve_worktree_scratch_dir(
            Some(&home),
            &data.join("worktrees"),
            &wt,
        )
        .unwrap();
        assert_eq!(
            launch.env.get("GOAT_SCRATCH").map(String::as_str),
            Some(expected.to_string_lossy().as_ref())
        );
        assert!(expected.is_dir());

        // Non-worktree threads (no worktree_path) must not create unmanaged scratch dirs.
        assert_eq!(
            resolve_thread_scratch_dir(None, home.to_str().unwrap(), Some(&home), &data),
            None
        );

        host.shutdown().await;
    }

    /// P0-01.8 review r1 P1: the bot brief's standing notes, gathered before the person turned
    /// memory off, are taken out of the turn before it is sent.
    #[tokio::test]
    async fn a_bot_brief_drops_its_notes_when_memory_is_turned_off_before_the_send() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{ClientFrame, InputMode};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let main = host.bots_snapshot()[0].clone();
        // A legacy standing note, not yet migrated: the session's L1 does not carry it, so the
        // brief's Standing notes deliver it (the brief migrates it as it reads it).
        let legacy = crate::bot::notes::legacy_notes_path(dir.path(), main.bot_id.as_str());
        crate::bot::notes::append(&legacy, "NOTE_FENCED_BY_PAUSE", "2026-12-01", None, None)
            .unwrap();
        let tid = main.session_thread_id.clone();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        super::super::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                format!("recall-pause:{tid}"),
                super::super::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "bot-notes-pause-1".into(),
            thread_id: tid.clone(),
            text: "deploy now please".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), entered_rx)
            .await
            .expect("the turn was prepared")
            .unwrap();
        host.inner.memory.update_settings(false, false);
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn started");
        let turn = fake.turn_texts(&tid)[0].clone();
        assert!(
            !turn.contains("NOTE_FENCED_BY_PAUSE"),
            "bot notes sent after memory was turned off: {turn}"
        );
        assert!(turn.contains("## Standing notes\n(none)"), "{turn}");
        assert!(turn.contains("deploy now please"), "{turn}");
        host.shutdown().await;
    }

    #[tokio::test]
    async fn personal_memory_revocation_during_a_running_turn_withholds_shared_memory() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{ClientFrame, InputMode};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("memory")).unwrap();
        std::fs::write(
            dir.path().join("memory/USER.md"),
            "- SHARED_CAPABILITY_FENCE\n",
        )
        .unwrap();
        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let main = host.bots_snapshot()[0].clone();
        let legacy = crate::bot::notes::legacy_notes_path(dir.path(), main.bot_id.as_str());
        crate::bot::notes::append(&legacy, "NOTE_CAPABILITY_FENCE", "2026-12-01", None, None)
            .unwrap();
        let tid = main.session_thread_id.clone();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        super::super::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                format!("recall-pause:{tid}"),
                super::super::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "cap-fence-send".into(),
            thread_id: tid.clone(),
            text: "deploy now please".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), entered_rx)
            .await
            .expect("turn prepared")
            .unwrap();
        let initial = fake
            .start_instructions()
            .last()
            .cloned()
            .flatten()
            .unwrap()
            .append_system_prompt
            .unwrap();
        assert!(
            initial.contains("SHARED_CAPABILITY_FENCE"),
            "the initial session must carry the shared memory"
        );
        let mut caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
        caps.personal_memory = false;
        let bot_id = main.bot_id.clone();
        let updating_host = host.clone();
        let update = tokio::spawn(async move {
            updating_host
                .command(ClientFrame::UpdateBot {
                    req_id: "cap-update".into(),
                    client_request_id: "cap-update".into(),
                    bot_id,
                    name: None,
                    purpose: None,
                    face: None,
                    default_model_selection: None,
                    instructions: None,
                    exclude_shared_memory: None,
                    capabilities: Some(caps),
                    tools: None,
                    approved_fallbacks: None,
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while host
                .bot(&main.bot_id)
                .unwrap()
                .capabilities
                .is_none_or(|caps| caps.personal_memory)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(10), update)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        host.command(ClientFrame::ResumeQueue {
            machine: None,
            req_id: "resume-after-cap".into(),
            client_request_id: "resume-after-cap".into(),
            thread_id: tid.clone(),
        })
        .await
        .unwrap();
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "after-cap".into(),
            client_request_id: "after-cap".into(),
            thread_id: tid.clone(),
            text: "deploy after revocation".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !fake
                .turn_texts(&tid)
                .iter()
                .any(|text| text.contains("deploy after revocation"))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fresh turn started");
        let turns = fake.turn_texts(&tid);
        assert!(
            turns
                .iter()
                .all(|turn| !turn.contains("SHARED_CAPABILITY_FENCE"))
        );
        let turn = turns.last().unwrap().clone();
        let current = fake
            .start_instructions()
            .last()
            .cloned()
            .flatten()
            .unwrap()
            .append_system_prompt
            .unwrap();
        assert!(
            !current.contains("SHARED_CAPABILITY_FENCE"),
            "revoked shared memory remained in the current session"
        );
        assert!(
            current.contains("NOTE_CAPABILITY_FENCE") || turn.contains("NOTE_CAPABILITY_FENCE"),
            "bot-local note should remain available"
        );
        assert!(turn.contains("deploy after revocation"));
        host.shutdown().await;
    }

    /// P0-01.8 (v1 #3973): the user turns memory off while the per-turn recall runs (the await
    /// before the send) or while the engine session is prepared: that memory is not sent. The
    /// turn reaches the engine without `<recalled_memories>` and the session starts without the
    /// `<goat_memory>` block. Holds at the test pause points after each gather.
    #[tokio::test]
    async fn memory_turned_off_before_the_send_is_not_sent() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{
            ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode,
        };
        use std::time::Duration;

        for at_start in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mem_root = dir.path().join("memory");
            std::fs::create_dir_all(mem_root.join("projects")).unwrap();
            std::fs::write(
                mem_root.join("USER.md"),
                "- Prefers Rust and strict gates.\n",
            )
            .unwrap();
            std::fs::write(
                mem_root.join("projects/goat2.md"),
                "---\nid: 01JE9ACTOR0000000000000002\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
            )
            .unwrap();
            let fake = Arc::new(FakeEngine::new(Default::default()));
            let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
            let host = Host::open(
                HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
                Arc::new(store),
                fake.clone(),
                crate::stall::StallRecorder::open(dir.path()).unwrap(),
            )
            .unwrap();
            host.set_mcp_url("http://127.0.0.1:1/mcp".into());
            host.start(&[]).await.unwrap();
            host.inner.memory.rebuild_index().await.unwrap();
            let created = host
                .command(ClientFrame::StartThread {
                    context_records: None,
                    interaction_mode: None,
                    attachments: None,
                    machine: None,
                    req_id: "r".into(),
                    client_request_id: "mem-off-create".into(),
                    kind: ThreadKind::User,
                    title: Some("Memory off".into()),
                    bot_id: None,
                    parent: None,
                    side_chat_of: None,
                    model_selection: Some(ModelSelection {
                        instance_id: ProviderInstanceId::new("codex"),
                        model: "gpt-5".into(),
                        options: None,
                    }),
                    runtime_mode: Some(RuntimeMode::FullAccess),
                    cwd: Some("/tmp".into()),
                    text: None,
                    mode: None,
                    workspace_strategy: None,
                    project_id: None,
                })
                .await
                .unwrap();
            let tid = created.thread_id.unwrap();
            let key = if at_start {
                format!("start-memory-pause:{tid}")
            } else {
                format!("recall-pause:{tid}")
            };
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();
            super::super::commands::MEMORY_TEST_PAUSE
                .lock()
                .unwrap()
                .insert(
                    key,
                    super::super::commands::MergeTestPause {
                        entered: entered_tx,
                        release: release_rx,
                    },
                );
            host.command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r".into(),
                client_request_id: "mem-off-in-1".into(),
                thread_id: tid.clone(),
                text: "Where does Pen 2 memory sync mount?".into(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                model_override: None,
            })
            .await
            .unwrap();
            tokio::time::timeout(Duration::from_secs(10), entered_rx)
                .await
                .expect("the memory was gathered")
                .unwrap();
            // The person turns memory off (Settings), after the memory was gathered.
            let generation = host.inner.memory.policy_generation();
            host.inner.memory.update_settings(false, false);
            assert_ne!(host.inner.memory.policy_generation(), generation);
            release_tx.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(10), async {
                while fake.active_turn(&tid).is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the turn started");
            let turn = fake.turn_texts(&tid)[0].clone();
            let instructions = fake.start_instructions()[0]
                .as_ref()
                .and_then(|i| i.append_system_prompt.clone())
                .unwrap_or_default();
            if at_start {
                assert!(
                    !instructions.contains("<goat_memory")
                        && !instructions.contains("Prefers Rust"),
                    "session started with memory after it was turned off: {instructions}"
                );
            } else {
                // The session started before the change carried `<goat_memory>`: the turn goes
                // on a fresh session without it (coordinator decision 2026-12-04).
                assert!(instructions.contains("<goat_memory"), "{instructions}");
                assert_turn_on_a_fresh_session_without_memory(&fake, &tid);
                assert!(
                    !turn.contains("<recalled_memories") && !turn.contains("/mesh/memory"),
                    "turn sent recalled memory after memory was turned off: {turn}"
                );
                assert!(
                    turn.contains("Where does Pen 2 memory sync mount?"),
                    "{turn}"
                );
            }
            host.shutdown().await;
        }
    }

    /// P0-01.8: turning memory off while a provider write that carries memory is admitted (it
    /// holds the send fence) waits for it; when it does not finish within the bound the change is
    /// refused and nothing moves (going on unfenced could let it deliver after "off").
    #[tokio::test]
    async fn memory_off_is_refused_while_an_admitted_memory_write_does_not_finish() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::ClientFrame;

        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake,
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let memory_off = |id: &str| -> ClientFrame {
            serde_json::from_value(serde_json::json!({
                "type": "update_settings",
                "reqId": "r",
                "clientRequestId": id,
                "memoryEnabled": false
            }))
            .unwrap()
        };
        assert!(host.inner.settings.get().memory_enabled);
        let generation = host.inner.memory.policy_generation();
        let admitted = host.inner.memory.send_fence_read().await;
        let refused = host.command(memory_off("off-1")).await;
        assert!(refused.is_err(), "{refused:?}");
        assert!(host.inner.settings.get().memory_enabled, "nothing changed");
        assert_eq!(host.inner.memory.policy_generation(), generation);
        drop(admitted);
        host.command(memory_off("off-2")).await.unwrap();
        assert!(!host.inner.settings.get().memory_enabled);
        assert_ne!(host.inner.memory.policy_generation(), generation);
        host.shutdown().await;
    }

    /// P0-01.8 (v1 #3973), the engine half: memory turned off after the actor's own check, while
    /// the engine holds the turn (or the session start) before its real provider write, is not
    /// written: the engine's send gate refuses it under the memory send fence and the actor sends
    /// the turn (starts the session) without that memory.
    #[tokio::test]
    async fn memory_turned_off_after_the_actor_check_is_not_written_by_the_engine() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{
            ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode,
        };
        use std::time::Duration;

        for at_start in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mem_root = dir.path().join("memory");
            std::fs::create_dir_all(mem_root.join("projects")).unwrap();
            std::fs::write(
                mem_root.join("USER.md"),
                "- Prefers Rust and strict gates.
",
            )
            .unwrap();
            std::fs::write(
                mem_root.join("projects/goat2.md"),
                "---
id: 01JE9ACTOR0000000000000003
kind: project
---

## Current
<!-- fact:goat2.sync observed:2026-12-01 src:user -->
- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.
",
            )
            .unwrap();
            let fake = Arc::new(FakeEngine::new(Default::default()));
            let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
            let host = Host::open(
                HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
                Arc::new(store),
                fake.clone(),
                crate::stall::StallRecorder::open(dir.path()).unwrap(),
            )
            .unwrap();
            host.set_mcp_url("http://127.0.0.1:1/mcp".into());
            host.start(&[]).await.unwrap();
            host.inner.memory.rebuild_index().await.unwrap();
            let created = host
                .command(ClientFrame::StartThread {
                    context_records: None,
                    interaction_mode: None,
                    attachments: None,
                    machine: None,
                    req_id: "r".into(),
                    client_request_id: "gate-create".into(),
                    kind: ThreadKind::User,
                    title: Some("Memory gate".into()),
                    bot_id: None,
                    parent: None,
                    side_chat_of: None,
                    model_selection: Some(ModelSelection {
                        instance_id: ProviderInstanceId::new("codex"),
                        model: "gpt-5".into(),
                        options: None,
                    }),
                    runtime_mode: Some(RuntimeMode::FullAccess),
                    cwd: Some("/tmp".into()),
                    text: None,
                    mode: None,
                    workspace_strategy: None,
                    project_id: None,
                })
                .await
                .unwrap();
            let tid = created.thread_id.unwrap();
            // The engine holds the write: after the actor checked the policy, before it writes.
            let turn_hold = (!at_start).then(|| fake.hold_all_turn_starts());
            if at_start {
                fake.hold_starts(true);
            }
            host.command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r".into(),
                client_request_id: "gate-in-1".into(),
                thread_id: tid.clone(),
                text: "Where does Pen 2 memory sync mount?".into(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                model_override: None,
            })
            .await
            .unwrap();
            tokio::time::timeout(Duration::from_secs(10), async {
                while if at_start {
                    fake.starts_in_flight() == 0
                } else {
                    fake.turn_starts_held_by_all() == 0
                } {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the engine holds the write");
            // The person turns memory off (Settings) while the engine holds the write.
            let memory_off: ClientFrame = serde_json::from_value(serde_json::json!({
                "type": "update_settings",
                "reqId": "r",
                "clientRequestId": "gate-memory-off",
                "memoryEnabled": false
            }))
            .unwrap();
            host.command(memory_off).await.unwrap();
            if let Some(hold) = turn_hold {
                hold.release();
            } else {
                fake.hold_starts(false);
            }
            tokio::time::timeout(Duration::from_secs(10), async {
                while fake.active_turn(&tid).is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the turn started");
            let turn = fake.turn_texts(&tid)[0].clone();
            assert!(
                !turn.contains("<recalled_memories") && !turn.contains("/mesh/memory"),
                "at_start={at_start}: the engine wrote recalled memory after memory was turned off: {turn}"
            );
            assert!(
                turn.contains("Where does Pen 2 memory sync mount?"),
                "{turn}"
            );
            if at_start {
                let instructions = fake
                    .start_instructions()
                    .last()
                    .cloned()
                    .flatten()
                    .and_then(|i| i.append_system_prompt)
                    .unwrap_or_default();
                assert!(
                    !instructions.contains("<goat_memory")
                        && !instructions.contains("Prefers Rust"),
                    "the session started with memory after it was turned off: {instructions}"
                );
            }
            assert_eq!(fake.refused_sends(), 1, "at_start={at_start}");
            if !at_start {
                assert_turn_on_a_fresh_session_without_memory(&fake, &tid);
            }
            host.shutdown().await;
        }
    }

    /// P0-01.8, ACP review R1 P3: a refusal for the turn's own memory is resent without it on
    /// the same session, through the ungated start_turn. An engine that passes that turn through
    /// the session's own gate (ACP's first prompt carrying the preamble, the SDK helper's and
    /// Pi's turn starts) refuses the resend too when memory went off in between: the session's
    /// memory is then withdrawn, so the run ends unsent, its inputs go back to the queue and
    /// run on a fresh session without memory (never the generic declined-resend hold).
    #[tokio::test]
    async fn a_resend_the_session_gate_refuses_restarts_the_session_without_memory() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{
            ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(&mem_root).unwrap();
        std::fs::write(
            mem_root.join("USER.md"),
            "- Prefers Rust and strict gates.\n",
        )
        .unwrap();
        let fake = Arc::new(FakeEngine::new(Default::default()));
        fake.ungated_turns_use_the_session_gate();
        // The first (gated) turn start is refused for its own memory only.
        fake.refuse_next_gated_turn();
        let resend_hold = fake.hold_ungated_turns();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.inner.memory.rebuild_index().await.unwrap();
        let created = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "resend-create".into(),
                kind: ThreadKind::User,
                title: Some("Resend refused".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        let tid = created.thread_id.unwrap();
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "resend-in-1".into(),
            thread_id: tid.clone(),
            text: "hello".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.ungated_turns_held() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the resend without the turn's memory reached the engine");
        // The person turns memory off while the engine holds the resend before its session gate.
        let memory_off: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": "resend-memory-off",
            "memoryEnabled": false
        }))
        .unwrap();
        host.command(memory_off).await.unwrap();
        resend_hold.release();
        let ran = tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            ran.is_ok(),
            "the inputs never ran on a fresh session: {:?}",
            fake.calls()
        );
        assert_eq!(
            fake.refused_sends(),
            2,
            "the turn's refusal and the resend's"
        );
        assert_turn_on_a_fresh_session_without_memory(&fake, &tid);
        host.shutdown().await;
    }

    /// P0-01.8 (coordinator decision 2026-12-04): the thread's only turn went out on a second
    /// engine session, started after the first one (which carried `<goat_memory>`) was shut
    /// down, resuming the same conversation without that memory.
    fn assert_turn_on_a_fresh_session_without_memory(
        fake: &crate::engine::fake::FakeEngine,
        tid: &ThreadId,
    ) {
        use crate::engine::fake::FakeCall;
        let calls: Vec<FakeCall> = fake
            .calls()
            .into_iter()
            .filter(|c| match c {
                FakeCall::Start { thread_id, .. }
                | FakeCall::Turn { thread_id, .. }
                | FakeCall::Shutdown { thread_id } => thread_id == tid,
                _ => false,
            })
            .collect();
        let shape: Vec<&str> = calls
            .iter()
            .map(|c| match c {
                FakeCall::Start { .. } => "start",
                FakeCall::Turn { .. } => "turn",
                _ => "shutdown",
            })
            .collect();
        assert_eq!(shape, ["start", "shutdown", "start", "turn"], "{calls:?}");
        let starts = fake.start_instructions();
        let first = starts[0]
            .as_ref()
            .and_then(|i| i.append_system_prompt.clone())
            .unwrap_or_default();
        assert!(first.contains("<goat_memory"), "{first}");
        let second = starts[1]
            .as_ref()
            .and_then(|i| i.append_system_prompt.clone())
            .unwrap_or_default();
        assert!(
            !second.contains("<goat_memory") && !second.contains("Prefers Rust"),
            "the session the turn went on still carries memory: {second}"
        );
    }

    /// P0-01.8 (v1 #3973; coordinator decision 2026-12-04): a live session keeps its frozen
    /// `<goat_memory>` only while memory stays on. Codex sends a session's instructions with
    /// every turn (turn/start additionalContext), so after the person turns memory off the next
    /// turn goes on a fresh session started without memory (the same conversation, resumed),
    /// never on the old one. A steer into the turn that was already running carries no memory.
    #[tokio::test]
    async fn memory_off_restarts_a_session_with_frozen_memory_before_its_next_turn() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeCall, FakeEngine};
        use goat2_contracts::{
            ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(
            mem_root.join("USER.md"),
            "- Prefers Rust and strict gates.\n",
        )
        .unwrap();
        std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---\nid: 01JE9ACTOR0000000000000004\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
        )
        .unwrap();
        let fake = Arc::new(FakeEngine::new(crate::engine::fake::FakeScript {
            // The test finishes each turn itself: a turn that ends on its own (the default
            // script, after 50 ms) races it under load.
            auto_finish: false,
            ..Default::default()
        }));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.inner.memory.rebuild_index().await.unwrap();
        let created = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "withdraw-create".into(),
                kind: ThreadKind::User,
                title: Some("Memory withdrawn".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        let tid = created.thread_id.unwrap();
        let send = |id: &str, text: &str, mode: InputMode| ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: id.into(),
            thread_id: tid.clone(),
            text: text.into(),
            mode,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        };
        host.command(send(
            "withdraw-in-1",
            "Where does Pen 2 memory sync mount?",
            InputMode::Followup,
        ))
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 1 started");
        let first = fake.start_instructions()[0]
            .as_ref()
            .and_then(|i| i.append_system_prompt.clone())
            .unwrap_or_default();
        assert!(first.contains("<goat_memory"), "{first}");

        // The person turns memory off (Settings) while turn 1 runs, then steers it.
        let memory_off: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": "withdraw-memory-off",
            "memoryEnabled": false
        }))
        .unwrap();
        host.command(memory_off).await.unwrap();
        host.command(send(
            "withdraw-steer",
            "Also say which capability it needs.",
            InputMode::Steer,
        ))
        .await
        .unwrap();
        let (steer_turn, steer_ids, steer) = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some((turn_id, input_ids, texts)) =
                    fake.calls().into_iter().find_map(|c| match c {
                        FakeCall::Steer {
                            turn_id,
                            input_ids,
                            texts,
                            ..
                        } => Some((turn_id, input_ids, texts)),
                        _ => None,
                    })
                {
                    return (turn_id, input_ids, texts.join("\n"));
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the steer reached the running turn");
        assert!(
            !steer.contains("<goat_memory")
                && !steer.contains("<recalled_memories")
                && !steer.contains("Prefers Rust"),
            "the steer carried memory after memory was turned off: {steer}"
        );
        fake.emit(
            &tid,
            EngineEvent::SteerUpdated {
                turn_id: steer_turn,
                input_ids: steer_ids.into_iter().map(InputId::new).collect(),
                status: crate::engine::SteerStatus::Completed,
            },
        );
        assert!(fake.finish_turn(&tid, "It mounts on /mesh/memory."));
        tokio::time::timeout(Duration::from_secs(10), async {
            while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 1 settled");

        host.command(send(
            "withdraw-in-2",
            "And where does it mount on the phone?",
            InputMode::Followup,
        ))
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.turn_texts(&tid).len() < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 2 started");
        let calls: Vec<FakeCall> = fake
            .calls()
            .into_iter()
            .filter(|c| {
                matches!(
                    c,
                    FakeCall::Start { .. } | FakeCall::Turn { .. } | FakeCall::Shutdown { .. }
                )
            })
            .collect();
        let shape: Vec<&str> = calls
            .iter()
            .map(|c| match c {
                FakeCall::Start { .. } => "start",
                FakeCall::Turn { .. } => "turn",
                _ => "shutdown",
            })
            .collect();
        assert_eq!(
            shape,
            ["start", "turn", "shutdown", "start", "turn"],
            "turn 2 must go on a fresh session: {calls:?}"
        );
        let FakeCall::Start { resume, .. } = &calls[3] else {
            unreachable!()
        };
        assert!(
            resume.is_some(),
            "the fresh session resumes the conversation"
        );
        let second = fake.start_instructions()[1]
            .as_ref()
            .and_then(|i| i.append_system_prompt.clone())
            .unwrap_or_default();
        assert!(
            !second.contains("<goat_memory") && !second.contains("Prefers Rust"),
            "the fresh session started with memory: {second}"
        );
        let turn2 = fake.turn_texts(&tid)[1].clone();
        assert!(
            !turn2.contains("<goat_memory") && !turn2.contains("<recalled_memories"),
            "{turn2}"
        );
        host.shutdown().await;
    }

    /// P0-01.8: a session withdrawn because the thread's ceiling changed (memory still on)
    /// restarts with memory built afresh under the new ceiling; it never reuses the frozen block
    /// persisted for the conversation it resumes (built under the old ceiling).
    #[tokio::test]
    async fn a_ceiling_change_restarts_the_session_with_memory_built_afresh() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{
            ClientFrame, InputMode, MemoryAccessCeiling, ModelSelection, ProviderInstanceId,
            RuntimeMode, ThreadStatus,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(&mem_root).unwrap();
        std::fs::write(mem_root.join("USER.md"), "- OLD_CEILING_FACT.\n").unwrap();
        let fake = Arc::new(FakeEngine::new(crate::engine::fake::FakeScript {
            // The test finishes each turn itself: a turn that ends on its own (the default
            // script, after 50 ms) races it under load.
            auto_finish: false,
            ..Default::default()
        }));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.inner.memory.rebuild_index().await.unwrap();
        let created = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "ceiling-create".into(),
                kind: ThreadKind::User,
                title: Some("Ceiling change".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        let tid = created.thread_id.unwrap();
        let send = |id: &str| ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: id.into(),
            thread_id: tid.clone(),
            text: "hello".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        };
        host.command(send("ceiling-in-1")).await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 1 started");
        assert!(fake.finish_turn(&tid, "hi"));
        tokio::time::timeout(Duration::from_secs(10), async {
            while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 1 settled");
        std::fs::write(mem_root.join("USER.md"), "- NEW_CEILING_FACT.\n").unwrap();
        host.inner
            .memory
            .set_thread_ceiling(tid.clone(), MemoryAccessCeiling::Read)
            .await
            .unwrap();
        host.command(send("ceiling-in-2")).await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.turn_texts(&tid).len() < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 2 started");
        let starts: Vec<String> = fake
            .start_instructions()
            .into_iter()
            .map(|i| i.and_then(|i| i.append_system_prompt).unwrap_or_default())
            .collect();
        assert_eq!(starts.len(), 2, "turn 2 goes on a fresh session");
        assert!(starts[0].contains("OLD_CEILING_FACT"), "{}", starts[0]);
        assert!(
            starts[1].contains("<goat_memory")
                && starts[1].contains("NEW_CEILING_FACT")
                && !starts[1].contains("OLD_CEILING_FACT"),
            "the fresh session reused the block built under the old ceiling: {}",
            starts[1]
        );
        host.shutdown().await;
    }

    /// A host with `USER.md` = `user_md` and one project fact, and a Codex user thread on it.
    async fn memory_host(
        user_md: &str,
    ) -> (
        tempfile::TempDir,
        Arc<crate::engine::fake::FakeEngine>,
        Host,
        ThreadId,
    ) {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use goat2_contracts::{ClientFrame, ModelSelection, ProviderInstanceId, RuntimeMode};
        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(mem_root.join("USER.md"), user_md).unwrap();
        std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---\nid: 01JE9ACTOR0000000000000005\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
        )
        .unwrap();
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript {
                // The test finishes each turn itself: a turn that ends on its own (the default
                // script, after 50 ms) races it under load.
                auto_finish: false,
                ..Default::default()
            },
        ));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.inner.memory.rebuild_index().await.unwrap();
        let created = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "memory-host-create".into(),
                kind: ThreadKind::User,
                title: Some("Memory".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        (dir, fake, host, created.thread_id.unwrap())
    }

    /// Sends a followup and waits until the fake has `turns` turns for the thread.
    async fn memory_turn(
        host: &Host,
        fake: &crate::engine::fake::FakeEngine,
        tid: &ThreadId,
        id: &str,
        text: &str,
        turns: usize,
    ) {
        use crate::api::WsHost;
        use goat2_contracts::{ClientFrame, InputMode};
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: id.into(),
            thread_id: tid.clone(),
            text: text.into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while fake.turn_texts(tid).len() < turns {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn started");
    }

    /// Finishes the running turn and waits until the thread is idle.
    async fn memory_turn_done(host: &Host, fake: &crate::engine::fake::FakeEngine, tid: &ThreadId) {
        assert!(fake.finish_turn(tid, "done"));
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while host.store().card(tid).unwrap().status != goat2_contracts::ThreadStatus::Idle {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn settled");
    }

    /// The thread's engine calls as "start" / "turn" / "shutdown".
    fn memory_call_shape(
        fake: &crate::engine::fake::FakeEngine,
        tid: &ThreadId,
    ) -> Vec<&'static str> {
        use crate::engine::fake::FakeCall;
        fake.calls()
            .into_iter()
            .filter_map(|c| match c {
                FakeCall::Start { thread_id, .. } if &thread_id == tid => Some("start"),
                FakeCall::Turn { thread_id, .. } if &thread_id == tid => Some("turn"),
                FakeCall::Shutdown { thread_id } if &thread_id == tid => Some("shutdown"),
                _ => None,
            })
            .collect()
    }

    fn memory_start_prompts(fake: &crate::engine::fake::FakeEngine) -> Vec<String> {
        fake.start_instructions()
            .into_iter()
            .map(|i| i.and_then(|i| i.append_system_prompt).unwrap_or_default())
            .collect()
    }

    /// P0-01.8 (run-lifecycle lane review): every child launch records a ceiling for its new
    /// thread. Another thread's ceiling (recorded or changed) neither restarts this thread's
    /// session with frozen memory nor drops the memory this thread's turn recalled.
    #[tokio::test]
    async fn a_ceiling_on_another_thread_neither_restarts_this_session_nor_drops_its_recall() {
        use goat2_contracts::MemoryAccessCeiling;
        let (_dir, fake, host, tid) = memory_host("- Prefers Rust and strict gates.\n").await;
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        super::super::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                format!("recall-pause:{tid}"),
                super::super::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        // The turn runs on a live session with frozen memory (started for it), and recalls.
        let sent = {
            let (host, fake, tid) = (host.clone(), fake.clone(), tid.clone());
            tokio::spawn(async move {
                memory_turn(
                    &host,
                    &fake,
                    &tid,
                    "other-1",
                    "Where does Pen 2 memory sync mount?",
                    1,
                )
                .await
            })
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
            .await
            .expect("the memory was gathered")
            .unwrap();
        // A child is launched (its ceiling recorded), and that ceiling changes.
        let child = ThreadId::new("thr_child_of_someone");
        for ceiling in [MemoryAccessCeiling::Read, MemoryAccessCeiling::None] {
            host.inner
                .memory
                .set_thread_ceiling(child.clone(), ceiling)
                .await
                .unwrap();
        }
        release_tx.send(()).unwrap();
        sent.await.unwrap();
        assert_eq!(
            memory_call_shape(&fake, &tid),
            ["start", "turn"],
            "another thread's ceiling restarted this session"
        );
        let first = memory_start_prompts(&fake)[0].clone();
        assert!(first.contains("<goat_memory"), "{first}");
        let turn = fake.turn_texts(&tid)[0].clone();
        assert!(
            turn.contains("<recalled_memories") && turn.contains("/mesh/memory"),
            "another thread's ceiling dropped this turn's recall: {turn}"
        );
        host.shutdown().await;
    }

    /// P0-01.8 (review R1 P1): a frozen block persisted for a conversation is never reused once
    /// memory was turned off (and on again) or the thread's ceiling changed, also when no session
    /// was live at the change (idle stop, crash, a failed replacement start): the resumed session
    /// builds its memory afresh under the current policy.
    #[tokio::test]
    async fn a_resumed_session_never_reuses_a_block_built_before_a_policy_change() {
        use crate::api::WsHost;
        use goat2_contracts::{ClientFrame, MemoryAccessCeiling};
        for off_and_on in [true, false] {
            let (dir, fake, host, tid) = memory_host("- OLD_POLICY_FACT.\n").await;
            memory_turn(&host, &fake, &tid, "durable-1", "hello there", 1).await;
            memory_turn_done(&host, &fake, &tid).await;
            // The engine process goes away: no live session sees the change below.
            assert!(fake.crash(&tid, "gone"));
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while host.inner.sessions.lock().unwrap().contains_key(&tid) {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the session ended");
            if off_and_on {
                for (id, on) in [("durable-off", false), ("durable-on", true)] {
                    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
                        "type": "update_settings",
                        "reqId": "r",
                        "clientRequestId": id,
                        "memoryEnabled": on
                    }))
                    .unwrap();
                    host.command(frame).await.unwrap();
                }
            } else {
                host.inner
                    .memory
                    .set_thread_ceiling(tid.clone(), MemoryAccessCeiling::Read)
                    .await
                    .unwrap();
            }
            std::fs::write(dir.path().join("memory/USER.md"), "- NEW_POLICY_FACT.\n").unwrap();
            memory_turn(&host, &fake, &tid, "durable-2", "hello again", 2).await;
            let starts = memory_start_prompts(&fake);
            assert_eq!(starts.len(), 2, "off_and_on={off_and_on}");
            assert!(starts[0].contains("OLD_POLICY_FACT"), "{}", starts[0]);
            assert!(
                starts[1].contains("<goat_memory")
                    && starts[1].contains("NEW_POLICY_FACT")
                    && !starts[1].contains("OLD_POLICY_FACT"),
                "off_and_on={off_and_on}: the resumed session reused the block built before the change: {}",
                starts[1]
            );
            host.shutdown().await;
        }
    }

    /// P0-01.8 (review R1 P1): memory turned off between the actor's two checks (the turn's
    /// memory, the session's frozen memory) still keeps the turn off the old session.
    #[tokio::test]
    async fn memory_off_between_the_actor_checks_still_keeps_the_turn_off_the_old_session() {
        use crate::api::WsHost;
        use goat2_contracts::ClientFrame;
        let (_dir, fake, host, tid) = memory_host("- Prefers Rust and strict gates.\n").await;
        memory_turn(&host, &fake, &tid, "between-1", "hello there", 1).await;
        memory_turn_done(&host, &fake, &tid).await;
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        super::super::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                format!("session-check-pause:{tid}"),
                super::super::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        let sent = {
            let (host, fake, tid) = (host.clone(), fake.clone(), tid.clone());
            tokio::spawn(async move {
                memory_turn(
                    &host,
                    &fake,
                    &tid,
                    "between-2",
                    "Where does Pen 2 memory sync mount?",
                    2,
                )
                .await
            })
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
            .await
            .expect("between the checks")
            .unwrap();
        let off: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": "between-off",
            "memoryEnabled": false
        }))
        .unwrap();
        host.command(off).await.unwrap();
        release_tx.send(()).unwrap();
        sent.await.unwrap();
        assert_eq!(
            memory_call_shape(&fake, &tid),
            ["start", "turn", "shutdown", "start", "turn"],
            "the turn went on the session that carries memory"
        );
        let starts = memory_start_prompts(&fake);
        assert!(!starts[1].contains("<goat_memory"), "{}", starts[1]);
        let turn = fake.turn_texts(&tid)[1].clone();
        assert!(!turn.contains("<recalled_memories"), "{turn}");
        host.shutdown().await;
    }

    /// Memory v2 Invariant #6 + §4.1/§4.2 end-to-end actor proof:
    /// - Frozen L1 `<goat_memory l1_hash="...">` stays identical across turns of an open session
    ///   even when `USER.md` / `MEMORY.md` are edited on disk mid-session, and NEVER injects
    ///   `TAXONOMY.md`.
    /// - Per-turn `<recalled_memories id="...">` appends only to the latest turn input, never
    ///   re-injects already-injected chunk IDs on turn 2, skips bare `/compact`, and records both
    ///   `Provided` and `Recalled` receipts.
    #[tokio::test]
    async fn memory_v2_frozen_l1_per_turn_recall_dedup_receipts_and_slash_skip() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{
            ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
            TurnMemoryEntryKind,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(
            mem_root.join("USER.md"),
            "- Prefers Rust and strict gates.\n",
        )
        .unwrap();
        std::fs::write(mem_root.join("MEMORY.md"), "- Always run fresh tests.\n").unwrap();
        std::fs::write(
            mem_root.join("TAXONOMY.md"),
            "- Filing taxonomy NEVER_INJECT_TAXONOMY_E2E.\n",
        )
        .unwrap();
        std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---\nid: 01JE9ACTOR0000000000000001\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
        )
        .unwrap();

        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.inner.memory.rebuild_index().await.unwrap();

        let created = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "mem-v2-create".into(),
                kind: ThreadKind::User,
                title: Some("Memory v2 e2e".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        let tid = created.thread_id.unwrap();

        // Turn 1: triggers session start (frozen L1) + per-turn recall of projects/goat2.md.
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "mem-v2-in-1".into(),
            thread_id: tid.clone(),
            text: "Where does Pen 2 memory sync mount?".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.active_turn(&tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 1 active");

        let starts = fake.start_instructions();
        assert_eq!(starts.len(), 1);
        let sys_prompt = starts[0]
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_deref())
            .expect("append_system_prompt set");
        assert!(sys_prompt.contains("<goat_memory l1_hash=\""));
        assert!(sys_prompt.contains("Prefers Rust and strict gates."));
        assert!(sys_prompt.contains("Always run fresh tests."));
        assert!(!sys_prompt.contains("NEVER_INJECT_TAXONOMY_E2E"));
        assert!(!sys_prompt.contains("TAXONOMY.md"));

        let turn1_text = fake.turn_texts(&tid)[0].clone();
        assert!(
            turn1_text.contains("<recalled_memories id=\"")
                && turn1_text.contains("projects/goat2.md#L")
                && turn1_text.contains("/mesh/memory"),
            "turn 1 should receive appended <recalled_memories>: {turn1_text}"
        );

        // Both Provided and Recalled receipts captured on turn 1.
        let receipts1 = host.inner.memory.thread_turn_receipts(&tid);
        assert_eq!(receipts1.len(), 1);
        assert!(
            receipts1[0]
                .entries
                .iter()
                .any(|e| e.kind == TurnMemoryEntryKind::Provided),
            "Provided receipt missing"
        );
        assert!(
            receipts1[0]
                .entries
                .iter()
                .any(|e| e.kind == TurnMemoryEntryKind::Recalled),
            "Recalled receipt missing"
        );

        assert!(fake.finish_turn(&tid, "It mounts on /mesh/memory."));
        tokio::time::timeout(Duration::from_secs(5), async {
            while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 1 settled");

        // Mutate USER.md on disk mid-session: frozen session L1 must NOT reload or restart session.
        std::fs::write(
            mem_root.join("USER.md"),
            "- MID_SESSION_MUTATION_MUST_NOT_BUST_CACHE.\n",
        )
        .unwrap();

        // Turn 2: asking the same query again must NOT re-inject the already-injected chunk ID!
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "mem-v2-in-2".into(),
            thread_id: tid.clone(),
            text: "Confirm where Pen 2 memory sync mounts again?".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.turn_texts(&tid).len() < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 2 active");
        assert_eq!(
            host.inner.memory.model_manager().active_sessions(),
            1,
            "second turn on same engine session must not double-increment Bekko active_sessions"
        );

        // Still the exact same 1 engine session (prompt cache frozen, zero L1 reload).
        assert_eq!(fake.start_instructions().len(), 1);
        let turn2_text = fake.turn_texts(&tid)[1].clone();
        assert!(
            !turn2_text.contains("<recalled_memories"),
            "already-injected chunk must NOT be re-injected on turn 2: {turn2_text}"
        );
        assert!(fake.finish_turn(&tid, "Confirmed."));
        tokio::time::timeout(Duration::from_secs(5), async {
            while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 2 settled");

        // Turn 3: bare `/compact` slash command skips recall completely.
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "mem-v2-in-3".into(),
            thread_id: tid.clone(),
            text: "/compact".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.turn_texts(&tid).len() < 3 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 3 active");
        assert_eq!(fake.turn_texts(&tid)[2], "/compact");
        assert!(fake.finish_turn(&tid, "Compacted."));
        host.shutdown().await;
    }

    /// Memory v2 bidirectional bot isolation + zero duplicate standing notes + post-run extraction
    /// proof: the completed run's digest reaches M3's extractor and lands ONLY in bot-local
    /// episodic memory.
    #[tokio::test]
    async fn memory_v2_isolated_bot_and_post_run_extraction_stays_bot_local() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{
            ClientFrame, FileChangeDetail, InputMode, ItemId, ThreadStatus, TurnItem, TurnItemBody,
            TurnItemStatus,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(mem_root.join("USER.md"), "- SHARED_USER_SECRET_42.\n").unwrap();
        std::fs::write(mem_root.join("MEMORY.md"), "- SHARED_GLOBAL_RULE_42.\n").unwrap();
        std::fs::write(
            mem_root.join("projects/canary.md"),
            "## Current\n- Shared canary_secret_project uses Kubernetes.\n",
        )
        .unwrap();

        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let main = host.bots_snapshot()[0].clone();
        // Enable bidirectional shared-memory isolation on this bot.
        crate::bot::commands::set_bot_exclude_shared_memory(&host, &main.bot_id, true)
            .await
            .expect("isolate bot");

        // Write bot-only Memory v2 file + legacy file containing BOTH a duplicated note and a
        // distinct legacy note to prove lossless auto-migration into canonical
        // `<dataDir>/memory/bots/<botId>/MEMORY.md` with zero double-injection in Standing notes.
        let v2_bot_path = crate::bot::notes::v2_notes_path(dir.path(), main.bot_id.as_str());
        std::fs::create_dir_all(v2_bot_path.parent().unwrap()).unwrap();
        std::fs::write(
            &v2_bot_path,
            "## Current\n<!-- fact:ops.canary observed:2026-11-30 src:user -->\n- Bot-only rule: run canary_secret_project verification in Seoul.\n",
        )
        .unwrap();
        let legacy_bot_path =
            crate::bot::notes::legacy_notes_path(dir.path(), main.bot_id.as_str());
        crate::bot::notes::append(
            &legacy_bot_path,
            "Bot-only rule: run canary_secret_project verification in Seoul.",
            "2026-11-30",
            None,
            None,
        )
        .unwrap();
        crate::bot::notes::append(
            &legacy_bot_path,
            "DISTINCT_LEGACY_NOTE_STILL_PRESERVED",
            "2026-11-30",
            None,
            None,
        )
        .unwrap();
        // Trigger canonical resolution/migration before rebuilding the index.
        let _ = crate::bot::notes::resolved_notes_path(dir.path(), main.bot_id.as_str());
        assert!(!legacy_bot_path.exists());
        host.inner.memory.rebuild_index().await.unwrap();

        let tid = main.session_thread_id.clone();
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "iso-bot-in-1".into(),
            thread_id: tid.clone(),
            text: "Check canary_secret_project verification steps; always verify in Seoul first."
                .into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.active_turn(&tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("bot turn active");

        // 1. Frozen L1 has ONLY bots/<botId>/MEMORY.md (zero shared USER.md or MEMORY.md).
        let bot_starts = fake.start_instructions();
        let sys_prompt = bot_starts[0]
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_deref())
            .expect("append_system_prompt");
        assert!(sys_prompt.contains(&format!("scope=\"bot:{}\"", main.bot_id)));
        assert!(sys_prompt.contains("Bot-only rule: run canary_secret_project verification"));
        assert!(
            sys_prompt.contains("DISTINCT_LEGACY_NOTE_STILL_PRESERVED"),
            "migrated legacy note must be delivered in canonical L1: {sys_prompt}"
        );
        assert!(!sys_prompt.contains("SHARED_USER_SECRET_42"));
        assert!(!sys_prompt.contains("SHARED_GLOBAL_RULE_42"));

        // 2. First-turn brief suppresses lines already delivered by L1 (zero double-injection);
        //    recall includes ONLY [Bot] (zero [Shared]).
        let turn_text = fake.turn_texts(&tid)[0].clone();
        let standing_section = turn_text
            .split("## Standing notes\n")
            .nth(1)
            .and_then(|s| s.split("\n\n## Journal\n").next())
            .expect("Standing notes section present");
        assert!(
            !standing_section.contains("canary_secret_project"),
            "duplicate L1 line must be omitted from Standing notes: {standing_section}"
        );
        assert!(
            !standing_section.contains("DISTINCT_LEGACY_NOTE_STILL_PRESERVED"),
            "migrated L1 line must not be double-injected in Standing notes: {standing_section}"
        );
        assert!(!turn_text.contains("projects/canary.md"));
        assert!(!turn_text.contains("[Shared"));

        // 3. Emit a FileChange item during the run, then finish the turn.
        let active_turn_id = fake.active_turn(&tid).unwrap();
        assert!(fake.emit(
            &tid,
            EngineEvent::ItemCompleted {
                turn_id: active_turn_id,
                item: Box::new(TurnItem {
                    id: ItemId::new("fc-1"),
                    thread_id: tid.clone(),
                    run_id: None,
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: 1,
                    status: TurnItemStatus::Completed,
                    title: None,
                    started_at: Some(crate::util::now_rfc3339()),
                    completed_at: Some(crate::util::now_rfc3339()),
                    updated_at: crate::util::now_rfc3339(),
                    body: TurnItemBody::FileChange {
                        file_name: "deploy/canary.yaml".into(),
                        additions: Some(2),
                        deletions: Some(0),
                        diff_str: Some("RAW_DIFF_SHOULD_NEVER_BE_IN_DIGEST".into()),
                        patch: None,
                        patch_omitted: None,
                        changes: Some(vec![FileChangeDetail {
                            operation: "edit".into(),
                            path: "deploy/canary.yaml".into(),
                            old_path: None,
                            file_type: None,
                            mime_type: None,
                        }]),
                    },
                }),
                locator: None,
            },
        ));
        assert!(fake.finish_turn(&tid, "Canary verification complete."));

        tokio::time::timeout(Duration::from_secs(5), async {
            while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("bot turn settled");

        // 4. The completed run's digest reached M3's extractor: the durable user statement lands in
        //    bot-local episodic memory with its touched path (never the raw diff) and nothing is
        //    written to shared `episodic/`.
        let bot_episodic = mem_root
            .join("bots")
            .join(goat2_memory::paths::sanitize_slug(main.bot_id.as_str()))
            .join("episodic");
        let read_tree = |root: &std::path::Path| -> String {
            let mut out = String::new();
            let Ok(days) = std::fs::read_dir(root) else {
                return out;
            };
            for day in days.flatten() {
                if let Ok(files) = std::fs::read_dir(day.path()) {
                    for file in files.flatten() {
                        out.push_str(&std::fs::read_to_string(file.path()).unwrap_or_default());
                    }
                }
            }
            out
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            while !read_tree(&bot_episodic).contains("always verify in Seoul first") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("post-run extraction wrote bot-local episodic memory");
        let bot_shards = read_tree(&bot_episodic);
        assert!(bot_shards.contains("src:user"));
        assert!(bot_shards.contains("deploy/canary.yaml"));
        assert!(!bot_shards.contains("RAW_DIFF_SHOULD_NEVER_BE_IN_DIGEST"));
        assert!(!read_tree(&mem_root.join("episodic")).contains("always verify in Seoul first"));

        host.shutdown().await;
    }

    /// F1 regression test: a `Worker` thread started by an isolated bot (`exclude_shared_memory = true`)
    /// MUST inherit the owning bot's isolation — zero `USER.md`/`MEMORY.md` in L1, zero `[Shared]`
    /// per-turn recall, and `exclude_shared_memory == true` on its post-run digest.
    #[tokio::test]
    async fn memory_v2_worker_of_isolated_bot_cannot_read_or_recall_shared_memory() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{
            ClientFrame, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(mem_root.join("USER.md"), "- SHARED_USER_TOP_SECRET.\n").unwrap();
        std::fs::write(mem_root.join("MEMORY.md"), "- SHARED_GLOBAL_TOP_SECRET.\n").unwrap();
        std::fs::write(
            mem_root.join("projects/omega.md"),
            "## Current\n<!-- fact:omega observed:2026-12-01 src:user -->\n- Shared omega_project_secret lives in Seoul vault.\n",
        )
        .unwrap();

        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let main = host.bots_snapshot()[0].clone();
        crate::bot::commands::set_bot_exclude_shared_memory(&host, &main.bot_id, true)
            .await
            .expect("isolate parent bot");
        let v2_bot_path = crate::bot::notes::v2_notes_path(dir.path(), main.bot_id.as_str());
        std::fs::create_dir_all(v2_bot_path.parent().unwrap()).unwrap();
        std::fs::write(
            &v2_bot_path,
            "## Current\n<!-- fact:ops.omega observed:2026-12-01 src:user -->\n- Bot-local omega_project_secret checklist.\n",
        )
        .unwrap();
        host.inner.memory.rebuild_index().await.unwrap();

        // Launch a Worker thread whose parent is the isolated bot's session thread.
        let worker_tid = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "iso-worker-1".into(),
                kind: ThreadKind::Worker,
                title: Some("Isolated bot worker".into()),
                bot_id: None,
                parent: Some(main.session_thread_id.clone()),
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: Some("Inspect omega_project_secret checklist".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.active_turn(&worker_tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker turn active");

        let starts = fake.start_instructions();
        let sys_prompt = starts[0]
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_deref())
            .expect("append_system_prompt");
        assert!(!sys_prompt.contains("SHARED_USER_TOP_SECRET"));
        assert!(!sys_prompt.contains("SHARED_GLOBAL_TOP_SECRET"));
        assert!(sys_prompt.contains(&format!("scope=\"bot:{}\"", main.bot_id)));

        let turn_text = fake.turn_texts(&worker_tid)[0].clone();
        assert!(!turn_text.contains("projects/omega.md"));
        assert!(!turn_text.contains("Seoul vault"));
        assert!(!turn_text.contains("[Shared"));

        assert!(fake.finish_turn(&worker_tid, "Worker done."));
        tokio::time::timeout(Duration::from_secs(5), async {
            while host.store().card(&worker_tid).unwrap().status != ThreadStatus::Idle {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker settled");
        host.shutdown().await;
    }

    /// F5 regression test: resuming the same provider conversation (`EngineRef`) after an engine
    /// restart preserves the exact frozen L1 (`l1_hash` + `rendered`) and `recalled_chunks` dedup
    /// set even when `USER.md` was modified on disk in between.
    #[tokio::test]
    async fn memory_v2_resumed_session_preserves_frozen_l1_hash_and_dedup_across_restart() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{
            ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(mem_root.join("USER.md"), "- ORIGINAL_FROZEN_USER_FACT.\n").unwrap();
        std::fs::write(
            mem_root.join("projects/quartz.md"),
            "---\nid: 01JE9QUARTZ000000000000001\nkind: project\n---\n\n## Current\n<!-- fact:quartz observed:2026-12-01 src:user -->\n- Quartz cluster runs on port 9443.\n",
        )
        .unwrap();

        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.inner.memory.rebuild_index().await.unwrap();

        let tid = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "resume-create".into(),
                kind: ThreadKind::User,
                title: Some("Resume stability".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: Some("Which port does Quartz cluster run on?".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.active_turn(&tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 1 active");
        assert_eq!(
            host.inner.memory.model_manager().active_sessions(),
            1,
            "active engine session must increment Bekko active_sessions"
        );
        assert!(fake.turn_texts(&tid)[0].contains("port 9443"));
        assert!(fake.finish_turn(&tid, "Port 9443."));
        tokio::time::timeout(Duration::from_secs(5), async {
            while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 1 settled");

        // Wait for the detached sidecar write to land, mutate USER.md on disk, and mark the live
        // engine session exited so the next turn resumes the same `EngineRef`.
        let sidecar = mem_root.join(".sessions").join(format!(
            "{}.json",
            goat2_memory::paths::sanitize_slug(tid.as_str())
        ));
        tokio::time::timeout(Duration::from_secs(3), async {
            while !sidecar.is_file() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("session sidecar persisted");

        std::fs::write(
            mem_root.join("USER.md"),
            "- MUTATED_AFTER_STOP_MUST_NOT_BUST_RESUMED_CACHE.\n",
        )
        .unwrap();
        fake.mark_exited(&tid);

        // Turn 2 resumes the same `EngineRef`: must keep the EXACT same frozen L1 (`l1_hash` +
        // original fact) and MUST NOT re-inject the already-recalled Quartz chunk!
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "resume-in-2".into(),
            thread_id: tid.clone(),
            text: "Confirm Quartz cluster port again?".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.turn_texts(&tid).len() < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 2 active");
        assert_eq!(
            host.inner.memory.model_manager().active_sessions(),
            1,
            "resumed engine session must increment Bekko active_sessions"
        );

        let starts = fake.start_instructions();
        assert_eq!(starts.len(), 2, "resumed engine started second process");
        assert_eq!(
            starts[0]
                .as_ref()
                .and_then(|i| i.append_system_prompt.as_deref()),
            starts[1]
                .as_ref()
                .and_then(|i| i.append_system_prompt.as_deref()),
            "resumed session must preserve identical frozen L1 block and l1_hash"
        );
        assert!(
            !fake.turn_texts(&tid)[1].contains("<recalled_memories"),
            "resumed session must preserve recalled_chunks dedup set: {}",
            fake.turn_texts(&tid)[1]
        );
        assert!(fake.finish_turn(&tid, "Confirmed."));
        tokio::time::timeout(Duration::from_secs(5), async {
            while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn 2 settled");
        assert!(fake.crash(&tid, "session ended"));
        tokio::time::timeout(Duration::from_secs(3), async {
            while host.inner.memory.model_manager().active_sessions() != 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("exited session must decrement Bekko active_sessions back to 0");
        host.shutdown().await;
        assert_eq!(
            host.inner.memory.model_manager().active_sessions(),
            0,
            "host shutdown must leave zero leaked Bekko active_sessions"
        );
    }

    #[tokio::test]
    async fn dynamic_capability_delta_injects_cua_and_screen_code_on_enable_and_preserves_on_decline()
     {
        use crate::api::WsHost;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::fake::FakeApp;
        use crate::stall::StallRecorder;
        use crate::store::{LaneAStore, ThreadStore};
        use goat2_contracts::{ClientFrame, LogEvent, ModelSelection, ThreadStatus};
        use std::time::Duration;

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().to_path_buf();
        let (store, _) = LaneAStore::open(&data).unwrap();
        let store = Arc::new(store);
        let fake = FakeEngine::new(FakeScript {
            auto_finish: true,
            turn_ms: 10,
            ..FakeScript::default()
        });
        let mut opts = crate::core::HostOptions::new(data.clone(), 1, "t".into(), "/tmp".into());
        opts.memory_sample = Duration::from_secs(3600);
        opts.app_engine = Some(Arc::new(FakeApp::new()));
        let host = crate::core::Host::open(
            opts,
            store.clone(),
            Arc::new(fake.clone()),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        // Start with Computer Use disabled in settings.
        let disable_cua: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "cua-off-0",
            "clientRequestId": "cua-off-0",
            "computerUseEnabled": false
        }))
        .unwrap();
        host.command(disable_cua).await.unwrap();
        assert!(!host.inner.settings.get().computer_use_enabled);

        let resp = host
            .command(ClientFrame::StartThread {
                interaction_mode: None,
                attachments: None,
                context_records: None,
                machine: None,
                req_id: "start-dyn".into(),
                client_request_id: "start-dyn".into(),
                kind: ThreadKind::User,
                title: Some("dyn-cap".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: Some("first turn".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        let tid = resp.thread_id.expect("thread_id");

        let wait_attempts_and_idle = |count: usize| {
            let fake = fake.clone();
            let host = host.clone();
            let tid = tid.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(10), async {
                    loop {
                        let matching: Vec<Vec<String>> = fake
                            .turn_attempts()
                            .into_iter()
                            .filter(|(id, _)| id == &tid)
                            .map(|(_, texts)| texts)
                            .collect();
                        let idle = host
                            .store()
                            .card(&tid)
                            .is_some_and(|c| c.status == ThreadStatus::Idle);
                        if matching.len() >= count && idle {
                            return matching;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("timed out waiting for turn attempts and idle")
            }
        };

        let send_turn = |req_id: &str, text: &str| {
            let host = host.clone();
            let tid = tid.clone();
            let req = req_id.to_owned();
            let txt = text.to_owned();
            async move {
                let _ = crate::core::commands::ask(&host, &tid, |tx| {
                    Msg::Input(
                        NewInput {
                            created_by: None,
                            sender_thread_id: None,
                            creation_source: None,
                            from: InputSource::User,
                            kind: None,
                            source: None,
                            request_hash: None,
                            mode: Some(InputMode::Followup),
                            text: txt,
                            attachments: Vec::new(),
                            context_records: Vec::new(),
                            client_request_id: req,
                            caller_run: None,
                            target_boundary: None,
                            model_override: None,
                        },
                        tx,
                    )
                })
                .await
                .unwrap();
            }
        };

        // Turn 1: computerUseEnabled=false -> session instructions omit <computer_use>,
        // GOAT_CUA_ENABLED="off", and turn 1 has no capability delta.
        let attempts = wait_attempts_and_idle(1).await;
        let prompt = fake
            .start_instructions()
            .into_iter()
            .next()
            .flatten()
            .and_then(|i| i.append_system_prompt)
            .unwrap_or_default();
        assert!(
            !prompt.contains("<computer_use>"),
            "session started with computerUseEnabled=false must omit <computer_use>: {prompt}"
        );
        assert!(prompt.contains("<screen_code>"), "{prompt}");
        let start_env: std::collections::BTreeMap<_, _> =
            fake.start_skills()[0].safe_env().into_iter().collect();
        assert_eq!(
            start_env.get("GOAT_CUA_ENABLED").map(String::as_str),
            Some("off")
        );
        assert_eq!(attempts[0][0], "first turn");

        // Toggle computerUseEnabled=true mid-thread, and make the next turn Decline first!
        let enable_cua: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "cua-on-1",
            "clientRequestId": "cua-on-1",
            "computerUseEnabled": true
        }))
        .unwrap();
        host.command(enable_cua).await.unwrap();
        assert!(host.inner.settings.get().computer_use_enabled);

        fake.push_turn_result(
            &tid,
            TurnStartResult::Declined {
                reason: "transient engine busy".into(),
            },
        );
        send_turn("turn-2-declined", "please click the button").await;
        let (attempts, resend_req_id) = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let matching: Vec<Vec<String>> = fake
                    .turn_attempts()
                    .into_iter()
                    .filter(|(id, _)| id == &tid)
                    .map(|(_, texts)| texts)
                    .collect();
                let open_resend = store.fold(&tid).and_then(|fold| {
                    fold.open_requests
                        .into_iter()
                        .find(|r| r.request_id.as_str().starts_with("resend:"))
                        .map(|r| r.request_id)
                });
                if matching.len() >= 2
                    && let Some(req_id) = open_resend
                {
                    return (matching, req_id);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("timed out waiting for declined turn and resend request");
        // Joined part by part, as production builds them (native separators on Windows).
        let builtin = data.join("builtin-skills");
        let expected_sc_path = builtin.join("screen-code").join("SKILL.md");
        let expected_cua_path = builtin.join("computer-use").join("SKILL.md");
        assert!(expected_sc_path.is_file());
        assert!(expected_cua_path.is_file());
        let expected_sc_hint = format!(
            "Guide: {} (read when needed or on error).",
            crate::skills::compress_path_for_prompt(&expected_sc_path)
        );
        assert!(
            attempts[1][0].contains("<goat_capability_update>"),
            "{}",
            attempts[1][0]
        );
        assert!(
            attempts[1][0].contains("<computer_use>"),
            "{}",
            attempts[1][0]
        );
        assert!(
            attempts[1][0].contains(&expected_sc_hint),
            "{}",
            attempts[1][0]
        );

        // Resend the declined turn: because the previous turn Declined, injected_caps MUST NOT
        // have advanced, so the retried turn still receives the <goat_capability_update> delta!
        host.command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "resolve-resend".into(),
            client_request_id: "resolve-resend".into(),
            thread_id: tid.clone(),
            request_id: resend_req_id,
            outcome: goat2_contracts::RequestOutcome::Resend,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .unwrap();
        let attempts = wait_attempts_and_idle(3).await;
        assert!(
            attempts[2][0].contains("<goat_capability_update>"),
            "declined turn must preserve capability delta for retry: {}",
            attempts[2][0]
        );
        assert!(
            attempts[2][0].contains("<computer_use>"),
            "{}",
            attempts[2][0]
        );
        assert!(
            attempts[2][0].contains(&expected_sc_hint),
            "{}",
            attempts[2][0]
        );
        assert!(attempts[2][0].ends_with("please click the button"));

        // Persisted InputAccepted.text must remain clean (never mutated with capability delta).
        let persisted_texts: Vec<String> = store
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::InputAccepted(a) => Some(a.text),
                _ => None,
            })
            .collect();
        assert!(
            persisted_texts
                .iter()
                .any(|t| t == "please click the button")
        );
        assert!(
            persisted_texts
                .iter()
                .all(|t| !t.contains("<goat_capability_update>")),
            "persisted inputs must never contain capability delta: {persisted_texts:?}"
        );

        // Turn 4 with no capability change: must NOT repeat <goat_capability_update>.
        send_turn("turn-4-steady", "steady follow up").await;
        let attempts = wait_attempts_and_idle(4).await;
        assert_eq!(attempts[3][0], "steady follow up");

        // Turn 5 after shrinking (CUA OFF): no delta emitted, and injected_caps updates on accept.
        let disable_again: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "cua-off-2",
            "clientRequestId": "cua-off-2",
            "computerUseEnabled": false
        }))
        .unwrap();
        host.command(disable_again).await.unwrap();
        send_turn("turn-5-shrunk", "cua off turn").await;
        let attempts = wait_attempts_and_idle(5).await;
        assert_eq!(attempts[4][0], "cua off turn");

        // Turn 6 after re-enabling (CUA ON again): delta is cleanly re-announced.
        let enable_again: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "cua-on-3",
            "clientRequestId": "cua-on-3",
            "computerUseEnabled": true
        }))
        .unwrap();
        host.command(enable_again).await.unwrap();
        send_turn("turn-6-reenabled", "cua back on").await;
        let attempts = wait_attempts_and_idle(6).await;
        assert!(
            attempts[5][0].contains("<goat_capability_update>"),
            "re-enabling CUA should re-announce capability delta: {}",
            attempts[5][0]
        );
        assert!(
            attempts[5][0].contains("<computer_use>"),
            "{}",
            attempts[5][0]
        );

        host.shutdown().await;
    }

    /// A started host with one fake claudeAgent instance; runner replaces the platform's
    /// start-time sandbox probe when set.
    async fn claude_code_mode_host(
        dir: &std::path::Path,
        runner: Option<crate::core::SandboxProbeRunner>,
    ) -> (Host, crate::engine::fake::FakeEngine) {
        use crate::engine::EngineFactory;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::collections::BTreeMap;
        use std::time::Duration;

        let (store, _) = LaneAStore::open(dir).unwrap();
        let claude = FakeEngine::new(FakeScript::default());
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [(
            "claudeAgent".to_owned(),
            Arc::new(claude.clone()) as Arc<dyn EngineFactory>,
        )]
        .into_iter()
        .collect();
        let mut opts =
            crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
        opts.memory_sample = Duration::from_secs(3600);
        opts.sandbox_probe_runner = runner;
        let host = crate::core::Host::open_with_factories(
            opts,
            Arc::new(store),
            factories,
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        (host, claude)
    }

    /// Starts a claudeAgent thread and returns the system prompt its session started with.
    async fn start_claude_code_mode_thread(
        host: &Host,
        claude: &crate::engine::fake::FakeEngine,
    ) -> String {
        use crate::api::WsHost;
        use goat2_contracts::{ClientFrame, ModelSelection};
        use std::time::Duration;

        let _resp = host
            .command(ClientFrame::StartThread {
                interaction_mode: None,
                attachments: None,
                context_records: None,
                machine: None,
                req_id: "start-claude-cm".into(),
                client_request_id: "start-claude-cm".into(),
                kind: ThreadKind::User,
                title: Some("claude-cm".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "claudeAgent".into(),
                    model: "claude-sonnet-4-6".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: Some("use code mode".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(first) = claude.start_instructions().into_iter().next() {
                    return first
                        .and_then(|i| i.append_system_prompt)
                        .unwrap_or_default();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("claude session start")
    }

    #[tokio::test]
    async fn code_mode_skill_materializes_at_start_and_injects_pointer_for_claude_driver() {
        use std::collections::BTreeMap;
        use std::time::Duration;

        // Windows lists code mode only after the AppContainer first-run probe passed, and the
        // probe spawns the real helper.
        #[cfg(windows)]
        crate::screen::test_support::ensure_helper();
        let dir = tempfile::tempdir().unwrap();
        let (host, claude) = claude_code_mode_host(dir.path(), None).await;
        // The start-time probe runs off the request path; wait for its recorded outcome (the
        // timeout only guards against a hang, the probe has its own deadline).
        tokio::time::timeout(
            Duration::from_secs(180),
            host.sandbox_probe().wait_settled(),
        )
        .await
        .expect("sandbox probe settles");
        assert_eq!(host.sandbox_probe().gate_reason(), None);

        let prompt = start_claude_code_mode_thread(&host, &claude).await;

        let skills = claude.start_skills();
        assert_eq!(skills.len(), 1);
        let cm_path = skills[0]
            .code_mode_skill_path
            .as_ref()
            .expect("code-mode skill path materialized");
        assert!(cm_path.is_file());
        let env: BTreeMap<_, _> = skills[0].safe_env().into_iter().collect();
        assert_eq!(
            env.get("GOAT_CODE_MODE_SKILL").map(String::as_str),
            Some("on")
        );
        assert_eq!(
            env.get("GOAT_CODE_MODE_SKILL_PATH").map(String::as_str),
            Some(cm_path.to_string_lossy().as_ref())
        );
        assert!(prompt.contains("<code_mode>"), "{prompt}");
        let expected_cm_path = crate::skills::compress_path_for_prompt(cm_path);
        assert!(
            prompt.contains(&format!("Guide: {expected_cm_path} (when needed)."))
                || prompt.contains("Guide: [r0]/code-mode/SKILL.md (when needed)."),
            "{prompt}"
        );

        host.shutdown().await;
    }

    /// A sandbox_probe.json left in the data dir (what an earlier build wrote, or a forgery) does
    /// not turn code mode on: the host deletes it, and until this start's probe passes the gate
    /// says pending and no code-mode skill is offered.
    #[tokio::test]
    async fn a_forged_probe_file_does_not_enable_code_mode_before_the_probe_passes() {
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let forged = dir
            .path()
            .join(crate::screen::win_sandbox::LEGACY_PROBE_CACHE_FILE);
        std::fs::write(
            &forged,
            r#"{"version":1,"sandbox":"win-appcontainer-v1","helperSha256":"x","osBuild":"y"}"#,
        )
        .unwrap();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let release_rx = std::sync::Mutex::new(Some(release_rx));
        let runner: crate::core::SandboxProbeRunner = Arc::new(move |state, _helper| {
            let release = release_rx.lock().unwrap().take();
            Box::pin(async move {
                let run = state
                    .probe_once(Duration::from_secs(3600), move || async move {
                        if let Some(release) = release {
                            let _ = release.await;
                        }
                        Ok(())
                    })
                    .await;
                match run.outcome {
                    crate::screen::win_sandbox::SandboxProbeOutcome::Ok => Ok(()),
                    crate::screen::win_sandbox::SandboxProbeOutcome::Failed(reason) => Err(reason),
                }
            })
        });
        let (host, claude) = claude_code_mode_host(dir.path(), Some(runner)).await;
        assert!(
            !forged.exists(),
            "the old probe file is deleted at host open"
        );
        assert_eq!(
            host.sandbox_probe().gate_reason().as_deref(),
            Some(crate::screen::win_sandbox::PROBE_PENDING_REASON)
        );
        let prompt = start_claude_code_mode_thread(&host, &claude).await;
        assert_eq!(claude.start_skills()[0].code_mode_skill_path, None);
        assert!(!prompt.contains("<code_mode>"), "{prompt}");

        // The probe passes: now the gate opens.
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(30), host.sandbox_probe().wait_settled())
            .await
            .expect("sandbox probe settles");
        assert_eq!(host.sandbox_probe().gate_reason(), None);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn failed_sandbox_probe_keeps_code_mode_off_and_surfaces_its_reason() {
        use std::time::Duration;

        const REASON: &str = "appcontainer_verify_failed: injected";
        let runner: crate::core::SandboxProbeRunner = Arc::new(|state, _helper| {
            Box::pin(async move {
                let run = state
                    .probe_once(Duration::from_secs(60), || async { Err(REASON.to_owned()) })
                    .await;
                match run.outcome {
                    crate::screen::win_sandbox::SandboxProbeOutcome::Ok => Ok(()),
                    crate::screen::win_sandbox::SandboxProbeOutcome::Failed(reason) => Err(reason),
                }
            })
        });
        let dir = tempfile::tempdir().unwrap();
        let (host, claude) = claude_code_mode_host(dir.path(), Some(runner)).await;
        tokio::time::timeout(Duration::from_secs(30), host.sandbox_probe().wait_settled())
            .await
            .expect("sandbox probe settles");
        assert_eq!(host.sandbox_probe().gate_reason().as_deref(), Some(REASON));

        // Code mode is not offered: no skill, no pointer, no code_mode guidance.
        let prompt = start_claude_code_mode_thread(&host, &claude).await;
        let skills = claude.start_skills();
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].code_mode_skill_path, None);
        assert!(!prompt.contains("<code_mode>"), "{prompt}");

        // The reason shows on the provider row (Auto code mode note)...
        let providers = host.providers_ready(Duration::from_secs(10)).await;
        let claude_row = providers
            .iter()
            .flatten()
            .find(|p| p.instance_id.as_str() == "claudeAgent")
            .expect("claudeAgent row");
        assert_eq!(
            claude_row.code_mode_note.as_deref(),
            Some(format!("Auto (currently Off: {REASON})").as_str())
        );

        // ...and in the host diagnostics log, written right after the outcome is recorded.
        let diag = host.diagnostics().expect("host diagnostics");
        let entry = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let found = diag
                    .host_log()
                    .recent(50, None, Some("sandbox"))
                    .into_iter()
                    .find(|e| e.level == crate::diagnostics::HostLogLevel::Warn);
                if let Some(entry) = found {
                    return entry;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("sandbox probe failure in the host log");
        assert_eq!(entry.fields.unwrap()["reason"], REASON);

        host.shutdown().await;
    }

    #[tokio::test]
    async fn resolve_owning_bot_walks_launched_by_ancestors_and_enforces_mcp_isolation() {
        use crate::api::{
            Caller, ErrorCode, McpHost, MemoryForgetArgs, MemoryReadArgs, MemoryRememberArgs,
            MemorySearchArgs, SurfaceResult, WsHost,
        };
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use goat2_contracts::{
            ClientFrame, LaunchLineage, LaunchLineageKind, MemoryScope, ModelSelection,
            ProjectText, ProviderInstanceId, RuntimeMode,
        };

        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(mem_root.join("USER.md"), "- SHARED_LAUNCH_SECRET_99.\n").unwrap();
        std::fs::write(
            mem_root.join("projects/alpha.md"),
            "## Current\n- Shared alpha SHARED_LAUNCH_SECRET_99.\n",
        )
        .unwrap();

        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let main = host.bots_snapshot()[0].clone();
        crate::bot::commands::set_bot_exclude_shared_memory(&host, &main.bot_id, true)
            .await
            .expect("isolate bot");
        let v2_bot_path = crate::bot::notes::v2_notes_path(dir.path(), main.bot_id.as_str());
        std::fs::create_dir_all(v2_bot_path.parent().unwrap()).unwrap();
        std::fs::write(
            &v2_bot_path,
            "## Current\n- Bot-only SHARED_LAUNCH_SECRET_99.\n",
        )
        .unwrap();
        host.inner.memory.rebuild_index().await.unwrap();

        // 1. Create a Worker under the isolated bot.
        let worker_tid = host
            .command(ClientFrame::StartThread {
                context_records: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "iso-worker-launch-1".into(),
                interaction_mode: None,
                kind: ThreadKind::Worker,
                title: Some("Bot worker".into()),
                bot_id: None,
                parent: Some(main.session_thread_id.clone()),
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .expect("worker thread id");

        // 2. Synthesize a top-level User thread card whose `launched_by` points to that worker
        //    (multi-hop: launched User thread -> Worker -> isolated Bot).
        let launched_tid = host
            .command(ClientFrame::StartThread {
                context_records: None,
                attachments: None,
                machine: None,
                req_id: "r2".into(),
                client_request_id: "iso-launched-1".into(),
                interaction_mode: None,
                kind: ThreadKind::User,
                title: Some("Launched by bot worker".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .expect("launched thread id");

        let mut launched_card = host.store().card(&launched_tid).expect("launched card");
        launched_card.launched_by = Some(LaunchLineage {
            kind: LaunchLineageKind::Launch,
            thread_id: ProjectText::parse(worker_tid.as_str()).unwrap(),
            environment_id: None,
            environment_label: None,
            thread_title: Some("Bot worker".into()),
            via: None,
            work_kind: None,
            run_id: None,
        });

        let resolved = resolve_owning_bot(&host, &launched_card)
            .expect("launched_by chain must resolve owning isolated bot");
        assert_eq!(resolved.bot_id, main.bot_id);
        assert!(resolved.exclude_shared_memory);

        // 3. Cycle protection: self-referential `launched_by` terminates cleanly without looping.
        let mut cyclic_card = launched_card.clone();
        cyclic_card.launched_by = Some(LaunchLineage {
            kind: LaunchLineageKind::Launch,
            thread_id: ProjectText::parse(cyclic_card.id.as_str()).unwrap(),
            environment_id: None,
            environment_label: None,
            thread_title: None,
            via: None,
            work_kind: None,
            run_id: None,
        });
        assert!(resolve_owning_bot(&host, &cyclic_card).is_none());

        // 4. Verify live `Host::memory_*` MCP ops enforce the resolved bot isolation!
        let bot_caller = Caller {
            thread_id: main.session_thread_id.clone(),
            run_id: RunId::new("run-bot-mcp"),
            process_generation: 1,
            kind: ThreadKind::Bot,
        };
        let read_shared = host
            .memory_read(
                &bot_caller,
                MemoryReadArgs {
                    path: "USER.md".into(),
                    include_history: Some(false),
                },
            )
            .await;
        assert!(matches!(
            read_shared,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
        ));

        let remember_shared = host
            .memory_remember(
                &bot_caller,
                MemoryRememberArgs {
                    scope: MemoryScope::User,
                    text: "Should be denied".into(),
                    memory_id: None,
                    project_key: None,
                    source_id: None,
                    provenance: None,
                    client_request_id: None,
                },
            )
            .await;
        assert!(matches!(
            remember_shared,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
        ));

        let forget_unscoped = host
            .memory_forget(
                &bot_caller,
                MemoryForgetArgs {
                    memory_id: None,
                    sentence: Some("SHARED_LAUNCH_SECRET_99".into()),
                    source_id: None,
                    path: None,
                    client_request_id: None,
                },
            )
            .await;
        assert!(matches!(
            forget_unscoped,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
        ));

        let search = host
            .memory_search(
                &bot_caller,
                MemorySearchArgs {
                    query: "SHARED_LAUNCH_SECRET_99".into(),
                    scope_environment_id: None,
                    scope: None,
                    project_key: None,
                    thread_id: None,
                    limit: Some(10),
                },
            )
            .await;
        let SurfaceResult::Ok { value, .. } = search else {
            panic!("expected ok search, got {search:?}");
        };
        let res: goat2_contracts::MemorySearchResult = serde_json::from_value(value).unwrap();
        assert_eq!(res.hits.len(), 1);
        assert!(
            res.hits[0]
                .path
                .starts_with(&format!("bots/{}/", main.bot_id))
        );

        // Regression check for R2-P1-1: a Worker thread spawned by an ordinary User thread MUST
        // keep access to shared memory (not fail closed as an orphaned bot), whereas an orphaned
        // Worker whose card names a deleted bot_id MUST fail closed!
        let user_parent_tid = host
            .command(ClientFrame::StartThread {
                context_records: None,
                attachments: None,
                machine: None,
                req_id: "r-up".into(),
                client_request_id: "user-parent-1".into(),
                interaction_mode: None,
                kind: ThreadKind::User,
                title: Some("User parent".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .expect("user parent tid");

        let user_worker_tid = host
            .command(ClientFrame::StartThread {
                context_records: None,
                attachments: None,
                machine: None,
                req_id: "r-uw".into(),
                client_request_id: "user-worker-1".into(),
                interaction_mode: None,
                kind: ThreadKind::Worker,
                title: Some("User worker".into()),
                bot_id: None,
                parent: Some(user_parent_tid.clone()),
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .expect("user worker tid");

        let user_worker_card = host
            .store()
            .card(&user_worker_tid)
            .expect("user worker card");
        assert!(matches!(
            resolve_owning_bot_status(&host, &user_worker_card),
            OwningBotResolution::NotABot
        ));
        let user_worker_caller = Caller {
            thread_id: user_worker_tid,
            run_id: RunId::new("run-user-worker"),
            process_generation: 1,
            kind: ThreadKind::Worker,
        };
        std::fs::write(
            host.inner.memory.memory_root().join("MEMORY.md"),
            "# Global Operating Rules\n- Shared rule visible to user workers.\n",
        )
        .unwrap();
        let uw_read = host
            .memory_read(
                &user_worker_caller,
                MemoryReadArgs {
                    path: "MEMORY.md".into(),
                    include_history: Some(false),
                },
            )
            .await;
        assert!(
            matches!(uw_read, SurfaceResult::Ok { .. }),
            "worker started by an ordinary User thread must retain shared memory access: {uw_read:?}"
        );

        let orphaned_bot_worker_tid = host
            .command(ClientFrame::StartThread {
                context_records: None,
                attachments: None,
                machine: None,
                req_id: "r-obw".into(),
                client_request_id: "orphan-bot-worker-1".into(),
                interaction_mode: None,
                kind: ThreadKind::Worker,
                title: Some("Orphaned bot worker".into()),
                bot_id: Some(goat2_contracts::BotId::new("bot_deleted_ghost")),
                parent: Some(user_parent_tid),
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .expect("orphaned bot worker tid");

        let orphaned_card = host
            .store()
            .card(&orphaned_bot_worker_tid)
            .expect("orphaned card");
        assert!(matches!(
            resolve_owning_bot_status(&host, &orphaned_card),
            OwningBotResolution::OrphanedBot
        ));
        let orphaned_caller = Caller {
            thread_id: orphaned_bot_worker_tid,
            run_id: RunId::new("run-orphan"),
            process_generation: 1,
            kind: ThreadKind::Worker,
        };
        let orphan_read = host
            .memory_read(
                &orphaned_caller,
                MemoryReadArgs {
                    path: "MEMORY.md".into(),
                    include_history: Some(false),
                },
            )
            .await;
        assert!(
            matches!(
                orphan_read,
                SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
            ),
            "orphaned bot worker must fail closed on shared memory: {orphan_read:?}"
        );

        host.shutdown().await;
    }
}
