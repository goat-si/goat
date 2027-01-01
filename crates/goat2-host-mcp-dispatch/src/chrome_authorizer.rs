//! Live thread and bot eligibility for the Chrome and Aside extension bridge.
use goat2_contracts::{BotTrustOrigin, ThreadId, ThreadKind};
use goat2_host_core::bot::capabilities::lineage_owned;
use goat2_host_core::core::{Host, Inner};
use goat2_host_core::screen::engines::chrome_authorizer::{
    ChromeAction, ChromeAuthContext, ChromeBotState, ChromeExecutionAuthorizer,
    ChromeInputProvenance,
};
use std::collections::HashSet;
use std::sync::{Arc, Weak};

pub(crate) struct ChromeAuthorizer(Weak<Inner>);

pub(crate) fn install(host: &Host) {
    host.screen_state()
        .engine_router()
        .set_chrome_authorizer(Arc::new(ChromeAuthorizer(Arc::downgrade(&host.inner))));
}

// A channel conversation or a remote launch is eligible here. Check every local bot
// behind the thread, including through forks, without granting other owner capabilities.
fn bot_state(host: &Host, thread: &ThreadId) -> Option<ChromeBotState> {
    let mut pending = vec![thread.clone()];
    let mut seen = HashSet::new();
    let mut state = ChromeBotState::NotBot;
    while let Some(id) = pending.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let card = host.store().card(&id)?;
        if seen.len() > 1024 || matches!(card.kind, ThreadKind::Unknown(_)) {
            return None;
        }
        let bot = match &card.bot_id {
            Some(bot_id) => Some(host.bot(bot_id)?),
            None => goat2_host_core::bot::registry::bot_of_thread(host, &id),
        };
        if let Some(bot) = bot {
            if bot.archived_at.is_some() || bot.trust_origin != BotTrustOrigin::LocalOwner {
                return None;
            }
            state = ChromeBotState::ActiveLocalOwner;
        } else if card.kind == ThreadKind::Bot {
            return None;
        }
        pending.extend(card.parent.map(|p| p.thread_id));
        pending.extend(card.side_chat_of);
        pending.extend(card.forked_from.map(|f| f.thread_id));
        if let Some(launch) = card.launched_by
            && launch.environment_id.is_none()
        {
            pending.push(ThreadId::new(launch.thread_id.as_str()));
        }
    }
    Some(state)
}

fn facts(
    host: &Host,
    thread: &ThreadId,
    profile: Option<&str>,
    action: ChromeAction,
) -> Option<ChromeAuthContext> {
    let runtime = host.runtime_of(thread)?;
    let run = runtime.active_run?;
    if runtime.stopping || runtime.fenced.is_some() {
        return None;
    }
    // CAPTCHA completion still needs to distinguish a direct owner turn from a system wake.
    let owner = runtime.agent_answered_run.as_ref() != Some(&run)
        && host
            .bot_state()
            .run_origins()
            .driven_by_person(host.store().as_ref(), thread, &run)
            .unwrap_or(false)
        && lineage_owned(host, thread);
    let bot = bot_state(host, thread)?;
    let card = host.store().card(thread)?;
    let current = host.runtime_of(thread)?;
    if current.stopping
        || current.fenced.is_some()
        || current.active_run.as_ref() != Some(&run)
        || card.active_run_id.as_ref() != Some(&run)
        || current.process_generation != runtime.process_generation
    {
        return None;
    }
    let provenance = if owner && current.agent_answered_run.as_ref() != Some(&run) {
        ChromeInputProvenance::Owner
    } else {
        ChromeInputProvenance::Other
    };
    Some(ChromeAuthContext {
        thread_id: thread.clone(),
        run_id: run,
        generation: host.options().host_generation,
        profile: profile.map(str::to_owned),
        provenance,
        bot,
        action,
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
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            goat2_thread_store::off_async_workers(|| facts(&host, thread, profile, action))
        }))
        .ok()
        .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::{NewThread, create_thread};
    use crate::mcp::extra_dispatch::test_support::{
        codex_engine, host_options, manual_engine, open_fake_host, thread_spec,
    };
    use goat2_contracts::{
        Actor, CreationSource, DeliveredAs, DeliveryOutcome, InputAccepted, InputDelivered,
        InputId, InputMode, InputSource, InputSteering, LogEvent, RunId, RunStarted, RuntimeMode,
    };
    use serde_json::json;

    #[tokio::test]
    async fn extension_access_tracks_live_runs_and_bots_not_input_sources() {
        let dir = tempfile::tempdir().unwrap();
        let opts = host_options(dir.path(), "test");
        let engine = codex_engine("test", RuntimeMode::FullAccess, opts.default_cwd.clone());
        let host = open_fake_host(opts, Arc::new(manual_engine()));
        let card = create_thread(&host, None, thread_spec("Owner", engine.clone())).unwrap();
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
        let auth = ChromeAuthorizer(Arc::downgrade(&host.inner));
        let context = |thread: &ThreadId, action| {
            auth.context(thread, Some("profile"), action).filter(
                goat2_host_core::screen::engines::chrome_authorizer::authorize_chrome_access,
            )
        };
        let start = |thread: &ThreadId, input: InputAccepted| {
            let run = RunId::new(format!("run-{thread}"));
            let input_ids = vec![input.input_id.clone()];
            host.append(
                thread,
                vec![
                    LogEvent::InputAccepted(input),
                    LogEvent::RunStarted(RunStarted {
                        run_id: run.clone(),
                        input_ids,
                        generation: 1,
                        engine_ref: None,
                    }),
                ],
            )
            .unwrap();
            host.runtime_update(thread, |rt| {
                rt.active_run = Some(run.clone());
                rt.process_generation = 2;
            });
            run
        };
        let worker_of = |parent: &ThreadId| {
            create_thread(
                &host,
                None,
                NewThread {
                    kind: ThreadKind::Worker,
                    parent: Some(goat2_contracts::ParentRef::new(
                        parent.clone(),
                        goat2_contracts::ItemId::new("item"),
                    )),
                    ..thread_spec("Child", engine.clone())
                },
            )
            .unwrap()
            .id
        };
        let access = |thread: &ThreadId| context(thread, ChromeAction::UseClaimedTab);
        assert!(access(&card.id).is_none());
        assert!(access(&ThreadId::new("missing")).is_none());
        let run = start(&card.id, accepted("owner", InputSource::User));
        assert_eq!(
            context(&card.id, ChromeAction::OpenTab).unwrap().provenance,
            ChromeInputProvenance::Owner
        );
        let worker = worker_of(&card.id);
        let mut task = accepted("task", InputSource::System);
        task.created_by = Some(Actor::Agent);
        task.creation_source = Some(CreationSource::Mcp);
        task.sender_thread_id = Some(card.id.clone());
        let work = start(&worker, task);
        host.runtime_update(&worker, |rt| rt.agent_answered_run = Some(work.clone()));
        assert!(access(&worker).is_some());
        host.append(
            &worker,
            vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: work.clone(),
                outcome: goat2_contracts::RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
        assert!(access(&worker).is_none());
        host.runtime_update(&worker, |rt| rt.active_run = None);
        let from = |value| serde_json::from_value::<InputSource>(value).unwrap();
        let sources = [
            ("human".to_owned(), InputSource::User),
            (
                format!("child:{worker}:{work}"),
                InputSource::Child {
                    thread_id: worker.clone(),
                },
            ),
            (
                "remote-report:corr:seq:1".into(),
                InputSource::Child {
                    thread_id: ThreadId::new("peer-worker"),
                },
            ),
            ("pr-watch:progress:batch".into(), InputSource::System),
            ("mcp-thread-send".into(), InputSource::System),
            ("scheduled".into(), InputSource::System),
            ("captcha".into(), InputSource::System),
            (
                "sidecar".into(),
                from(json!({"kind":"sidecar","slotId":"s","senderId":"u","eventKey":"e"})),
            ),
            (
                "slack".into(),
                from(
                    json!({"kind":"slack","connectionId":"c","teamId":"t","channelId":"ch","userId":"u","messageTs":"1","replyAddress":{"kind":"channel","channelId":"ch"}}),
                ),
            ),
            (
                "discord".into(),
                from(
                    json!({"kind":"discord","connectionId":"c","channelId":"ch","userId":"u","messageId":"m"}),
                ),
            ),
            (
                "telegram".into(),
                from(
                    json!({"kind":"telegram","connectionId":"c","chatId":"ch","userId":"u","messageId":"m"}),
                ),
            ),
        ];
        for (id, source) in sources {
            let mut steer = accepted(&id, source.clone());
            if id.starts_with("remote-report:") {
                steer.text = "<remote_reports>progress</remote_reports>".into();
            }
            if id == "mcp-thread-send" {
                steer.created_by = Some(Actor::Agent);
                steer.creation_source = Some(CreationSource::Mcp);
                steer.sender_thread_id = Some(worker.clone());
            }
            steer.mode = InputMode::Steer;
            steer.starts_run = false;
            let input_id = steer.input_id.clone();
            host.append(
                &card.id,
                vec![
                    LogEvent::InputAccepted(steer),
                    LogEvent::InputSteering(InputSteering {
                        input_id: input_id.clone(),
                        run_id: run.clone(),
                    }),
                ],
            )
            .unwrap();
            let current = access(&card.id).unwrap_or_else(|| panic!("steering {id}"));
            assert_eq!(current.run_id, run);
            assert_eq!(current.profile.as_deref(), Some("profile"));
            host.append(
                &card.id,
                vec![LogEvent::InputDelivered(InputDelivered {
                    input_id,
                    run_id: run.clone(),
                    delivered_as: DeliveredAs::Steer,
                    outcome: DeliveryOutcome::Accepted,
                })],
            )
            .unwrap();
            assert!(access(&card.id).is_some(), "delivered {id}");
            let other = create_thread(&host, None, thread_spec("Other", engine.clone()))
                .unwrap()
                .id;
            start(&other, accepted(&id, source));
            let started = context(&other, ChromeAction::ClaimTab)
                .unwrap_or_else(|| panic!("started by {id}"));
            assert_eq!(
                started.provenance == ChromeInputProvenance::Owner,
                id == "human",
                "{id}"
            );
        }
        assert_ne!(
            access(&card.id).unwrap().provenance,
            ChromeInputProvenance::Owner
        );
        host.runtime_update(&card.id, |rt| rt.active_run = Some(RunId::new("stale")));
        assert!(access(&card.id).is_none());
        host.runtime_update(&card.id, |rt| {
            rt.active_run = Some(run);
            rt.stopping = true;
        });
        assert!(access(&card.id).is_none());
        host.runtime_update(&card.id, |rt| {
            rt.stopping = false;
            rt.fenced = Some(
                serde_json::from_value(
                    json!({"at":"2027-01-01T00:00:00Z","reason":"log_write_failed"}),
                )
                .unwrap(),
            );
        });
        assert!(access(&card.id).is_none());

        let remote = create_thread(
            &host,
            None,
            NewThread {
                launched_by: Some(goat2_contracts::LaunchLineage {
                    kind: goat2_contracts::LaunchLineageKind::Launch,
                    thread_id: goat2_contracts::ProjectText::parse("remote-origin").unwrap(),
                    environment_id: Some(goat2_contracts::ProjectText::parse("peer").unwrap()),
                    environment_label: None,
                    thread_title: None,
                    via: None,
                    work_kind: None,
                    run_id: None,
                }),
                ..thread_spec("Remote", engine.clone())
            },
        )
        .unwrap();
        start(&remote.id, accepted("remote", InputSource::User));
        assert_ne!(
            access(&remote.id).unwrap().provenance,
            ChromeInputProvenance::Owner
        );
        let orphan = create_thread(
            &host,
            None,
            NewThread {
                kind: ThreadKind::Bot,
                ..thread_spec("Missing bot", engine.clone())
            },
        )
        .unwrap();
        start(&orphan.id, accepted("orphan", InputSource::User));
        assert!(access(&orphan.id).is_none());

        let bot = goat2_host_core::bot::registry::create_bot(
            &host,
            "Bot".into(),
            "test".into(),
            serde_json::from_value(json!({"shape":"circle","color":"blue","goat":false})).unwrap(),
            card.engine.model_selection.clone(),
            goat2_contracts::bot::BotRole::Member,
        )
        .unwrap();
        let chat = &bot.session_thread_id;
        let child = worker_of(chat);
        let channel = create_thread(
            &host,
            Some(ThreadId::new("thr_telegram_test")),
            NewThread {
                kind: ThreadKind::Bot,
                parent: Some(goat2_contracts::ParentRef::escalation_only(
                    chat.clone(),
                    goat2_contracts::ItemId::new("channel"),
                )),
                bot_id: Some(bot.bot_id.clone()),
                ..thread_spec("Telegram", engine)
            },
        )
        .unwrap();
        start(
            &channel.id,
            accepted(
                "channel",
                from(
                    json!({"kind":"telegram","connectionId":"c","chatId":"ch","userId":"u","messageId":"m"}),
                ),
            ),
        );
        start(chat, accepted("cron", InputSource::System));
        start(&child, accepted("task", InputSource::System));
        let check_bot = |allowed| {
            assert_eq!(context(chat, ChromeAction::ListTabs).is_some(), allowed);
            assert_eq!(access(&child).is_some(), allowed);
            assert_eq!(access(&channel.id).is_some(), allowed);
        };
        check_bot(true);
        goat2_host_core::bot::registry::update_bot(&host, &bot.bot_id, |b| {
            b.archived_at = Some("2027-01-01T00:00:00Z".into());
        })
        .unwrap();
        check_bot(false);
        goat2_host_core::bot::registry::update_bot(&host, &bot.bot_id, |b| {
            b.archived_at = None;
            b.trust_origin = goat2_contracts::bot::BotTrustOrigin::SharedExternal;
        })
        .unwrap();
        check_bot(false);
        host.shutdown().await;
    }
}
