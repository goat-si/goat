use goat2_contracts::bot::{BotSessionCapabilities, BotTrustOrigin};
use goat2_contracts::{RunId, ThreadId, ThreadKind};
use goat2_host_channels::slack::tools::{SlackLineage, lineage_sender_ok};
pub use goat2_host_ports::core::cross_thread::{
    EscalationRequest, EscalationVerdict, effective_bot_capabilities, evaluate_message_escalation,
};
use goat2_host_ports::core::cross_thread::{
    is_external_channel_source, is_full_access_remote_launch_user_card,
};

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

/// For [crate::secrets::SavedItems]: a thread that may not use personal vaults is offered nothing and gets nothing.
pub(crate) fn saved_items_policy(host: &Host) -> crate::secrets::ThreadMayUseVault {
    let inner = std::sync::Arc::downgrade(&host.inner);
    std::sync::Arc::new(move |thread| {
        inner.upgrade().is_some_and(|inner| {
            effective_thread_capabilities(&Host { inner }, thread).personal_vaults
        })
    })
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

/// Intersect the ceilings of every local ancestor. Missing or remote ancestry fails closed.
pub fn effective_thread_capabilities(host: &Host, thread_id: &ThreadId) -> BotSessionCapabilities {
    thread_capabilities(host, thread_id).0
}

pub fn remote_launch_personal_capabilities(
    host: &Host,
    thread_id: &ThreadId,
    launch_only: bool,
    require_live_peer_trust: bool,
) -> Option<BotSessionCapabilities> {
    let card = host.inner.store.card(thread_id)?;
    card.launched_by
        .as_ref()
        .filter(|launch| launch.environment_id.is_some())?;
    let origin_peer = host
        .inner
        .mesh
        .remote_dispatch()
        .state
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .persisted
        .origin_bindings
        .get(thread_id.as_str())
        .filter(|b| {
            b.personal_origin
                && (!launch_only
                    || b.work_kind == crate::mcp::remote_dispatch::RemoteWorkKind::Launch)
        })
        .map(|b| b.origin_peer_node_id.clone())?;
    if require_live_peer_trust
        && !host.inner.secrets.memory().peer_access().is_some_and(|a| {
            a.peer_may(
                &origin_peer,
                goat2_host_peer::peer::PeerCapability::ControlThreads,
            )
        })
    {
        return None;
    }
    let (caps, external_boundary) = walk_capabilities(host, thread_id, true, None);
    (!external_boundary).then_some(caps)
}

pub(crate) fn remote_launch_is_the_only_context_boundary(
    host: &Host,
    thread_id: &ThreadId,
) -> bool {
    remote_launch_personal_capabilities(host, thread_id, false, false)
        .is_some_and(|caps| caps.context_awareness)
}

fn remote_launch_user_eligible(host: &Host, thread_id: &ThreadId) -> bool {
    host.inner.store.card(thread_id).is_some_and(|card| {
        is_full_access_remote_launch_user_card(&card, host.supplied_card_in_plan_mode(&card))
    }) && remote_launch_personal_capabilities(host, thread_id, true, true)
        == Some(BotSessionCapabilities::PERSONAL_CAPABILITIES)
}

pub fn owner_interactive_remote_launch_cross_thread_sync(
    host: &Host,
    thread_id: &ThreadId,
    run_id: &RunId,
    not_scheduled: bool,
) -> bool {
    not_scheduled
        && remote_launch_user_eligible(host, thread_id)
        && host
            .runtime_of(thread_id)
            .is_none_or(|rt| rt.agent_answered_run.as_ref() != Some(run_id))
        // [eligible_and_not_scheduled] read the log already: this reads the lines written since.
        && goat2_thread_store::off_async_workers(|| {
            let (origins, store) = (host.inner.bot.run_origins(), host.inner.store.as_ref());
            origins.driven_by_person(store, thread_id, run_id)
        })
        .unwrap_or(false)
}

pub(crate) async fn eligible_and_not_scheduled(
    host: &Host,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> bool {
    if !remote_launch_user_eligible(host, thread_id)
        || host
            .inner
            .bot
            .scheduled_tasks()
            .is_scheduled_task_origin(host, thread_id, run_id)
            .await
            .unwrap_or(true)
    {
        return false;
    }
    // The check that follows runs under the capability fence, in the actor too: read the log for it
    // here, on a blocking thread. The answer is taken there, from a read that sees every later line.
    let (reader, thread, run) = (host.clone(), thread_id.clone(), run_id.clone());
    let _ = tokio::task::spawn_blocking(move || {
        let store = reader.inner.store.as_ref();
        let origins = reader.inner.bot.run_origins();
        origins.driven_by_person(store, &thread, &run).is_ok()
    })
    .await;
    true
}

pub async fn owner_interactive_remote_launch_cross_thread(
    host: &Host,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> bool {
    if !eligible_and_not_scheduled(host, thread_id, run_id).await {
        return false;
    }
    let _fence = host.inner.secrets.memory().send_fence_read().await;
    owner_interactive_remote_launch_cross_thread_sync(host, thread_id, run_id, true)
}

pub async fn remote_cross_thread_write_fence(
    host: &Host,
    caller: &crate::api::Caller,
    require_full_caps: bool,
    reason: &'static str,
    message: &'static str,
) -> Result<Option<tokio::sync::OwnedRwLockReadGuard<()>>, crate::api::SurfaceResult> {
    if goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_some() {
        return Ok(None);
    }
    let raw_ok = || {
        let caps = effective_thread_capabilities(host, &caller.thread_id);
        if require_full_caps {
            caps == BotSessionCapabilities::PERSONAL_CAPABILITIES
        } else {
            caps.history
        }
    };
    let not_scheduled =
        !raw_ok() && eligible_and_not_scheduled(host, &caller.thread_id, &caller.run_id).await;
    let fence = host.inner.secrets.memory().send_fence_read().await;
    if raw_ok() {
        return Ok(None);
    }
    if owner_interactive_remote_launch_cross_thread_sync(
        host,
        &caller.thread_id,
        &caller.run_id,
        not_scheduled,
    ) {
        return Ok(Some(fence));
    }
    Err(crate::api::SurfaceResult::err(
        crate::api::ErrorCode::PermissionDenied,
        reason,
        message,
        false,
    ))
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

/// Whether `thread` hands limits down to what it starts: a bot's thread (its tools and memory
/// isolation), or a lineage below personal access or across an external boundary. Such a thread's
/// links are never cut or left out, or the limits would go with them (#7242).
pub fn passes_limits_on(host: &Host, thread: &ThreadId) -> bool {
    use crate::core::actor::{OwningBotResolution, resolve_owning_bot_status};
    let personal = (BotSessionCapabilities::PERSONAL_CAPABILITIES, false);
    thread_capabilities(host, thread) != personal
        || !(host.inner.store.card(thread)).is_some_and(|card| {
            matches!(
                resolve_owning_bot_status(host, &card),
                OwningBotResolution::NotABot
            )
        })
}

pub fn is_external_boundary(host: &Host, thread_id: &ThreadId) -> bool {
    thread_capabilities(host, thread_id).1
}

/// The capability walk crosses no boundary and every thread in the lineage passes the shared
/// owned-lineage check (no external channel, remote launch, or archived, unresolvable or non-owner bot).
pub fn lineage_owned(host: &Host, thread: &ThreadId) -> bool {
    let (caps, boundary) = thread_capabilities(host, thread);
    !boundary
        && caps != BotSessionCapabilities::NO_PERSONAL_CAPABILITIES
        && goat2_host_ports::push::doorbell::owned_lineage(
            thread,
            |id| host.inner.store.card(id),
            |card| match &card.bot_id {
                Some(id) => host.bot(id),
                None => super::registry::bot_of_thread(host, &card.id),
            },
        )
}

/// Whether the local owner talks to this thread directly: a top-level User thread, or a top-level
/// Bot thread of an active local-owner bot. The two have the same authority. Channel conversations,
/// lineages that leave the owner's trust, children and workers do not have it, and neither does a
/// side chat, fork or launch made from a child or worker. A User thread the owner launched here
/// from a trusted machine does.
pub fn is_local_owner_conversation(host: &Host, thread: &ThreadId) -> bool {
    let Some(card) = host.inner.store.card(thread) else {
        return false;
    };
    let launched_by_owner_elsewhere = || {
        card.kind == ThreadKind::User
            && card.side_chat_of.is_none()
            && card.forked_from.is_none()
            && remote_launch_personal_capabilities(host, thread, true, true)
                .is_some_and(|caps| caps != BotSessionCapabilities::NO_PERSONAL_CAPABILITIES)
    };
    if !lineage_owned(host, thread) {
        return card.parent.is_none() && launched_by_owner_elsewhere();
    }
    // The owned lineage above is local and bounded.
    let (mut pending, mut seen) = (vec![thread.clone()], std::collections::HashSet::new());
    while let Some(id) = pending.pop() {
        let Some(card) = host.inner.store.card(&id) else {
            return false;
        };
        if card.parent.is_some() || !matches!(card.kind, ThreadKind::User | ThreadKind::Bot) {
            return false;
        }
        let launch = (card.launched_by).map(|by| ThreadId::new(by.thread_id.as_str()));
        let made_from = [
            card.side_chat_of,
            card.forked_from.map(|f| f.thread_id),
            launch,
        ];
        pending.extend(
            made_from
                .into_iter()
                .flatten()
                .filter(|id| seen.insert(id.clone())),
        );
    }
    true
}

/// [is_local_owner_conversation] for an MCP caller, whose claimed kind must match its thread.
pub fn authorize_local_owner(
    host: &Host,
    caller: &crate::api::Caller,
    action: &str,
) -> Result<(), Box<crate::api::SurfaceError>> {
    let kind_matches =
        (host.inner.store.card(&caller.thread_id)).is_some_and(|card| card.kind == caller.kind);
    if kind_matches && is_local_owner_conversation(host, &caller.thread_id) {
        return Ok(());
    }
    Err(Box::new(crate::api::SurfaceError::new(
        crate::api::ErrorCode::PermissionDenied,
        "not_allowed",
        format!("{action} needs a top-level conversation of this machine's owner."),
        false,
    )))
}

/// A thread's board trust partition on this host: external for a channel conversation or a lineage
/// that crosses an external boundary (a channel, a bot that is not the owner's, a remote launch).
pub fn board_partition(host: &Host, thread: &ThreadId) -> goat2_contracts::BoardTrustPartition {
    let id = thread.as_str();
    match goat2_contracts::is_external_channel_thread_id(id)
        || goat2_contracts::is_untrusted_channel_thread_id(id)
        || is_external_boundary(host, thread)
    {
        true => goat2_contracts::BoardTrustPartition::External,
        false => goat2_contracts::BoardTrustPartition::Personal,
    }
}

/// [thread_capabilities]; with `through_own_remote_launch`, the remote launch of `thread_id`
/// itself (its launch edge and the creation ceiling that launch forced) is not a boundary
/// ([remote_launch_is_the_only_context_boundary]).
pub fn walk_capabilities(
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
        if goat2_contracts::is_untrusted_channel_thread_id(id.as_str()) {
            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
        }
        if id
            .as_str()
            .starts_with(goat2_contracts::SLACK_CONVERSATION_THREAD_PREFIX)
        {
            let Ok(lines) = host.inner.store.read_after(&id, 0) else {
                return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
            };
            let slack = crate::channels::slack_runtime::runtime(host).map(|r| r.manager().clone());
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
                            slack.as_deref(),
                            [connection_id, team_id, user_id, channel_id],
                        ) =>
                        {
                            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
                        }
                        goat2_contracts::InputSource::Discord { .. }
                        | goat2_contracts::InputSource::Telegram { .. }
                        | goat2_contracts::InputSource::Sidecar { .. } => {
                            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
                        }
                        goat2_contracts::InputSource::Slack { .. }
                        | goat2_contracts::InputSource::User
                        | goat2_contracts::InputSource::Child { .. }
                        | goat2_contracts::InputSource::System => {}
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
                additional_workspace_roots: None,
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
    async fn sidecar_input_in_bot_log_gets_no_personal_capabilities() {
        use super::effective_thread_capabilities;
        use crate::core::commands::{NewThread, create_thread_with_workspace_and_capabilities};
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::{
            EngineConfig, InputAccepted, InputId, InputMode, InputSource, LogEvent, ModelSelection,
            RuntimeMode, ThreadId, ThreadKind,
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
        let bot = host.roster_main().unwrap();
        let tid = ThreadId::new("thr_slack_sidecar_capability");
        create_thread_with_workspace_and_capabilities(
            &host,
            Some(tid.clone()),
            NewThread {
                kind: ThreadKind::Bot,
                bot_id: Some(bot.bot_id),
                parent: None,
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                project_id: None,
                title: "sidecar capability".into(),
                engine: EngineConfig {
                    additional_workspace_roots: None,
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
            },
            None,
            Some(Caps::PERSONAL_CAPABILITIES),
        )
        .unwrap();
        assert_eq!(
            effective_thread_capabilities(&host, &tid),
            Caps::PERSONAL_CAPABILITIES
        );

        host.inner
            .store
            .append(
                &tid,
                vec![LogEvent::InputAccepted(InputAccepted {
                    input_id: InputId::new("in_sidecar_capability"),
                    from: InputSource::Sidecar {
                        slot_id: "relay-1".into(),
                        slot_name: None,
                        platform_name: None,
                        sender_id: "sender-1".into(),
                        sender_name: None,
                        conversation_id: Some("conversation-1".into()),
                        room_name: None,
                        is_direct_message: None,
                        event_key: "event-1".into(),
                    },
                    mode: InputMode::Followup,
                    text: "hello".into(),
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    client_request_id: "sidecar:relay-1:event-1".into(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: false,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                })],
            )
            .unwrap();

        assert_eq!(
            effective_thread_capabilities(&host, &tid),
            Caps::NO_PERSONAL_CAPABILITIES
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn workspace_tools_serve_only_an_owner_lineage() {
        let workspace_tool_caller = |host: &Host, id: &ThreadId| {
            let mut notes = SlackLineage::default();
            let (_, external) = super::walk_capabilities(host, id, false, Some(&mut notes));
            notes.caller(!external)
        };
        use crate::core::commands::{NewThread, create_thread_with_workspace_and_capabilities};
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::{
            EngineConfig, ItemId, ModelSelection, ParentRef, RuntimeMode, ThreadId, ThreadKind,
        };
        use goat2_host_channels::slack::tools::SlackLineage;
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
                additional_workspace_roots: None,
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

    /// B-14 review round 3 (P2): a thread far down a bot's lineage still belongs to the bot, so
    /// its skill limits and refusals reach it. The walk had stopped after 1024 hops and then
    /// counted the thread as no bot's (every skill allowed).
    #[tokio::test]
    async fn a_thread_more_than_1024_hops_below_a_bot_still_belongs_to_it() {
        use crate::core::commands::{NewThread, create_thread};
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::{EngineConfig, ItemId, ModelSelection, ParentRef, RuntimeMode};
        use goat2_contracts::{ThreadId, ThreadKind};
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
        let selection = ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: Default::default(),
        };
        let face = goat2_contracts::BotFace {
            shape: "round".into(),
            color: "#10A37F".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        };
        let bot = crate::bot::registry::create_bot(
            &host,
            "Deep".into(),
            "lineage".into(),
            face,
            selection.clone(),
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        let mut parent = bot.session_thread_id.clone();
        for i in 0..1030 {
            let nt = NewThread {
                kind: ThreadKind::Worker,
                bot_id: None,
                parent: Some(ParentRef::new(parent.clone(), ItemId::new("it_1"))),
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                project_id: None,
                title: format!("hop {i}"),
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    provider_instance_id: "codex".into(),
                    model_selection: selection.clone(),
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    interaction_mode: None,
                    cwd: "/tmp".into(),
                },
            };
            let id = ThreadId::new(format!("thr_hop_{i}"));
            create_thread(&host, Some(id.clone()), nt).unwrap();
            parent = id;
        }
        let last = host.store().card(&parent).unwrap();
        let owner = crate::bot::tools::owner(&host, &last).map(|b| b.bot_id);
        assert_eq!(owner, Some(bot.bot_id));
        host.shutdown().await;
    }
}
