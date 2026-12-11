use goat2_contracts::bot::{BotProfile, BotSessionCapabilities, BotTrustOrigin};
use goat2_contracts::{ThreadId, ThreadKind};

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
    let (caps, external_boundary) = walk_capabilities(host, thread_id, true);
    caps.context_awareness && !external_boundary
}

/// Returns true ONLY when `thread_id` is a local non-Slack worker whose direct parent exists
/// locally (also non-Slack) and whose live capability walk proves `history && !external_boundary`.
pub(crate) fn local_owner_worker_history_allowed(host: &Host, thread_id: &ThreadId) -> bool {
    let Some(card) = host.inner.store.card(thread_id) else {
        return false;
    };
    if card.kind != ThreadKind::Worker || card.id.as_str().starts_with("thr_slack_") {
        return false;
    }
    let Some(parent) = card.parent.as_ref() else {
        return false;
    };
    if parent.thread_id.as_str().starts_with("thr_slack_")
        || host.inner.store.card(&parent.thread_id).is_none()
    {
        return false;
    }
    let (caps, external_boundary) = thread_capabilities(host, thread_id);
    caps.history && !external_boundary
}

/// Strict host-derived predicate for appending the narrow direct-local-parent history addendum
/// to a worker's incoming message. Allows `InputSource::System` ONLY inside the full conjunction
/// (`ThreadKind::Worker` + `Actor::Agent` + direct local parent + non-Slack + `!remote-other` +
/// live `thread_capabilities` returning `history && !external_boundary`), so schedules, guard
/// nudges, Slack, remote peers, and non-parent peer agents always fail closed.
pub(crate) fn is_local_owner_delegated_worker_message(
    host: &Host,
    card: &goat2_contracts::ThreadCard,
    queued: &goat2_contracts::QueuedInput,
) -> bool {
    if card.kind != ThreadKind::Worker || card.id.as_str().starts_with("thr_slack_") {
        return false;
    }
    if queued.created_by != Some(goat2_contracts::Actor::Agent) {
        return false;
    }
    if matches!(queued.source, goat2_contracts::InputSource::Slack { .. }) {
        return false;
    }
    let Some(parent) = card.parent.as_ref() else {
        return false;
    };
    if queued.sender_thread_id.as_ref() != Some(&parent.thread_id) {
        return false;
    }
    if parent.thread_id.as_str().starts_with("thr_slack_")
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
        || matches!(accepted.from, goat2_contracts::InputSource::Slack { .. })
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
        || id.as_str().starts_with("thr_slack_unlinked_");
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
    if id.as_str().starts_with("thr_slack_unlinked_") {
        caps = BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
    }
    Some(caps)
}

/// Return effective capabilities and whether the lineage crosses an external trust boundary.
fn thread_capabilities(host: &Host, thread_id: &ThreadId) -> (BotSessionCapabilities, bool) {
    walk_capabilities(host, thread_id, false)
}

/// [thread_capabilities]; with `through_own_remote_launch`, the remote launch of `thread_id`
/// itself (its launch edge and the creation ceiling that launch forced) is not a boundary
/// ([remote_launch_is_the_only_context_boundary]).
fn walk_capabilities(
    host: &Host,
    thread_id: &ThreadId,
    through_own_remote_launch: bool,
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
        if id.as_str().starts_with("thr_slack_unlinked_") {
            return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
        }
        if id.as_str().starts_with("thr_slack_") {
            let Ok(lines) = host.inner.store.read_after(&id, 0) else {
                return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
            };
            for line in lines {
                if let goat2_contracts::LogEvent::InputAccepted(input) = line.event
                    && let goat2_contracts::InputSource::Slack {
                        connection_id,
                        team_id,
                        user_id,
                        ..
                    } = input.from
                    && !crate::channels::slack_runtime::sender_is_linked(
                        host,
                        &connection_id,
                        &team_id,
                        &user_id,
                    )
                {
                    return (BotSessionCapabilities::NO_PERSONAL_CAPABILITIES, true);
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
    async fn delegated_local_worker_history_predicate_is_strictly_fail_closed() {
        use super::{is_local_owner_delegated_worker_message, local_owner_worker_history_allowed};
        use crate::bot::brief::{
            DELEGATED_LOCAL_HISTORY_RULE, restricted_worker_prefix, worker_prefix_with_notes,
        };
        use crate::core::commands::NewThread;
        use goat2_contracts::{
            Actor, BotRole, CreationSource, EngineConfig, InputAccepted, InputId, InputMode,
            InputSource, LogEvent, ModelSelection, ParentRef, QueuedInput, ThreadId, ThreadKind,
        };

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let opts = crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "t".into(),
            dir.path().to_string_lossy().into_owned(),
        );
        let host = crate::core::Host::open(
            opts,
            std::sync::Arc::new(store),
            std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let main_bot = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        let parent_id = main_bot.session_thread_id.clone();

        let make_worker = |id: &str, parent: ThreadId, ceiling: Option<Caps>| -> ThreadId {
            let tid = ThreadId::new(id);
            let nt = NewThread {
                kind: ThreadKind::Worker,
                bot_id: Some(main_bot.bot_id.clone()),
                parent: Some(ParentRef {
                    thread_id: parent,
                    by_item_id: goat2_contracts::ItemId::new("it-1"),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                project_id: None,
                title: "worker".into(),
                engine: EngineConfig {
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5".into(),
                        options: Default::default(),
                    },
                    runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                    interaction_mode: None,
                    cwd: dir.path().to_string_lossy().into_owned(),
                },
            };
            crate::core::commands::create_thread_with_workspace_and_capabilities(
                &host,
                Some(tid.clone()),
                nt,
                None,
                ceiling,
            )
            .unwrap();
            tid
        };

        let worker_id = make_worker("thr_local_worker_1", parent_id.clone(), None);
        assert!(local_owner_worker_history_allowed(&host, &worker_id));

        // worker_prefix_with_notes includes DELEGATED_LOCAL_HISTORY_RULE; restricted_worker_prefix NEVER does.
        let (normal_prefix, _, _) =
            worker_prefix_with_notes(&host, &main_bot, "export logs", &worker_id);
        assert!(normal_prefix.contains(DELEGATED_LOCAL_HISTORY_RULE));
        let (restricted_prefix, _) = restricted_worker_prefix(&main_bot, "export logs", &worker_id);
        assert!(!restricted_prefix.contains(DELEGATED_LOCAL_HISTORY_RULE));

        let accept = |tid: &ThreadId,
                      input_id: &str,
                      client_req_id: &str,
                      source: InputSource,
                      created_by: Option<Actor>,
                      sender: Option<ThreadId>|
         -> QueuedInput {
            let iid = InputId::new(input_id);
            host.append(
                tid,
                vec![LogEvent::InputAccepted(InputAccepted {
                    input_id: iid.clone(),
                    from: source.clone(),
                    mode: InputMode::Followup,
                    text: "export logs".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: client_req_id.into(),
                    created_by: created_by.clone(),
                    sender_thread_id: sender.clone(),
                    creation_source: Some(CreationSource::Mcp),
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: true,
                    model_override: None,
                })],
            )
            .unwrap();
            QueuedInput {
                input_id: iid,
                text: "export logs".into(),
                mode: InputMode::Followup,
                source,
                attachments: vec![],
                context_records: vec![],
                created_by,
                sender_thread_id: sender,
                creation_source: Some(CreationSource::Mcp),
                model_override: None,
            }
        };

        let worker_card = host.store().card(&worker_id).unwrap();

        // 1. Direct local parent delegation (`InputSource::System + Actor::Agent + parent_id`): ALLOWED.
        let ok_q = accept(
            &worker_id,
            "in-direct",
            "task-create-1",
            InputSource::System,
            Some(Actor::Agent),
            Some(parent_id.clone()),
        );
        assert!(is_local_owner_delegated_worker_message(
            &host,
            &worker_card,
            &ok_q
        ));

        // 2. Schedule / guard nudge (`InputSource::System + created_by: None`): DENIED.
        let sched_q = accept(
            &worker_id,
            "in-sched",
            "sched-1",
            InputSource::System,
            None,
            None,
        );
        assert!(!is_local_owner_delegated_worker_message(
            &host,
            &worker_card,
            &sched_q
        ));

        // 3. Foreign peer send (`remote-other` client_request_id): DENIED.
        let foreign_q = accept(
            &worker_id,
            "in-foreign",
            "remote-other:peer-1",
            InputSource::System,
            Some(Actor::Agent),
            Some(parent_id.clone()),
        );
        assert!(!is_local_owner_delegated_worker_message(
            &host,
            &worker_card,
            &foreign_q
        ));

        // 4. Non-parent peer agent (`sender_thread_id != parent`): DENIED.
        let peer_q = accept(
            &worker_id,
            "in-peer",
            "send-peer-1",
            InputSource::System,
            Some(Actor::Agent),
            Some(ThreadId::new("thr_other_peer")),
        );
        assert!(!is_local_owner_delegated_worker_message(
            &host,
            &worker_card,
            &peer_q
        ));

        // 5. Slack input source: DENIED.
        let slack_q = accept(
            &worker_id,
            "in-slack",
            "slack-1",
            InputSource::Slack {
                connection_id: "c1".into(),
                team_id: "t1".into(),
                channel_id: "ch1".into(),
                thread_ts: Some("1.0".into()),
                message_ts: "1.0".into(),
                user_id: "u1".into(),
                reply_address: goat2_contracts::slack::ReplyAddress {
                    channel_id: "ch1".into(),
                    thread_ts: Some("1.0".into()),
                    team_id: Some("t1".into()),
                    reply_broadcast: false,
                },
            },
            Some(Actor::Agent),
            Some(parent_id.clone()),
        );
        assert!(!is_local_owner_delegated_worker_message(
            &host,
            &worker_card,
            &slack_q
        ));

        // 6. Worker with history=false ceiling: DENIED.
        let mut no_hist = Caps::PERSONAL_CAPABILITIES;
        no_hist.history = false;
        let restricted_worker = make_worker("thr_no_hist_worker", parent_id.clone(), Some(no_hist));
        assert!(!local_owner_worker_history_allowed(
            &host,
            &restricted_worker
        ));
        let restricted_card = host.store().card(&restricted_worker).unwrap();
        let no_hist_q = accept(
            &restricted_worker,
            "in-no-hist",
            "task-create-2",
            InputSource::System,
            Some(Actor::Agent),
            Some(parent_id),
        );
        assert!(!is_local_owner_delegated_worker_message(
            &host,
            &restricted_card,
            &no_hist_q
        ));
    }
}
