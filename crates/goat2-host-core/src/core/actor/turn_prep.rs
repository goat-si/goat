//! Input classification, plan support and the live capability mask a turn is prepared with.

use super::*;

/// True when a queued input is locally authored by a person or explicitly sent by an agent via
/// GOAT tools, and therefore allowed to carry `$skill` expansions and structured composer context.
pub(in crate::core) fn is_trusted_context_input(q: &QueuedInput) -> bool {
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
pub(in crate::core) struct ContextRecordGate {
    pub(super) thread: bool,
    pub(super) person_only: bool,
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
pub(in crate::core) fn is_native_skill_author(q: &QueuedInput) -> bool {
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
pub(super) fn is_agent_or_mcp_input(input: &NewInput) -> bool {
    input.created_by == Some(goat2_contracts::Actor::Agent)
        || input.creation_source == Some(goat2_contracts::CreationSource::Mcp)
        || matches!(input.from, InputSource::Child { .. })
}

pub(super) fn prepare_turn_source(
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

pub(in crate::core) fn effective_card_plan(host: &Host, card: &ThreadCard) -> bool {
    host.inner.opts.plan_mode_enabled
        && (crate::core::is_plan_mode_card(card)
            || (card.engine.interaction_mode.is_none()
                && host
                    .inner
                    .providers
                    .instance_launch_args_is_plan_mode(&card.engine.provider_instance_id)))
}

/// Fail closed for persisted or legacy Plan cards whose selected provider cannot enforce Plan.
pub(super) async fn unsupported_plan_reason(host: &Host, card: &ThreadCard) -> Option<String> {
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
pub(super) fn unsupported_plan_reason_now(host: &Host, card: &ThreadCard) -> Option<String> {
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

pub(super) fn ensure_compact_output_writable(meta: &mut goat2_contracts::CompactToolOutput) {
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
