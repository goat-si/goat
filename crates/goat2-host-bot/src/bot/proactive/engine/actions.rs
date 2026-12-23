use goat2_contracts::{
    CommandValue, ProactiveAction, ProactiveActionResult, ProactiveBriefingKind,
    ProactiveBriefingStatus, ProactiveSourceKind, ProactiveTriggerKind,
};
use goat2_host_core::core::Host;

use super::{
    authorize_main, build_status_snapshot, main_target, now_ms, publish_status_change,
    run_proactive_cycle,
};
use crate::api::{CommandReply, Reason, command_error};
use crate::bot::HostBots;
use crate::bot::proactive::channels::Refusal;
use crate::bot::proactive::checkpoint::unclaim_cause;
use crate::bot::proactive::drafts::{
    prepare_draft_send, send_confirmed_draft, update_discord_passive_token,
};
use crate::bot::proactive::store::source_kind_str;
use crate::bot::proactive::watches;

fn refused_rule(why: Refusal) -> crate::api::CommandError {
    let reason = match why.reason {
        "invalid_request" => Reason::InvalidRequest,
        "not_saved" => Reason::Internal,
        _ => Reason::NotAllowed,
    };
    command_error(reason, why.message)
}

/// Handles all authenticated owner `ClientFrame::ProactiveAction` requests.
pub async fn handle_action(host: &Host, action: ProactiveAction) -> CommandReply {
    let store = host
        .bot_services()
        .proactive
        .store(host)
        .map_err(|e| command_error(Reason::Internal, e))?;
    let now = now_ms();
    // May read a web address, so before the ticket.
    let rule_change = watches::prepare(host, &action, now)
        .await
        .map_err(refused_rule)?;

    let _ticket = if !matches!(
        &action,
        ProactiveAction::GetStatus
            | ProactiveAction::ListBriefings { .. }
            | ProactiveAction::ListAudit { .. }
            | ProactiveAction::UpdateDiscordToken { .. }
            // The cycle takes a ticket for each phase, never across the model call.
            | ProactiveAction::RunNow { .. }
    ) {
        let ticket = goat2_host_core::bot::runtime::BotWrite::admit(host)
            .map_err(|e| command_error(Reason::NotAllowed, e))?;
        if crate::bot::pool::automatic(host) {
            authorize_main(host)
                .await
                .map_err(|e| command_error(Reason::NotAllowed, e))?;
        }
        Some(ticket)
    } else {
        None
    };
    if let Some((change, read)) = rule_change {
        watches::save(host, &change, read, now_ms()).map_err(refused_rule)?;
        publish_status_change(host, &store);
        let status = build_status_snapshot(host, &store, now_ms())
            .map_err(|e| command_error(Reason::Internal, e))?;
        return Ok(CommandValue {
            proactive: Some(Box::new(ProactiveActionResult {
                status: Some(status),
                ..Default::default()
            })),
            ..Default::default()
        });
    }
    match action {
        // Done above.
        ProactiveAction::AddWatch { .. }
        | ProactiveAction::SetWatchMuted { .. }
        | ProactiveAction::RemoveWatch { .. } => {
            Err(command_error(Reason::Internal, "the rule was not changed"))
        }
        ProactiveAction::GetStatus => {
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::ListBriefings { limit } => {
            let lim = limit.unwrap_or(20);
            let briefings = store
                .list_briefings(lim)
                .map_err(|e| command_error(Reason::Internal, e))?;
            let drafts = store
                .list_drafts(lim)
                .map_err(|e| command_error(Reason::Internal, e))?;
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    briefings: Some(briefings),
                    drafts: Some(drafts),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::RunNow {
            force_include_recent,
        } => {
            let (bot_id, _) =
                main_target(host).map_err(|e| command_error(Reason::NotAllowed, e))?;
            let firing_id = format!("manual:{bot_id}:{}", uuid::Uuid::new_v4().simple());
            let (outcome, briefing, message) = run_proactive_cycle(
                host,
                &store,
                ProactiveBriefingKind::MorningBriefing,
                ProactiveTriggerKind::Manual,
                firing_id,
                false,
                force_include_recent.unwrap_or(false),
            )
            .await
            .map_err(|e| command_error(Reason::Internal, e))?;
            let status = build_status_snapshot(host, &store, now_ms())
                .map_err(|e| command_error(Reason::Internal, e))?;
            let briefings = briefing.map(|b| vec![b]);
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    briefings,
                    run_outcome: Some(outcome),
                    message: Some(message),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::DismissBriefing { briefing_id } => {
            store
                .update_briefing_status(&briefing_id, ProactiveBriefingStatus::Dismissed)
                .map_err(|e| command_error(Reason::Internal, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::MarkBriefingRead { briefing_id } => {
            store
                .update_briefing_status(&briefing_id, ProactiveBriefingStatus::Read)
                .map_err(|e| command_error(Reason::Internal, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::SnoozeItem {
            cause_key,
            until_ms,
        } => {
            if until_ms <= now {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "untilMs must be in the future",
                ));
            }
            let _guard = host.bot_services().proactive.run_lock.lock().await;
            let write = if crate::bot::pool::automatic(host) {
                Some(
                    host.bot_runtime()
                        .begin_bot_write(host)
                        .await
                        .map_err(|e| command_error(Reason::NotAllowed, e))?,
                )
            } else {
                None
            };
            let (bot_id, _) = authorize_main(host)
                .await
                .map_err(|e| command_error(Reason::NotAllowed, e))?;
            let snoozed = store
                .snooze_cause(&cause_key, until_ms)
                .map_err(|e| command_error(Reason::Internal, e))?;
            if snoozed {
                unclaim_cause(&host.options().data_dir, bot_id.as_str(), &cause_key, now)
                    .map_err(|e| command_error(Reason::Internal, e))?;
                host.bot_services().proactive.wake.notify_one();
            }
            if let Some(write) = write {
                write
                    .seal(host)
                    .await
                    .map_err(|e| command_error(Reason::NotAvailable, e))?;
            }
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::MuteSource {
            kind,
            source_id,
            muted,
        } => {
            let trimmed = source_id.trim().to_owned();
            if trimmed.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "sourceId must not be empty",
                ));
            }
            host.settings_store()
                .update(|s| {
                    let target = match kind {
                        ProactiveSourceKind::Threads => &mut s.proactive_bot.muted_projects,
                        ProactiveSourceKind::Github => &mut s.proactive_bot.muted_repos,
                        ProactiveSourceKind::Slack | ProactiveSourceKind::Discord => {
                            &mut s.proactive_bot.muted_channels
                        }
                    };
                    if muted {
                        if !target.iter().any(|x| x == &trimmed) {
                            target.push(trimmed.clone());
                        }
                    } else {
                        target.retain(|x| x != &trimmed);
                    }
                    s.proactive_bot = s.proactive_bot.clone().normalized();
                })
                .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    message: Some(format!(
                        "{} {} ({})",
                        if muted { "Muted" } else { "Unmuted" },
                        trimmed,
                        source_kind_str(kind)
                    )),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::PrepareDraftSend { draft_id } => {
            let settings = host.settings_store().get().proactive_bot;
            let challenge = prepare_draft_send(&store, &settings, &draft_id, now)
                .map_err(|e| command_error(Reason::NotAllowed, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    draft_challenge: Some(challenge),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::SendDraft {
            draft_id,
            approval_nonce,
            expected_channel_id,
            expected_thread_ts,
            text,
            approved_text_sha256,
        } => {
            let (_, bot_thread) =
                main_target(host).map_err(|e| command_error(Reason::NotAllowed, e))?;
            let draft = send_confirmed_draft(
                host,
                &store,
                bot_thread.as_ref(),
                &draft_id,
                &approval_nonce,
                &expected_channel_id,
                expected_thread_ts.as_deref(),
                &text,
                &approved_text_sha256,
                now,
            )
            .await
            .map_err(|e| command_error(Reason::NotAllowed, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now_ms())
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    draft: Some(draft),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::DiscardDraft { draft_id } => {
            store
                .discard_draft(&draft_id)
                .map_err(|e| command_error(Reason::Internal, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::UpdateDiscordToken { token } => {
            let configured = update_discord_passive_token(host, token)
                .map_err(|e| command_error(Reason::Internal, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    message: Some(if configured {
                        "Discord passive bot token saved.".into()
                    } else {
                        "Discord passive bot token cleared.".into()
                    }),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::ListAudit { limit } => {
            let audit = store
                .list_audit(limit.unwrap_or(50))
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    audit: Some(audit),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
    }
}
