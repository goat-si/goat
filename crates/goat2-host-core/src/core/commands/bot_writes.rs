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
        | Command::WorkStallStop { .. }
        | Command::CancelBotWait { .. } => true,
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
        | Command::PauseThreadAutomations { thread_id, .. }
        | Command::SettleThread { thread_id, .. } => host.is_bot_conversation(thread_id),
        Command::RestoreDeletedThread { receipt_id, .. } => {
            host.receipt_targets_bot_thread(receipt_id)
        }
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
        }
        | Command::RotateScheduledTaskWebhookToken {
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
        | Command::SendChatApproval { thread_id, .. }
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
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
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
                machine: None,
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

    /// Review r5 P1: a bot-bound webhook routine's rotation swapped before its receipt; a bot-write
    /// freeze refuses the retry (brain_fenced) without recording it, so after the thaw the same
    /// request completes without a second secret instead of replaying the freeze.
    #[tokio::test]
    async fn a_frozen_rotation_retry_is_never_recorded_and_completes_after_the_thaw() {
        use goat2_host_ports::scheduled_tasks::{
            CreateTaskRequest, StoredNotificationPolicy, StoredSchedule, StoredWebhookSignature,
            pending_rotations,
        };
        let (host, dir) = make_host().await;
        let bot = host.bot(&BotId::new("goat")).unwrap();
        let svc = host.scheduled_tasks().clone();
        let id = svc
            .create_task(CreateTaskRequest {
                project_id: "default".into(),
                title: "Bot hook".into(),
                prompt: "Check the deploy".into(),
                enabled: true,
                bound_thread_id: Some(bot.session_thread_id.to_string()),
                schedule: StoredSchedule::Webhook {
                    signature: Some(StoredWebhookSignature {
                        header: "x-sig".into(),
                        prefix: None,
                        encoding: None,
                        required: Some(true),
                        secret_set: false,
                        secret_ref: None,
                        scheme: None,
                    }),
                    max_delivery_age_minutes: None,
                    dedupe: None,
                    filters: None,
                    allow_checks_without_pull_request: None,
                    capture_mode: None,
                },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: Some("first-secret".into()),
                ..Default::default()
            })
            .unwrap()
            .scheduled_task_id;
        let data_dir = host.inner.opts.data_dir.clone();
        pending_rotations::rotate_webhook_token(&data_dir, &svc, "rot-f", &id).unwrap();
        let digest = svc.get_task(&id).unwrap().unwrap().webhook_secret_digest;
        let rotate = || Command::RotateScheduledTaskWebhookToken {
            req_id: "rot-f".into(),
            client_request_id: "rot-f".into(),
            scheduled_task_id: id.clone(),
        };
        host.bot_admission().freeze(dir.path()).unwrap();
        let error = host.command(rotate()).await.unwrap_err();
        assert_eq!(error.reason, "brain_fenced");
        host.bot_admission().thaw(dir.path()).unwrap();
        let done = host
            .command(rotate())
            .await
            .unwrap()
            .scheduled_task_webhook_rotation
            .unwrap();
        assert_eq!(done.webhook_secret_once, None);
        assert!(done.secret_already_revealed);
        assert_eq!(
            svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
            digest
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn ws_scheduled_task_gate_script_create_update_clear_and_mode_guard() {
        let (host, _dir) = make_host().await;
        let created = host
            .command(Command::CreateScheduledTask {
                req_id: "gate-create".into(),
                client_request_id: "gate-create".into(),
                project_id: None,
                title: Some("Pre-checked routine".into()),
                prompt: "Check pending items".into(),
                schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 600_000 },
                notification_policy: None,
                enabled: Some(false),
                bound_thread_id: None,
                fresh_session: None,
                gate_script: Some("git status --porcelain".into()),
                gate_timeout_ms: Some(12_000),
                machine: None,
            })
            .await
            .expect("create with gateScript")
            .scheduled_task
            .unwrap();
        assert_eq!(
            created.gate_script.as_deref(),
            Some("git status --porcelain")
        );
        assert_eq!(created.gate_timeout_ms, Some(12_000));

        // Update gateScript and timeout.
        let updated = host
            .command(Command::UpdateScheduledTask {
                req_id: "gate-update".into(),
                client_request_id: "gate-update".into(),
                scheduled_task_id: created.scheduled_task_id.clone(),
                title: None,
                prompt: None,
                schedule: None,
                notification_policy: None,
                enabled: None,
                bound_thread_id: None,
                fresh_session: None,
                gate_script: Some(Some("test -f /tmp/ready".into())),
                gate_timeout_ms: Some(Some(8_000)),
                machine: None,
            })
            .await
            .expect("update gateScript")
            .scheduled_task
            .unwrap();
        assert_eq!(updated.gate_script.as_deref(), Some("test -f /tmp/ready"));
        assert_eq!(updated.gate_timeout_ms, Some(8_000));

        // Clear gateScript and timeout with explicit null.
        let cleared = host
            .command(Command::UpdateScheduledTask {
                req_id: "gate-clear".into(),
                client_request_id: "gate-clear".into(),
                scheduled_task_id: created.scheduled_task_id.clone(),
                title: None,
                prompt: None,
                schedule: None,
                notification_policy: None,
                enabled: None,
                bound_thread_id: None,
                fresh_session: None,
                gate_script: Some(None),
                gate_timeout_ms: Some(None),
                machine: None,
            })
            .await
            .expect("clear gateScript")
            .scheduled_task
            .unwrap();
        assert_eq!(cleared.gate_script, None);
        assert_eq!(cleared.gate_timeout_ms, None);

        // Listed task matches cleared state.
        let listed = host
            .command(Command::ListScheduledTasks {
                req_id: "gate-list".into(),
                client_request_id: "gate-list".into(),
                project_id: None,
                machine: None,
            })
            .await
            .expect("list tasks")
            .scheduled_tasks
            .unwrap();
        let found = listed
            .iter()
            .find(|t| t.scheduled_task_id == created.scheduled_task_id)
            .expect("created task listed");
        assert_eq!(found.gate_script, None);

        // Non-FullAccess bound thread refuses gateScript fail-closed.
        let bot_card = host
            .store()
            .card(&host.bot(&BotId::new("goat")).unwrap().session_thread_id)
            .unwrap();
        let restricted_tid = crate::core::commands::create_thread(
            &host,
            None,
            crate::core::commands::NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Restricted thread".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: goat2_contracts::EngineConfig {
                    runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                    ..bot_card.engine
                },
                bot_work_kind: None,
            },
        )
        .unwrap()
        .id;
        let refused = host
            .command(Command::CreateScheduledTask {
                req_id: "gate-refused".into(),
                client_request_id: "gate-refused".into(),
                project_id: None,
                title: Some("Restricted gate".into()),
                prompt: "Should refuse".into(),
                schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 600_000 },
                notification_policy: None,
                enabled: Some(false),
                bound_thread_id: Some(restricted_tid.to_string()),
                fresh_session: None,
                gate_script: Some("echo nope".into()),
                gate_timeout_ms: None,
                machine: None,
            })
            .await
            .expect_err("non-FullAccess gateScript must be refused");
        assert_eq!(refused.reason, "not_allowed");

        // P1 #1: Rebinding a gated task to a non-FullAccess thread while omitting gateScript must fail closed.
        let gated = host
            .command(Command::CreateScheduledTask {
                req_id: "gate-rebind-src".into(),
                client_request_id: "gate-rebind-src".into(),
                project_id: None,
                title: Some("Gated".into()),
                prompt: "Run".into(),
                schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 600_000 },
                notification_policy: None,
                enabled: Some(false),
                bound_thread_id: None,
                fresh_session: None,
                gate_script: Some("exit 0".into()),
                gate_timeout_ms: Some(5_000),
                machine: None,
            })
            .await
            .unwrap()
            .scheduled_task
            .unwrap();
        let rebind_err = host
            .command(Command::UpdateScheduledTask {
                req_id: "gate-rebind-err".into(),
                client_request_id: "gate-rebind-err".into(),
                scheduled_task_id: gated.scheduled_task_id.clone(),
                title: None,
                prompt: None,
                schedule: None,
                notification_policy: None,
                enabled: None,
                bound_thread_id: Some(Some(restricted_tid.to_string())),
                fresh_session: None,
                gate_script: None,
                gate_timeout_ms: None,
                machine: None,
            })
            .await
            .expect_err("rebind with retained gateScript to non-FullAccess must fail");
        assert_eq!(rebind_err.reason, "not_allowed");

        // P1 #2: Unbound local WS team routine persists FullAccess creator authority.
        let inline_prompt = "goat-team-routine/v1\n{\"id\":\"ops-inline\",\"name\":\"Ops\",\"gateScript\":\"ROUTINE_CANARY_X\",\"schedule\":{\"type\":\"interval\",\"everyMs\":600000},\"steps\":[{\"id\":\"s1\",\"prompt\":\"check\",\"gateScript\":\"STEP_CANARY_Y\"}]}";
        let team_task = host
            .command(Command::CreateScheduledTask {
                req_id: "team-create".into(),
                client_request_id: "team-create".into(),
                project_id: None,
                title: Some("Ops Team".into()),
                prompt: inline_prompt.into(),
                schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 600_000 },
                notification_policy: None,
                enabled: Some(false),
                bound_thread_id: None,
                fresh_session: None,
                gate_script: None,
                gate_timeout_ms: None,
                machine: None,
            })
            .await
            .unwrap()
            .scheduled_task
            .unwrap();
        let stored_team = host
            .scheduled_tasks()
            .get_task(&team_task.scheduled_task_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            stored_team.creator_runtime_mode,
            Some(goat2_contracts::RuntimeMode::FullAccess)
        );

        // P1 #5: Phone/temp-web responses strip gateScript, gateTimeoutMs, and inline routine bodies.
        let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let phone_list_val = goat2_host_ports::api::WsHost::command_from_phone_connection(
            &host,
            42,
            live.clone(),
            Command::ListScheduledTasks {
                req_id: "phone-list".into(),
                client_request_id: "phone-list".into(),
                project_id: None,
                machine: None,
            },
        )
        .await
        .expect("phone list");
        let phone_json = serde_json::to_string(&phone_list_val).unwrap();
        assert!(!phone_json.contains("ROUTINE_CANARY_X"));
        assert!(!phone_json.contains("STEP_CANARY_Y"));
        let phone_list = phone_list_val.scheduled_tasks.unwrap();
        let phone_gated = phone_list
            .iter()
            .find(|t| t.scheduled_task_id == gated.scheduled_task_id)
            .expect("gated task in phone list");
        assert_eq!(phone_gated.gate_script, None);
        assert_eq!(phone_gated.gate_timeout_ms, None);
        let phone_toggle = goat2_host_ports::api::WsHost::command_from_phone_connection(
            &host,
            42,
            live,
            Command::UpdateScheduledTask {
                req_id: "phone-toggle".into(),
                client_request_id: "phone-toggle".into(),
                scheduled_task_id: gated.scheduled_task_id.clone(),
                title: None,
                prompt: None,
                schedule: None,
                notification_policy: None,
                enabled: Some(true),
                bound_thread_id: None,
                fresh_session: None,
                gate_script: None,
                gate_timeout_ms: None,
                machine: None,
            },
        )
        .await
        .expect("phone toggle")
        .scheduled_task
        .unwrap();
        assert_eq!(phone_toggle.gate_script, None);
        assert_eq!(phone_toggle.gate_timeout_ms, None);

        host.shutdown().await;
    }
}
