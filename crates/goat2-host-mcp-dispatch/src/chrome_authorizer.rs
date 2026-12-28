//! Live facts for the owner browser authorization boundary.
use goat2_contracts::{Actor, CreationSource, InputSource, LogEvent, ThreadId, ThreadKind};
use goat2_host_core::core::{Host, Inner};
use goat2_host_core::screen::engines::chrome_authorizer::{
    ChromeAction, ChromeAuthContext, ChromeBotState, ChromeExecutionAuthorizer,
    ChromeInputProvenance,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

pub(crate) struct ChromeAuthorizer(Weak<Inner>);

pub(crate) fn install(host: &Host) {
    host.screen_state()
        .engine_router()
        .set_chrome_authorizer(Arc::new(ChromeAuthorizer(Arc::downgrade(&host.inner))));
}

/// The capability walk crosses no boundary and every thread in the lineage passes the shared
/// owned-lineage check (no external channel, remote launch, or archived, unresolvable or non-owner bot).
fn lineage_owned(host: &Host, thread: &ThreadId) -> bool {
    let (caps, boundary) =
        goat2_host_core::bot::capabilities::walk_capabilities(host, thread, false, None);
    if boundary || caps == goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES {
        return false;
    }
    goat2_host_ports::push::doorbell::owned_lineage(
        thread,
        |id| host.store().card(id),
        |card| match &card.bot_id {
            Some(id) => host.bot(id),
            None => goat2_host_core::bot::registry::bot_of_thread(host, &card.id),
        },
    )
}

fn facts(
    host: &Host,
    thread: &ThreadId,
    depth: usize,
    seen: &mut HashSet<(ThreadId, goat2_contracts::RunId, Option<u64>)>,
    reported_run: Option<&goat2_contracts::RunId>,
    cutoff: Option<u64>,
) -> Option<ChromeAuthContext> {
    if depth > 8 || !lineage_owned(host, thread) {
        return None;
    }
    let card = host.store().card(thread)?;
    let bot = match card.kind {
        ThreadKind::Bot => {
            let bot = card
                .bot_id
                .as_ref()
                .and_then(|id| host.bot(id))
                .or_else(|| goat2_host_core::bot::registry::bot_of_thread(host, thread))?;
            if bot.archived_at.is_some()
                || bot.trust_origin != goat2_contracts::bot::BotTrustOrigin::LocalOwner
            {
                return None;
            }
            ChromeBotState::ActiveLocalOwner
        }
        ThreadKind::User | ThreadKind::Worker => ChromeBotState::NotBot,
        ThreadKind::Unknown(_) => return None,
    };
    let runtime = host.runtime_of(thread);
    if runtime
        .as_ref()
        .is_some_and(|r| r.stopping || r.fenced.is_some())
    {
        return None;
    }
    let mut lines = host.store().read_after(thread, 0).ok()?;
    if let Some(cutoff) = cutoff {
        lines.retain(|line| line.seq <= cutoff);
    }
    let run = reported_run
        .cloned()
        .or_else(|| runtime.as_ref().and_then(|r| r.active_run.clone()))?;
    if !seen.insert((thread.clone(), run.clone(), cutoff)) {
        return None;
    }
    if runtime
        .as_ref()
        .is_some_and(|r| r.agent_answered_run.as_ref() == Some(&run))
    {
        return None;
    }
    let starts: Vec<_> = lines
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::RunStarted(s) if s.run_id == run => Some(s),
            _ => None,
        })
        .collect();
    if starts.len() != 1 || starts[0].input_ids.is_empty() {
        return None;
    }
    let mut accepted = HashMap::new();
    let mut ids = starts[0].input_ids.clone();
    for line in &lines {
        match &line.event {
            LogEvent::InputAccepted(input)
                if accepted.insert(input.input_id.clone(), input).is_some() =>
            {
                return None;
            }
            LogEvent::InputAccepted(_) => {}
            LogEvent::InputSteering(s) if s.run_id == run => ids.push(s.input_id.clone()),
            LogEvent::InputDelivered(d) if d.run_id == run => ids.push(d.input_id.clone()),
            _ => {}
        }
    }
    let mut provenance = ChromeInputProvenance::Owner;
    for id in ids {
        let input = *accepted.get(&id)?;
        match &input.from {
            InputSource::User | InputSource::Child { .. } => {}
            InputSource::System
            | InputSource::Slack { .. }
            | InputSource::Discord { .. }
            | InputSource::Telegram { .. }
            | InputSource::Sidecar { .. } => return None,
        }
        match &input.kind {
            None => {}
            Some(
                goat2_contracts::InputKind::MergeBack | goat2_contracts::InputKind::Unknown(_),
            ) => return None,
        }
        match &input.created_by {
            None | Some(Actor::User | Actor::Agent) => {}
            Some(Actor::System | Actor::Unknown(_)) => return None,
        }
        match &input.creation_source {
            None | Some(CreationSource::Web | CreationSource::Mobile | CreationSource::Mcp) => {}
            Some(
                CreationSource::Provider | CreationSource::Server | CreationSource::Unknown(_),
            ) => return None,
        }
        // A paired peer's UI control is an owner input under the same trust as the local UI.
        if input.source.is_none()
            && goat2_host_ports::core::cross_thread::is_person_authored_input(input)
        {
            continue;
        }
        // Owner-scheduled routines are refused until their origin can be verified.
        if input.kind.is_some() || input.source.is_some() {
            return None;
        }
        let (parent, report_run, sender_cutoff) = match (
            &input.from,
            &input.created_by,
            &input.creation_source,
            &input.sender_thread_id,
        ) {
            (InputSource::User, Some(Actor::Agent), Some(CreationSource::Mcp), Some(sender)) => {
                let dispatch =
                    goat2_host_core::cua::desk::CuaProvenanceHost::lookup_dispatched_input(
                        host,
                        thread,
                        &input.input_id,
                    )?;
                if dispatch.thread_id != *sender {
                    return None;
                }
                let goat2_host_core::cua::desk_log::DispatchPoint::Seq(seq) = dispatch.point else {
                    return None;
                };
                (sender, Some(dispatch.run_id), Some(seq))
            }
            (InputSource::Child { thread_id }, None, None, None) => {
                let child = host.store().card(thread_id)?;
                let parent_matches = child
                    .parent
                    .as_ref()
                    .is_some_and(|p| p.thread_id == *thread);
                let launch_matches = child.launched_by.as_ref().is_some_and(|launch| {
                    launch.environment_id.is_none()
                        && launch.thread_id.as_str() == thread.as_str()
                        && launch.kind == goat2_contracts::LaunchLineageKind::Launch
                });
                if !parent_matches && !launch_matches {
                    return None;
                }
                let prefix = format!("child:{thread_id}:");
                let run = input.client_request_id.strip_prefix(&prefix)?;
                if run.is_empty() || run == "restart" {
                    return None;
                }
                (thread_id, Some(goat2_contracts::RunId::new(run)), None)
            }
            _ => return None,
        };
        let parent_facts = facts(
            host,
            parent,
            depth + 1,
            &mut seen.clone(),
            report_run.as_ref(),
            sender_cutoff,
        )?;
        if !goat2_host_core::screen::engines::chrome_authorizer::authorize_chrome_access(
            &parent_facts,
        ) {
            return None;
        }
        if sender_cutoff.is_some()
            && host.runtime_of(parent).and_then(|r| r.active_run) == report_run
            && !seen.contains(&(parent.clone(), parent_facts.run_id.clone(), None))
        {
            let live = facts(host, parent, depth + 1, &mut seen.clone(), None, None)?;
            if !goat2_host_core::screen::engines::chrome_authorizer::authorize_chrome_access(&live)
            {
                return None;
            }
        }
        provenance = ChromeInputProvenance::TrustedDelegation;
    }
    if provenance == ChromeInputProvenance::Owner
        && !goat2_host_ports::core::cross_thread::is_person_driven_run_in_log(&lines, &run)
    {
        return None;
    }
    if reported_run.is_none() {
        let current = host.runtime_of(thread)?;
        if current.stopping
            || current.fenced.is_some()
            || current.active_run.as_ref() != Some(&run)
            || current.agent_answered_run.as_ref() == Some(&run)
            || current.process_generation != runtime.as_ref()?.process_generation
        {
            return None;
        }
    }
    Some(ChromeAuthContext {
        thread_id: thread.clone(),
        run_id: run,
        generation: starts[0].generation,
        profile: None,
        lineage_owned: true,
        provenance,
        bot,
        action: ChromeAction::UseClaimedTab,
    })
}

impl ChromeExecutionAuthorizer for ChromeAuthorizer {
    fn context(
        &self,
        thread: &ThreadId,
        profile: Option<&str>,
        action: ChromeAction,
    ) -> Option<ChromeAuthContext> {
        let host = Host {
            inner: self.0.upgrade()?,
        };
        let mut ctx = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            facts(&host, thread, 0, &mut HashSet::new(), None, None)
        }))
        .ok()
        .flatten()?;
        ctx.profile = profile.map(str::to_owned);
        ctx.action = action;
        Some(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::HostOptions;
    use crate::core::commands::{NewThread, create_thread};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{
        EngineConfig, InputAccepted, InputId, InputMode, ModelSelection, RunStarted, RuntimeMode,
    };

    #[test]
    fn live_owner_run_is_allowed_and_system_steer_revokes_it() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "token".into(),
            dir.path().display().to_string(),
        );
        let host = Host::open(
            opts,
            store,
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let card = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Owner".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                bot_work_kind: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "test".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
            },
        )
        .unwrap();
        let accepted = |id: &str, from: InputSource| InputAccepted {
            input_id: InputId::new(id),
            from,
            mode: InputMode::Followup,
            text: "test".into(),
            attachments: vec![],
            context_records: vec![],
            client_request_id: id.into(),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            kind: None,
            source: None,
            request_hash: None,
            starts_run: true,
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        let run = goat2_contracts::RunId::new("run-owner");
        host.append(
            &card.id,
            vec![
                LogEvent::InputAccepted(accepted("owner", InputSource::User)),
                LogEvent::RunStarted(RunStarted {
                    run_id: run.clone(),
                    input_ids: vec![InputId::new("owner")],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
        host.runtime_update(&card.id, |rt| {
            rt.active_run = Some(run.clone());
            rt.process_generation = 1;
        });
        let auth = ChromeAuthorizer(Arc::downgrade(&host.inner));
        assert!(
            auth.context(&card.id, None, ChromeAction::OpenTab)
                .is_some()
        );
        assert!(
            auth.context(&ThreadId::new("missing"), None, ChromeAction::OpenTab)
                .is_none()
        );
        let delegated = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::Worker,
                side_chat_of: None,
                title: "Delegated".into(),
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef::new(
                    card.id.clone(),
                    goat2_contracts::ItemId::new("delegation"),
                )),
                launched_by: None,
                bot_work_kind: None,
                engine: card.engine.clone(),
            },
        )
        .unwrap();
        let mut delegated_input = accepted("delegated", InputSource::User);
        delegated_input.created_by = Some(Actor::Agent);
        delegated_input.creation_source = Some(CreationSource::Mcp);
        delegated_input.sender_thread_id = Some(card.id.clone());
        let delegated_run = goat2_contracts::RunId::new("run-delegated");
        host.screen_state().record_pending_dispatched_input(
            &delegated.id,
            "delegated",
            &card.id,
            &run,
            Some(host.store().last_seq(&card.id).unwrap()),
        );
        host.append(
            &delegated.id,
            vec![
                LogEvent::InputAccepted(delegated_input),
                LogEvent::RunStarted(RunStarted {
                    run_id: delegated_run.clone(),
                    input_ids: vec![InputId::new("delegated")],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
        host.runtime_update(&delegated.id, |rt| {
            rt.active_run = Some(delegated_run);
            rt.process_generation = 1;
        });
        assert!(
            auth.context(&delegated.id, None, ChromeAction::OpenTab)
                .is_none()
        );
        host.screen_state().bind_dispatched_input(
            &delegated.id,
            "delegated",
            &InputId::new("delegated"),
            &card.id,
        );
        assert!(
            auth.context(&delegated.id, None, ChromeAction::OpenTab)
                .is_some()
        );
        let mut wake = accepted(
            "child-wake",
            InputSource::Child {
                thread_id: delegated.id.clone(),
            },
        );
        wake.client_request_id = format!("child:{}:run-delegated", delegated.id);
        host.append(
            &card.id,
            vec![
                LogEvent::InputAccepted(wake),
                LogEvent::InputSteering(goat2_contracts::InputSteering {
                    input_id: InputId::new("child-wake"),
                    run_id: run.clone(),
                }),
            ],
        )
        .unwrap();
        assert!(
            auth.context(&card.id, None, ChromeAction::OpenTab)
                .is_some()
        );
        let channel = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Channel".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                bot_work_kind: None,
                engine: card.engine.clone(),
            },
        )
        .unwrap();
        let channel_run = goat2_contracts::RunId::new("run-channel");
        let discord = InputSource::Discord {
            connection_id: "connection".into(),
            guild_id: None,
            guild_name: None,
            channel_id: "channel".into(),
            channel_name: None,
            thread_id: None,
            user_id: "sender".into(),
            user_name: None,
            is_direct_message: Some(true),
            message_id: "message".into(),
        };
        host.append(
            &channel.id,
            vec![
                LogEvent::InputAccepted(accepted("channel", discord)),
                LogEvent::RunStarted(RunStarted {
                    run_id: channel_run.clone(),
                    input_ids: vec![InputId::new("channel")],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
        host.runtime_update(&channel.id, |rt| {
            rt.active_run = Some(channel_run);
            rt.process_generation = 1;
        });
        assert!(
            auth.context(&channel.id, None, ChromeAction::OpenTab)
                .is_none()
        );
        // A loopback sidecar relays an unlinked external sender: a run it starts, or an owner run it steers, is
        // refused.
        let sidecar = |id: &str| InputSource::Sidecar {
            slot_id: "slot".into(),
            slot_name: None,
            platform_name: None,
            sender_id: id.into(),
            sender_name: None,
            conversation_id: None,
            room_name: None,
            is_direct_message: None,
            event_key: id.into(),
        };
        let sidecar_thread = |title: &str| {
            create_thread(
                &host,
                None,
                NewThread {
                    project_id: None,
                    kind: ThreadKind::User,
                    side_chat_of: None,
                    title: title.into(),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    bot_work_kind: None,
                    engine: card.engine.clone(),
                },
            )
            .unwrap()
        };
        let relayed = sidecar_thread("Sidecar");
        let relayed_run = goat2_contracts::RunId::new("run-sidecar");
        host.append(
            &relayed.id,
            vec![
                LogEvent::InputAccepted(accepted("sidecar", sidecar("sidecar"))),
                LogEvent::RunStarted(RunStarted {
                    run_id: relayed_run.clone(),
                    input_ids: vec![InputId::new("sidecar")],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
        host.runtime_update(&relayed.id, |rt| {
            rt.active_run = Some(relayed_run);
            rt.process_generation = 1;
        });
        assert!(
            auth.context(&relayed.id, None, ChromeAction::OpenTab)
                .is_none()
        );
        let mixed = sidecar_thread("Owner then sidecar");
        let mixed_run = goat2_contracts::RunId::new("run-mixed");
        host.append(
            &mixed.id,
            vec![
                LogEvent::InputAccepted(accepted("mixed-owner", InputSource::User)),
                LogEvent::RunStarted(RunStarted {
                    run_id: mixed_run.clone(),
                    input_ids: vec![InputId::new("mixed-owner")],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
        host.runtime_update(&mixed.id, |rt| {
            rt.active_run = Some(mixed_run.clone());
            rt.process_generation = 1;
        });
        assert!(
            auth.context(&mixed.id, None, ChromeAction::OpenTab)
                .is_some(),
            "the owner's own run is allowed before the sidecar steers it"
        );
        host.append(
            &mixed.id,
            vec![
                LogEvent::InputAccepted(accepted("mixed-sidecar", sidecar("mixed"))),
                LogEvent::InputSteering(goat2_contracts::InputSteering {
                    input_id: InputId::new("mixed-sidecar"),
                    run_id: mixed_run,
                }),
            ],
        )
        .unwrap();
        assert!(
            auth.context(&mixed.id, None, ChromeAction::OpenTab)
                .is_none(),
            "a sidecar steer revokes the owner run's Chrome access"
        );
        let scheduled = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "System".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                bot_work_kind: None,
                engine: card.engine.clone(),
            },
        )
        .unwrap();
        let scheduled_run = goat2_contracts::RunId::new("run-system");
        host.append(
            &scheduled.id,
            vec![
                LogEvent::InputAccepted(accepted("scheduled", InputSource::System)),
                LogEvent::RunStarted(RunStarted {
                    run_id: scheduled_run.clone(),
                    input_ids: vec![InputId::new("scheduled")],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
        host.runtime_update(&scheduled.id, |rt| {
            rt.active_run = Some(scheduled_run);
            rt.process_generation = 1;
        });
        assert!(
            auth.context(&scheduled.id, None, ChromeAction::OpenTab)
                .is_none()
        );
        let remote = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Remote".into(),
                bot_id: None,
                parent: None,
                bot_work_kind: None,
                engine: card.engine.clone(),
                launched_by: Some(goat2_contracts::LaunchLineage {
                    kind: goat2_contracts::LaunchLineageKind::Launch,
                    thread_id: goat2_contracts::ProjectText::parse(card.id.as_str()).unwrap(),
                    environment_id: Some(goat2_contracts::ProjectText::parse("peer").unwrap()),
                    environment_label: None,
                    thread_title: None,
                    via: None,
                    work_kind: None,
                    run_id: None,
                }),
            },
        )
        .unwrap();
        assert!(!lineage_owned(&host, &remote.id));
        let bot = goat2_host_core::bot::registry::create_bot(
            &host,
            "Owner bot".into(),
            "test".into(),
            serde_json::from_value(
                serde_json::json!({"shape":"circle","color":"blue","goat":false}),
            )
            .unwrap(),
            card.engine.model_selection.clone(),
            goat2_contracts::bot::BotRole::Member,
        )
        .unwrap();
        let bot_run = goat2_contracts::RunId::new("run-bot");
        host.append(
            &bot.session_thread_id,
            vec![
                LogEvent::InputAccepted(accepted("bot-owner", InputSource::User)),
                LogEvent::RunStarted(RunStarted {
                    run_id: bot_run.clone(),
                    input_ids: vec![InputId::new("bot-owner")],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
        host.runtime_update(&bot.session_thread_id, |rt| {
            rt.active_run = Some(bot_run);
            rt.process_generation = 1;
        });
        assert!(
            auth.context(&bot.session_thread_id, None, ChromeAction::OpenTab)
                .is_some()
        );
        goat2_host_core::bot::registry::update_bot(&host, &bot.bot_id, |bot| {
            bot.archived_at = Some("2026-12-19T00:00:00Z".into());
        })
        .unwrap();
        assert!(
            auth.context(&bot.session_thread_id, None, ChromeAction::OpenTab)
                .is_none()
        );
        goat2_host_core::bot::registry::update_bot(&host, &bot.bot_id, |bot| {
            bot.archived_at = None;
        })
        .unwrap();
        let child = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::Worker,
                side_chat_of: None,
                title: "Child".into(),
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef::new(
                    bot.session_thread_id.clone(),
                    goat2_contracts::ItemId::new("item"),
                )),
                launched_by: None,
                bot_work_kind: None,
                engine: card.engine.clone(),
            },
        )
        .unwrap();
        goat2_host_core::bot::registry::update_bot(&host, &bot.bot_id, |bot| {
            bot.trust_origin = goat2_contracts::bot::BotTrustOrigin::SharedExternal;
        })
        .unwrap();
        assert!(
            auth.context(&bot.session_thread_id, None, ChromeAction::OpenTab)
                .is_none()
        );
        assert!(!lineage_owned(&host, &child.id));
        host.append(
            &card.id,
            vec![
                LogEvent::InputAccepted(accepted("system", InputSource::System)),
                LogEvent::InputSteering(goat2_contracts::InputSteering {
                    input_id: InputId::new("system"),
                    run_id: run,
                }),
            ],
        )
        .unwrap();
        assert!(
            auth.context(&card.id, None, ChromeAction::OpenTab)
                .is_none()
        );
        assert!(
            auth.context(&delegated.id, None, ChromeAction::OpenTab)
                .is_none()
        );
    }
}
