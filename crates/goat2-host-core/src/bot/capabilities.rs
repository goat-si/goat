use goat2_contracts::bot::{BotProfile, BotSessionCapabilities, BotTrustOrigin};
use goat2_contracts::{ThreadId, ThreadKind};
use goat2_host_channels::slack::tools::{SlackCaller, SlackLineage, lineage_sender_ok};

use crate::core::Host;

pub fn try_vault_access(host: &Host, thread: &ThreadId) -> crate::screen::supervisor::VaultAccess {
    let Some(permit) = host.inner.secrets.memory().try_send_fence_read() else {
        return crate::screen::supervisor::VaultAccess::Busy;
    };
    if effective_thread_capabilities(host, thread).personal_vaults {
        crate::screen::supervisor::VaultAccess::Granted(permit)
    } else {
        crate::screen::supervisor::VaultAccess::Denied
    }
}

pub fn install_vault_policy(host: &Host) {
    let inner = std::sync::Arc::downgrade(&host.inner);
    host.inner
        .screen
        .supervisor()
        .set_vault_policy(std::sync::Arc::new(move |id| {
            inner
                .upgrade()
                .map_or(crate::screen::supervisor::VaultAccess::Denied, |inner| {
                    try_vault_access(&Host { inner }, &ThreadId::new(id))
                })
        }));
}

#[derive(Debug, PartialEq, Eq)]
pub struct EscalationRequest {
    pub sender_thread_id: ThreadId,
    pub recipient_thread_id: ThreadId,
    pub escalated_axes: Vec<String>,
    pub approval_digest: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum EscalationVerdict {
    Allow,
    HardBlock {
        reason: &'static str,
        message: String,
    },
    NeedsHumanApproval(EscalationRequest),
}

#[allow(clippy::too_many_arguments)] // reason: one pure verdict over both cards, both capability sets and both tool profiles
pub fn evaluate_message_escalation(
    sender: &goat2_contracts::ThreadCard,
    recipient: &goat2_contracts::ThreadCard,
    sender_run_id: &goat2_contracts::RunId,
    message: &str,
    sender_caps: BotSessionCapabilities,
    recipient_caps: BotSessionCapabilities,
    sender_tools: Option<&goat2_contracts::BotTools>,
    recipient_tools: Option<&goat2_contracts::BotTools>,
    plan_mode: bool,
    interactive: bool,
) -> EscalationVerdict {
    if sender.kind == ThreadKind::Worker
        && plan_mode
        && sender
            .parent
            .as_ref()
            .is_none_or(|p| p.thread_id != recipient.id)
    {
        return EscalationVerdict::HardBlock {
            reason: "read_only_worker_parent_only",
            message: "A worker in Plan mode may only message its direct parent.".into(),
        };
    }
    if !interactive
        && sender_caps == BotSessionCapabilities::NO_PERSONAL_CAPABILITIES
        && (recipient_caps.personal_memory
            || recipient_caps.history
            || recipient_caps.context_awareness
            || recipient_caps.personal_skills
            || recipient_caps.personal_vaults)
    {
        return EscalationVerdict::HardBlock {
            reason: "cross_context_capability_denied",
            message: "An isolated context cannot message a personal context.".into(),
        };
    }
    let mut axes: Vec<String> = BotSessionCapabilities::escalated_bits(sender_caps, recipient_caps)
        .into_iter()
        .map(str::to_owned)
        .collect();
    if super::routing::exceeds(&sender.engine.runtime_mode, &recipient.engine.runtime_mode) {
        axes.push("runtimeMode".into());
    }
    if goat2_contracts::BotTools::narrowed(recipient_tools, sender_tools) {
        axes.push("tools".into());
    }
    if axes.is_empty() {
        return EscalationVerdict::Allow;
    }
    if !interactive {
        return EscalationVerdict::HardBlock {
            reason: "cross_context_capability_denied",
            message: "A non-interactive context cannot escalate its capabilities.".into(),
        };
    }
    use sha2::{Digest, Sha256};
    let message_hash = Sha256::digest(message.as_bytes());
    let mut hash = Sha256::new();
    for part in [
        sender_run_id.as_str().as_bytes(),
        recipient.id.as_str().as_bytes(),
        message_hash.as_slice(),
    ] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    let approval_digest = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    EscalationVerdict::NeedsHumanApproval(EscalationRequest {
        sender_thread_id: sender.id.clone(),
        recipient_thread_id: recipient.id.clone(),
        escalated_axes: axes,
        approval_digest,
    })
}

pub fn effective_bot_capabilities(bot: &BotProfile) -> BotSessionCapabilities {
    let ceiling = if bot.trust_origin == BotTrustOrigin::LocalOwner {
        BotSessionCapabilities::PERSONAL_CAPABILITIES
    } else {
        BotSessionCapabilities::NO_PERSONAL_CAPABILITIES
    };
    let mut effective = ceiling.intersect(bot.capabilities.unwrap_or(ceiling));
    if bot.exclude_shared_memory {
        effective.personal_memory = false;
    }
    effective
}

/// Intersect the ceilings of every local ancestor. Missing or remote ancestry fails closed.
pub fn effective_thread_capabilities(host: &Host, thread_id: &ThreadId) -> BotSessionCapabilities {
    thread_capabilities(host, thread_id).0
}

/// Whether a person's own composer context records (`@mention` pills) may reach `thread_id`
/// although its context awareness is off, because the ONLY reason it is off is that another of
/// the owner's linked machines launched this very thread from one of the person's own
/// unrestricted threads.
///
/// Invariant: a remote launch always records a `NO_PERSONAL_CAPABILITIES` creation ceiling
/// ([spawn_ceiling] overwrites any request, and a remote launch names no parent, side chat or
/// bot), so that ceiling and the launch edge say nothing about the launcher. What the launcher
/// was comes from the launch's origin binding: the launching peer must have vouched
/// `personalOrigin` (a top-level person's thread with every personal capability and no requested
/// restriction: `requires_remote_session_capabilities` false on the sender). A launch by a bot,
/// worker, launched thread or outside MCP client, a request below personal capabilities, an
/// older peer, or a binding written before the flag existed never qualifies. The live walk then
/// skips exactly that launch edge and its ceiling on the thread itself and keeps every other
/// check: Slack prefixes and unlinked Slack senders, the bot's trust origin and capabilities,
/// missing cards, every other ancestor and every other ceiling (a worker or side chat under a
/// remote-launched thread keeps its inherited ceiling and still refuses). The agent-facing
/// capabilities ([effective_thread_capabilities]: memory, history, skills, vaults, context
/// awareness) are unchanged; callers pair this with a person-composed input check.
pub(crate) fn remote_launch_is_the_only_context_boundary(
    host: &Host,
    thread_id: &ThreadId,
) -> bool {
    let Some(card) = host.inner.store.card(thread_id) else {
        return false;
    };
    if card
        .launched_by
        .as_ref()
        .is_none_or(|launch| launch.environment_id.is_none())
    {
        return false;
    }
    let personal_origin = host
        .inner
        .mesh
        .remote_dispatch()
        .state
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .persisted
        .origin_bindings
        .get(thread_id.as_str())
        .is_some_and(|binding| binding.personal_origin);
    if !personal_origin {
        return false;
    }
    let (caps, external_boundary) = walk_capabilities(host, thread_id, true, None);
    caps.context_awareness && !external_boundary
}

/// Returns `true` when `source` came from an external messaging channel (Slack, Discord, or Telegram).
fn is_external_channel_source(source: &goat2_contracts::InputSource) -> bool {
    matches!(
        source,
        goat2_contracts::InputSource::Slack { .. }
            | goat2_contracts::InputSource::Discord { .. }
            | goat2_contracts::InputSource::Telegram { .. }
    )
}

/// Returns true ONLY when `thread_id` is a local non-external-channel worker whose direct parent exists
/// locally (also non-external-channel) and whose live capability walk proves `history && !external_boundary`.
pub fn local_owner_worker_history_allowed(host: &Host, thread_id: &ThreadId) -> bool {
    let Some(card) = host.inner.store.card(thread_id) else {
        return false;
    };
    if card.kind != ThreadKind::Worker
        || goat2_contracts::is_external_channel_thread_id(card.id.as_str())
    {
        return false;
    }
    let Some(parent) = card.parent.as_ref() else {
        return false;
    };
    if goat2_contracts::is_external_channel_thread_id(parent.thread_id.as_str())
        || host.inner.store.card(&parent.thread_id).is_none()
    {
        return false;
    }
    let (caps, external_boundary) = thread_capabilities(host, thread_id);
    caps.history && !external_boundary
}

/// Strict host-derived predicate for appending the narrow direct-local-parent history addendum
/// to a worker's incoming message. Allows `InputSource::System` ONLY inside the full conjunction
/// (`ThreadKind::Worker` + `Actor::Agent` + direct local parent + non-channel + `!remote-other` +
/// live `thread_capabilities` returning `history && !external_boundary`), so schedules, guard
/// nudges, Slack/Discord/Telegram, remote peers, and non-parent peer agents always fail closed.
pub fn is_local_owner_delegated_worker_message(
    host: &Host,
    card: &goat2_contracts::ThreadCard,
    queued: &goat2_contracts::QueuedInput,
) -> bool {
    if card.kind != ThreadKind::Worker
        || goat2_contracts::is_external_channel_thread_id(card.id.as_str())
    {
        return false;
    }
    if queued.created_by != Some(goat2_contracts::Actor::Agent) {
        return false;
    }
    if is_external_channel_source(&queued.source) {
        return false;
    }
    let Some(parent) = card.parent.as_ref() else {
        return false;
    };
    if queued.sender_thread_id.as_ref() != Some(&parent.thread_id) {
        return false;
    }
    if goat2_contracts::is_external_channel_thread_id(parent.thread_id.as_str())
        || host.inner.store.card(&parent.thread_id).is_none()
    {
        return false;
    }
    let last = host.inner.store.last_seq(&card.id).unwrap_or(0);
    let Ok((lines, _)) = host
        .inner
        .store
        .read_page(&card.id, last.saturating_add(1), 64)
    else {
        return false;
    };
    let Some(accepted) = lines.iter().rev().find_map(|line| match &line.event {
        goat2_contracts::LogEvent::InputAccepted(input) if input.input_id == queued.input_id => {
            Some(input)
        }
        _ => None,
    }) else {
        return false;
    };
    if accepted
        .client_request_id
        .starts_with(crate::core::actor::FOREIGN_PEER_SEND)
        || is_external_channel_source(&accepted.from)
    {
        return false;
    }
    let (caps, external_boundary) = thread_capabilities(host, &card.id);
    caps.history && !external_boundary
}

/// A bot may still use its own notes when shared account memory is isolated.
pub fn personal_memory_access(host: &Host, thread_id: &ThreadId) -> bool {
    let Some(card) = host.inner.store.card(thread_id) else {
        return false;
    };
    match crate::core::actor::resolve_owning_bot_status(host, &card) {
        // A local bot's own notes survive shared-memory isolation. External ancestry, however,
        // must never inherit the owning bot's notes even when the conversation uses its bot ID.
        crate::core::actor::OwningBotResolution::Found(_) => {
            !thread_capabilities(host, thread_id).1
        }
        crate::core::actor::OwningBotResolution::NotABot => {
            effective_thread_capabilities(host, thread_id).personal_memory
        }
        crate::core::actor::OwningBotResolution::OrphanedBot => false,
    }
}
pub fn stored_spawn_ceiling(host: &Host, thread_id: &ThreadId) -> Option<BotSessionCapabilities> {
    let (lines, _) = host.inner.store.read_page(thread_id, 2, 1).ok()?;
    match &lines.first()?.event {
        goat2_contracts::LogEvent::ThreadCreated(created) => created.capability_ceiling,
        _ => None,
    }
}

/// Capture the immutable ceiling at creation, before the new thread can run.
pub(crate) fn spawn_ceiling(
    host: &Host,
    id: &ThreadId,
    thread: &crate::core::commands::NewThread,
    requested: Option<BotSessionCapabilities>,
) -> Option<BotSessionCapabilities> {
    // The registry creates a bot's root thread before it writes the new profile. Until that
    // profile exists, normal capability lookup already treats the root as an orphan.
    let pending_bot_root = thread.kind == ThreadKind::Bot
        && thread.parent.is_none()
        && thread.launched_by.is_none()
        && thread.side_chat_of.is_none()
        && thread
            .bot_id
            .as_ref()
            .is_some_and(|id| host.bot(id).is_none());
    let scoped = requested.is_some()
        || thread.parent.is_some()
        || thread.launched_by.is_some()
        || thread.side_chat_of.is_some()
        || (thread.bot_id.is_some() && !pending_bot_root)
        || goat2_contracts::is_unlinked_external_channel_thread_id(id.as_str());
    if !scoped {
        return None;
    }
    let mut caps = requested.unwrap_or(BotSessionCapabilities::PERSONAL_CAPABILITIES);
    fn inherit(host: &Host, ancestor: &ThreadId, caps: &mut BotSessionCapabilities) {
        *caps = caps.intersect(effective_thread_capabilities(host, ancestor));
    }
    if let Some(parent) = &thread.parent {
        inherit(host, &parent.thread_id, &mut caps);
    }
    if let Some(launch) = &thread.launched_by {
        if launch.environment_id.is_some() {
            caps = BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
        } else {
            inherit(host, &ThreadId::new(launch.thread_id.as_str()), &mut caps);
        }
    }
    if let Some(side) = &thread.side_chat_of {
        inherit(host, side, &mut caps);
    }
    if let Some(bot_id) = &thread.bot_id
        && !pending_bot_root
    {
        if let Some(bot) = host.bot(bot_id) {
            caps = caps.intersect(effective_bot_capabilities(&bot));
        } else {
            caps = BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
        }
    }
    if goat2_contracts::is_unlinked_external_channel_thread_id(id.as_str()) {
        caps = BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
    }
    Some(caps)
}

/// Return effective capabilities and whether the lineage crosses an external trust boundary.
fn thread_capabilities(host: &Host, thread_id: &ThreadId) -> (BotSessionCapabilities, bool) {
    walk_capabilities(host, thread_id, false, None)
}

/// The workspace tools' caller: the owner only with no external boundary and owner-linked senders.
pub fn workspace_tool_caller(host: &Host, thread_id: &ThreadId) -> SlackCaller {
    let mut notes = SlackLineage::default();
    let (_, external) = walk_capabilities(host, thread_id, false, Some(&mut notes));
    notes.caller(!external)
}

pub fn is_external_boundary(host: &Host, thread_id: &ThreadId) -> bool {
    thread_capabilities(host, thread_id).1
}

/// [thread_capabilities]; with `through_own_remote_launch`, the remote launch of `thread_id`
/// itself (its launch edge and the creation ceiling that launch forced) is not a boundary
/// ([remote_launch_is_the_only_context_boundary]).
fn walk_capabilities(
    host: &Host,
    thread_id: &ThreadId,
    through_own_remote_launch: bool,
    mut notes: Option<&mut SlackLineage>,
) -> (BotSessionCapabilities, bool) {
    let mut caps = BotSessionCapabilities::PERSONAL_CAPABILITIES;
    let mut pending = vec![thread_id.clone()];
    let mut visited = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        if visited.len() > 1024 {
            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
        }
        let Some(card) = host.inner.store.card(&id) else {
            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
        };
        let Ok((lines, _)) = host.inner.store.read_page(&id, 2, 1) else {
            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
        };
        let Some(goat2_contracts::LogEvent::ThreadCreated(created)) =
            lines.first().map(|line| &line.event)
        else {
            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
        };
        let own_remote_launch = through_own_remote_launch
            && &id == thread_id
            && card
                .launched_by
                .as_ref()
                .is_some_and(|launch| launch.environment_id.is_some());
        if let Some(ceiling) = created.capability_ceiling
            && !own_remote_launch
        {
            caps = caps.intersect(ceiling);
        }
        // Discord and Telegram identity link verification lands in Cycle 4; fail closed here.
        if goat2_contracts::is_unlinked_external_channel_thread_id(id.as_str())
            || goat2_contracts::is_shared_channel_thread_id(id.as_str())
        {
            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
        }
        if id
            .as_str()
            .starts_with(goat2_contracts::SLACK_CONVERSATION_THREAD_PREFIX)
        {
            let Ok(lines) = host.inner.store.read_after(&id, 0) else {
                return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
            };
            for line in lines {
                if let goat2_contracts::LogEvent::InputAccepted(input) = line.event {
                    match &input.from {
                        goat2_contracts::InputSource::Slack {
                            connection_id,
                            team_id,
                            user_id,
                            channel_id,
                            ..
                        } if !lineage_sender_ok(
                            notes.as_deref_mut(),
                            crate::channels::slack_runtime::runtime(host)
                                .as_ref()
                                .map(|rt| &**rt.manager()),
                            [connection_id, team_id, user_id, channel_id],
                        ) =>
                        {
                            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
                        }
                        goat2_contracts::InputSource::Discord { .. }
                        | goat2_contracts::InputSource::Telegram { .. } => {
                            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
                        }
                        _ => {}
                    }
                }
            }
        }
        let bot = card
            .bot_id
            .as_ref()
            .and_then(|id| host.bot(id))
            .or_else(|| super::registry::bot_of_thread(host, &id));
        if let Some(bot) = bot {
            if bot.trust_origin != BotTrustOrigin::LocalOwner {
                return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
            }
            caps = caps.intersect(effective_bot_capabilities(&bot));
        } else if card.bot_id.is_some() || card.kind == ThreadKind::Bot {
            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
        }
        if let Some(parent) = card.parent {
            pending.push(parent.thread_id);
        }
        if let Some(launched) = card.launched_by {
            if launched.environment_id.is_some() {
                if !own_remote_launch {
                    return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
                }
            } else {
                pending.push(ThreadId::new(launched.thread_id.as_str()));
            }
        }
        if let Some(side) = card.side_chat_of {
            pending.push(side);
        }
        if let Some(fork) = card.forked_from {
            pending.push(fork.thread_id);
        }
    }
    (caps, false)
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_personal_memory_access(host: &Host, thread_id: &ThreadId) -> bool {
    personal_memory_access(host, thread_id)
}

#[cfg(test)]
mod tests {
    use super::effective_bot_capabilities;
    use goat2_contracts::bot::{BotProfile, BotSessionCapabilities as Caps, BotTrustOrigin};
    use serde_json::json;

    #[test]
    fn untrusted_origins_cannot_claim_personal_capabilities() {
        let mut bot: BotProfile = serde_json::from_value(json!({
            "botId":"member", "name":"Member", "purpose":"test",
            "face":{"shape":"circle","color":"blue","goat":false},
            "role":"member", "sessionThreadId":"thread",
            "defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}
        }))
        .unwrap();
        bot.capabilities = Some(Caps::PERSONAL_CAPABILITIES);
        for origin in [
            BotTrustOrigin::Organization,
            BotTrustOrigin::InstalledTemplate,
            BotTrustOrigin::Unknown,
        ] {
            bot.trust_origin = origin;
            assert_eq!(
                effective_bot_capabilities(&bot),
                Caps::NO_PERSONAL_CAPABILITIES
            );
        }
        bot.trust_origin = BotTrustOrigin::LocalOwner;
        bot.exclude_shared_memory = true;
        assert!(!effective_bot_capabilities(&bot).personal_memory);
    }

    #[tokio::test]
    async fn unlinked_discord_and_telegram_threads_get_no_personal_capabilities() {
        use super::{effective_thread_capabilities, is_external_boundary, spawn_ceiling};
        use crate::core::commands::{NewThread, create_thread_with_workspace_and_capabilities};
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode, ThreadId, ThreadKind};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        let make_nt = || NewThread {
            kind: ThreadKind::Bot,
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            project_id: None,
            title: "channel".into(),
            engine: EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5".into(),
                    options: Default::default(),
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                interaction_mode: None,
                cwd: "/tmp".into(),
            },
        };

        for raw_id in [
            "thr_discord_unlinked_1",
            "thr_telegram_unlinked_1",
            "thr_discord_conv_1",
            "thr_telegram_conv_1",
        ] {
            let tid = ThreadId::new(raw_id);
            let nt = make_nt();
            if raw_id.contains("_unlinked_") {
                assert_eq!(
                    spawn_ceiling(&host, &tid, &nt, Some(Caps::PERSONAL_CAPABILITIES)),
                    Some(Caps::NO_PERSONAL_CAPABILITIES),
                    "{raw_id} spawn_ceiling must force NO_PERSONAL_CAPABILITIES"
                );
            }
            create_thread_with_workspace_and_capabilities(
                &host,
                Some(tid.clone()),
                nt,
                None,
                Some(Caps::PERSONAL_CAPABILITIES),
            )
            .unwrap();
            assert_eq!(
                effective_thread_capabilities(&host, &tid),
                Caps::NO_PERSONAL_CAPABILITIES,
                "{raw_id} must have NO_PERSONAL_CAPABILITIES"
            );
            assert!(
                is_external_boundary(&host, &tid),
                "{raw_id} must be treated as external boundary"
            );
        }

        host.shutdown().await;
    }

    #[tokio::test]
    async fn workspace_tools_serve_only_an_owner_lineage() {
        use super::workspace_tool_caller;
        use crate::core::commands::{NewThread, create_thread_with_workspace_and_capabilities};
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::{
            EngineConfig, ItemId, ModelSelection, ParentRef, RuntimeMode, ThreadId, ThreadKind,
        };
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let make = |kind: ThreadKind, parent: Option<&str>| NewThread {
            kind,
            bot_id: None,
            parent: parent.map(|p| ParentRef::new(ThreadId::new(p), ItemId::new("it_1"))),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            project_id: None,
            title: "t".into(),
            engine: EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5".into(),
                    options: Default::default(),
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                interaction_mode: None,
                cwd: "/tmp".into(),
            },
        };
        let create = |id: &str, nt: NewThread| {
            create_thread_with_workspace_and_capabilities(
                &host,
                Some(ThreadId::new(id)),
                nt,
                None,
                Some(Caps::PERSONAL_CAPABILITIES),
            )
            .unwrap();
        };
        create("thr_owner_chat", make(ThreadKind::User, None));
        create(
            "thr_owner_task",
            make(ThreadKind::Worker, Some("thr_owner_chat")),
        );
        create("thr_discord_conv_9", make(ThreadKind::Bot, None));
        create("thr_slack_unlinked_9", make(ThreadKind::Bot, None));
        // A task an outside conversation started has a plain id; its parent still decides.
        create(
            "thr_from_discord",
            make(ThreadKind::Worker, Some("thr_discord_conv_9")),
        );
        create(
            "thr_from_slack",
            make(ThreadKind::Worker, Some("thr_slack_unlinked_9")),
        );

        let owner = |id: &str| workspace_tool_caller(&host, &ThreadId::new(id)).owner;
        assert!(owner("thr_owner_chat") && owner("thr_owner_task"));
        for id in [
            "thr_discord_conv_9",
            "thr_slack_unlinked_9",
            "thr_from_discord",
            "thr_from_slack",
            "client:tok_1",
            "thr_missing",
        ] {
            assert!(!owner(id), "{id} must not reach the workspace tools");
        }
        let caller = workspace_tool_caller(&host, &ThreadId::new("thr_owner_task"));
        assert!(caller.search_ok && caller.lineage_connections.is_empty());
        host.shutdown().await;
    }
}
