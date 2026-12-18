//! Mutations that do work outside an actor need admission before the first
//! change. In particular, re-binding a schedule protects both sides.
use super::*;

#[allow(clippy::result_large_err)] // reason: preserve the command router's wire error type
pub(super) fn protected(host: &Host, frame: &Command) -> Result<bool, CommandError> {
    let bound = |id: &str| host.is_bot_conversation(&ThreadId::new(id.trim()));
    let existing = |id: &str| {
        host.scheduled_tasks()
            .get_task(id)
            .map(|task| {
                task.and_then(|t| t.bound_thread_id)
                    .as_deref()
                    .is_some_and(bound)
            })
            .map_err(schedule_command_error)
    };
    Ok(match frame {
        Command::StartThread {
            kind: ThreadKind::Bot,
            machine: None,
            ..
        }
        | Command::UpdateBot { .. }
        | Command::ResetBotMemory { .. }
        | Command::WriteBotNotes { .. }
        | Command::ResolveBotProposal { accept: false, .. }
        | Command::BotChatTab { .. }
        | Command::WorkStallWait { .. }
        | Command::WorkStallStop { .. } => true,
        // The proactive service owns its own writer for runs and snoozes.
        Command::ProactiveAction { action, .. } => !matches!(
            action.as_ref(),
            goat2_contracts::ProactiveAction::GetStatus
                | goat2_contracts::ProactiveAction::ListBriefings { .. }
                | goat2_contracts::ProactiveAction::ListAudit { .. }
                | goat2_contracts::ProactiveAction::UpdateDiscordToken { .. }
                | goat2_contracts::ProactiveAction::RunNow { .. }
                | goat2_contracts::ProactiveAction::SnoozeItem { .. }
        ),
        Command::DeleteThread { thread_id, .. }
        | Command::ChangeThread { thread_id, .. }
        | Command::ClearSession { thread_id, .. }
        | Command::RewindBranch { thread_id, .. }
        | Command::SwitchBranch { thread_id, .. }
        | Command::SettleThread { thread_id, .. } => host.is_bot_conversation(thread_id),
        Command::CreateScheduledTask {
            bound_thread_id, ..
        } => bound_thread_id.as_deref().is_some_and(bound),
        Command::UpdateScheduledTask {
            scheduled_task_id,
            bound_thread_id,
            ..
        } => {
            bound_thread_id
                .as_ref()
                .and_then(|id| id.as_deref())
                .is_some_and(bound)
                || existing(scheduled_task_id)?
        }
        Command::DeleteScheduledTask {
            scheduled_task_id, ..
        } => existing(scheduled_task_id)?,
        Command::BotChannel { request, .. } => !matches!(
            request,
            goat2_contracts::BotChannelOp::ListConnections { .. }
                | goat2_contracts::BotChannelOp::GetConnection { .. }
                | goat2_contracts::BotChannelOp::ListScopes { .. }
                | goat2_contracts::BotChannelOp::ListSidecarSlots
        ),
        Command::SlackChannel { request, .. } => !matches!(
            request,
            goat2_contracts::slack::SlackChannelOp::GetSettings
                | goat2_contracts::slack::SlackChannelOp::ListChannels { .. }
        ),
        _ => false,
    })
}

// Memory commands have their own detached command runner. A pathless
// forget/revert can also reach private bot files.
pub(super) fn memory(host: &Host, frame: &Command) -> bool {
    let scoped = |path: &str| {
        let canonical = path.trim().replace('\\', "/");
        let path = canonical.trim_start_matches(['.', '/']);
        path.starts_with("bots/")
            || path
                .strip_prefix("threads/")
                .and_then(|name| name.strip_suffix(".md"))
                .is_some_and(|id| host.is_bot_conversation(&ThreadId::new(id)))
    };
    match frame {
        Command::MemoryWriteFile { path, .. } | Command::MemoryRemoveFile { path, .. } => {
            scoped(path)
        }
        Command::MemoryForget { path, .. } | Command::MemoryRevertRun { path, .. } => {
            path.as_deref().is_none_or(scoped)
        }
        _ => false,
    }
}

// The actor serializes these operations. A reply can wait for an active
// turn's clean revision, so a Stop or approval must still reach that actor.
pub(super) fn waits_for_actor(host: &Host, frame: &Command) -> bool {
    let id = match frame {
        Command::EditQueued { thread_id, .. }
        | Command::CancelQueued { thread_id, .. }
        | Command::ReorderQueued { thread_id, .. }
        | Command::HoldQueue { thread_id, .. }
        | Command::ResumeQueue { thread_id, .. }
        | Command::PromoteToSteer { thread_id, .. }
        | Command::ResolveRequest { thread_id, .. }
        | Command::GoalControl { thread_id, .. }
        | Command::StopThread { thread_id, .. } => thread_id,
        _ => return false,
    };
    host.hub_managed() && host.is_bot_conversation(id)
}

pub(super) async fn run<T, E>(
    host: &Host,
    protected: bool,
    effect: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, E>
where
    E: From<CommandError>,
{
    if !protected || crate::bot::runtime::BotWrite::current(host).is_some() {
        return effect.await;
    }
    let write = host
        .bot_runtime()
        .begin_bot_write(host)
        .await
        .map_err(|why| command_error(Reason::BrainFenced, why))?;
    let result = write.scope(host, effect).await;
    write
        .finish(host)
        .await
        .map_err(|why| command_error(Reason::UnknownOutcome, why))?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_hosts::make_host;

    #[tokio::test]
    async fn protected_scope_keeps_freeze_busy_and_missing_replication_refuses_ack() {
        let (host, dir) = make_host().await;
        let mut write = crate::bot::runtime::BotWrite::admit(&host).unwrap();
        let transfer = Arc::new(());
        write.protect(transfer.clone());
        write
            .scope(&host, async {
                let borrowed = crate::bot::runtime::BotWrite::current(&host).unwrap();
                assert!(borrowed.protected());
                assert!(host.bot_admission().freeze(dir.path()).is_err());
                assert!(host.bot_runtime().begin_bot_write(&host).await.is_err());
            })
            .await;
        // NoBots has no replication service. A protected write must fail closed.
        assert!(write.finish(&host).await.is_err());
        assert_eq!(Arc::strong_count(&transfer), 1);
        host.bot_admission().freeze(dir.path()).unwrap();
        host.shutdown().await;
    }

    #[tokio::test]
    async fn freeze_blocks_profile_and_bound_schedule_mutations_but_allows_unbound_schedules() {
        let (host, dir) = make_host().await;
        let bot = host.bot(&BotId::new("goat")).unwrap();
        let create = |key: &str, bound: bool| Command::CreateScheduledTask {
            req_id: key.to_owned(),
            client_request_id: key.to_owned(),
            project_id: None,
            title: None,
            prompt: "Check the calendar".into(),
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 600_000 },
            notification_policy: None,
            enabled: Some(false),
            bound_thread_id: bound.then(|| bot.session_thread_id.to_string()),
            fresh_session: None,
        };
        let task = host
            .command(create("bound", true))
            .await
            .unwrap()
            .scheduled_task
            .unwrap();
        host.bot_admission().freeze(dir.path()).unwrap();
        for cmd in [
            create("new-bound", true),
            Command::DeleteScheduledTask {
                req_id: "delete".into(),
                client_request_id: "delete".into(),
                scheduled_task_id: task.scheduled_task_id.clone(),
            },
            Command::ResetBotMemory {
                expected_pool_owner: None,
                machine: None,
                req_id: "reset".into(),
                client_request_id: "reset".into(),
                bot_id: bot.bot_id.clone(),
            },
        ] {
            let error = host.command(cmd).await.unwrap_err();
            assert_eq!(error.reason, "brain_fenced");
        }
        assert!(
            host.scheduled_tasks()
                .get_task(&task.scheduled_task_id)
                .unwrap()
                .is_some()
        );
        assert!(host.command(create("unbound", false)).await.is_ok());
        host.shutdown().await;
    }
}
