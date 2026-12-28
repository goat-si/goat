//! Input classification, plan support and the live capability mask a turn is prepared with.

use super::*;
use goat2_host_channels::provenance::{self, ReplyDelivery};
use goat2_host_channels::slack::SlackChannelManager;
use goat2_host_ports::core::slack_origin::{self, ChannelOrigin};

pub use goat2_host_ports::connectors::provenance::{
    agent_send_mode, is_person_composed_input as is_person_composed,
};
pub(in crate::core) use goat2_host_ports::core::turn_prep::{
    is_native_skill_author, is_trusted_context_input,
};
pub(super) use goat2_host_ports::core::turn_prep::{plan_unsupported_msg, prepare_turn_source};

pub(super) fn is_person_queued(q: &QueuedInput) -> bool {
    is_person_composed(
        &q.source,
        q.created_by.as_ref(),
        q.sender_thread_id.as_ref(),
        q.creation_source.as_ref(),
    )
}

/// The screen hints of one delivered input. Only a person's own message lets the agent borrow a tab it names.
pub(super) fn hints_of(q: &QueuedInput) -> crate::screen::ScreenBindingHints {
    let hints = crate::screen::ScreenBindingHints::from_context_records(&q.context_records);
    if is_person_queued(q) {
        hints.from_person()
    } else {
        hints
    }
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
        (self.thread && is_trusted_context_input(q)) || (self.person_only && is_person_queued(q))
    }
}

/// True when an input comes from an agent, MCP tool call, or child wake rather than a human UI
/// send or system merge-back.
pub(super) fn is_agent_or_mcp_input(input: &NewInput) -> bool {
    input.created_by == Some(goat2_contracts::Actor::Agent)
        || input.creation_source == Some(goat2_contracts::CreationSource::Mcp)
        || matches!(input.from, InputSource::Child { .. })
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
    plan_unsupported_msg(provider, support.supported, support.reason.as_deref())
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
    plan_unsupported_msg(provider, support.supported, support.reason.as_deref())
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

/// The caller facts the channel tools' executors use, for the provenance notes.
fn channel_caller_access(host: &Host, id: &ThreadId) -> provenance::ChannelCallerAccess {
    let mut notes = goat2_host_channels::slack::tools::SlackLineage::default();
    let (caps, external) =
        crate::bot::capabilities::walk_capabilities(host, id, false, Some(&mut notes));
    let slack = match slack_origin::resolve(host.store().as_ref(), id) {
        slack_origin::SlackOrigin::Conversation(source) => {
            goat2_host_channels::slack::tools::accepted_target(&source)
        }
        slack_origin::SlackOrigin::Local | slack_origin::SlackOrigin::Denied => None,
    };
    provenance::ChannelCallerAccess::of(&notes.caller(!external), slack.as_ref(), caps)
}

/// The tools that read the room of each of `sources`, checked off this task within a deadline.
async fn check_read_tools(
    host: &Host,
    id: &ThreadId,
    sources: Vec<InputSource>,
) -> Vec<provenance::ReadTools> {
    let (count, host, id) = (sources.len(), host.clone(), id.clone());
    let checked = provenance::bounded_tool_check(move || {
        let access = channel_caller_access(&host, &id);
        let runtime = crate::channels::slack_runtime::runtime(&host);
        let slack = runtime.as_ref().map(|rt| rt.tools());
        let channels = host.bot_channels().filter(|_| host.bot_channels_enabled());
        sources
            .iter()
            .map(|source| {
                provenance::ReadTools::Checked(provenance::resolve_read_tools(
                    source,
                    slack.as_ref(),
                    channels.as_deref(),
                    access,
                ))
            })
            .collect()
    });
    checked
        .await
        .unwrap_or_else(|| vec![provenance::ReadTools::NotChecked; count])
}

/// Runs `with` over the Slack managers whose remembered names a note may show.
fn with_slack_managers<T>(host: &Host, with: impl FnOnce(&[&SlackChannelManager]) -> T) -> T {
    let runtime = crate::channels::slack_runtime::runtime(host);
    let channels = host.bot_channels();
    let managers: Vec<&SlackChannelManager> = runtime
        .iter()
        .map(|rt| &**rt.manager())
        .chain(channels.iter().map(|m| &**m.slack()))
        .collect();
    with(&managers)
}

/// Live provenance of each external input of a turn or steer, None for the others. An external
/// input is only ever admitted by a channel bridge, which posts the answer back to its room.
pub(super) async fn batch_provenance(
    host: &Host,
    id: &ThreadId,
    batch: &[QueuedInput],
) -> Vec<Option<provenance::ExternalMessageProvenance>> {
    let external = |q: &&QueuedInput| provenance::is_external_source(&q.source);
    let sources: Vec<InputSource> = batch
        .iter()
        .filter(external)
        .map(|q| q.source.clone())
        .collect();
    if sources.is_empty() {
        return vec![None; batch.len()];
    }
    let mut tools = check_read_tools(host, id, sources).await.into_iter();
    with_slack_managers(host, |slack| {
        batch
            .iter()
            .map(|q| {
                external(&q).then(|| tools.next()).flatten().and_then(|t| {
                    provenance::live_provenance(&q.source, slack, t, ReplyDelivery::Automatic)
                })
            })
            .collect()
    })
}

/// The channel rule of a new session: the external conversation the thread belongs to, or the
/// connected platforms of an owner conversation.
pub(super) async fn channel_session_rule(host: &Host, id: &ThreadId) -> Option<String> {
    let origin = slack_origin::resolve_channel_origin(host.store().as_ref(), id);
    let source = match &origin {
        ChannelOrigin::Denied => return None,
        ChannelOrigin::External { source, .. } => (**source).clone(),
        ChannelOrigin::Local => {
            let runtime = crate::channels::slack_runtime::runtime(host);
            let channels = host.bot_channels().filter(|_| host.bot_channels_enabled());
            return goat2_host_channels::agent_rule::workspace_session_rule(
                runtime.as_ref().map(|rt| rt.tools()),
                channels.as_deref(),
            );
        }
    };
    let tools = check_read_tools(host, id, vec![source]).await.pop()?;
    with_slack_managers(host, |slack| origin.session_rule(slack, tools))
}
