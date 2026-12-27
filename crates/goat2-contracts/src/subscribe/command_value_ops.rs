//! `CommandValue` fields, part 2 of 2: memory, usage, onboarding/settings, keybindings, scheduled tasks,
//! secrets, Slack, SSH/code-join/tailnet/LAN/identity/fleet updates/OpenCodex sync, delete receipts, dev import,
//! PR timeline/actions/candidates/diffs/deployments, live view and issues.
//! Passes the accumulated fields to `command_value_struct!` in `subscribe.rs`, which declares the struct.

macro_rules! command_value_ops {
    ($($fields:tt)*) => {
        command_value_struct! {
            $($fields)*
            /// Result of `open_secret_intake`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub secret_intake: Option<Box<crate::SecretIntakeReply>>,
            /// Result of `answer_secret_envelope`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub secret_receipt: Option<Box<crate::SecretReceipt>>,
            /// Result of `remote_vault` with the action locate.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub remote_vault: Option<Box<crate::RemoteVaultReply>>,
            /// Result of `machine_check`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub machine_check: Option<Box<crate::MachineCheckReply>>,
            /// Result of `secret_providers`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub secret_providers: Option<Box<crate::SecretProvidersReply>>,
            /// Result of `memory_list_files`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_files: Option<Vec<crate::MemoryFileEntry>>,
            /// Result of `memory_read_file`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_file: Option<Box<crate::MemoryFileDocument>>,
            /// Result of `memory_write_file`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_edit: Option<Box<crate::MemoryEditResult>>,
            /// Result of `memory_search`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_search: Option<Box<crate::MemorySearchResult>>,
            /// Result of `memory_forget`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_forget: Option<Box<crate::MemoryForgetResult>>,
            /// Result of `reset_bot_memory`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub bot_memory_reset: Option<Box<crate::BotMemoryResetResult>>,
            /// Result of `clear_session`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub session_cleared: Option<crate::SessionClearedResult>,
            /// Result of `rewind_branch` or `switch_branch`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub branch_switched: Option<Box<crate::BranchSwitchedResult>>,
            /// Optional workspace checkpoint restore answer paired with `rewind_branch`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub checkpoint_restore: Option<Box<crate::CheckpointRestoreAnswer>>,
            /// Result of `memory_sync_now`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_status: Option<Box<crate::MemoryStatusSnapshot>>,
            /// Result of `memory_compact`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_compact: Option<Box<crate::MemoryCompactResult>>,
            /// Result of `memory_rebuild_index`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_rebuild_index: Option<crate::MemoryRebuildIndexResult>,
            /// Result of every `memory_external_source*` command: all registered external folders.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_external_sources: Option<Box<crate::MemoryExternalSourcesResult>>,
            /// Result of `memory_dream_now`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_dream: Option<Box<crate::MemoryDreamReport>>,
            /// Result of `memory_cancel_dream`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_dream_cancelled: Option<bool>,
            // Boxed like the other struct payloads here: `CommandValue` is held by value in many debug
            // async frames on the command path, so every inline byte costs stack ~180 times over.
            /// Result of `memory_dream_pending`: the staged proposal, or absent when none is pending.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_dream_pending: Option<Box<crate::MemoryDreamPendingApproval>>,
            /// Result of `memory_dream_resolve`: whether a pending proposal was resolved.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_dream_resolved: Option<bool>,
            /// Result of `memory_turn_receipt`: the receipt, or absent when none was recorded.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_turn_receipt: Option<Box<crate::TurnMemoryReceipt>>,
            /// Result of `memory_approve_pending_l1` or `memory_reject_pending_l1`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_pending_l1: Option<Box<crate::MemoryPendingL1ActionResult>>,
            /// Result of `memory_list_history_runs`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_history_runs: Option<Vec<MemoryHistoryRun>>,
            /// Result of `memory_revert_run`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_revert: Option<Box<MemoryRevertResult>>,
            /// Result of `memory_remove_file`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_remove: Option<Box<crate::MemoryRemoveResult>>,
            /// Result of `memory_semantic_action`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_semantic: Option<Box<MemorySemanticStatus>>,
            /// Result of `memory_effective_prompt`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub memory_effective_prompt: Option<Box<MemoryEffectivePromptPreview>>,
            /// Result of `query_usage`: the multi-window usage ledger snapshot. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::UsageLedgerSnapshot")]
            pub usage_ledger: Option<Box<crate::UsageLedgerSnapshot>>,
            /// Result of `query_usage` with `machine` or `fleet`: the machines `usageLedger` covers, each with
            /// its own totals or why it did not answer. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::UsageLedgerScopeReport")]
            pub usage_ledger_scope: Option<Box<crate::UsageLedgerScopeReport>>,
            /// Local client preferences, returned flat for client_settings_get/update.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "String")]
            pub onboarding_started_at: Option<String>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "String")]
            pub onboarding_completed_at: Option<String>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ModelSelection")]
            pub default_model_selection: Option<crate::ModelSelection>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub main_bot_model_chosen_by_person: Option<bool>,
            /// Result of `keybindings_get` and `keybindings_save`: this machine's custom keyboard shortcuts,
            /// in file order. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "Vec<crate::KeybindingEntry>")]
            pub keybindings: Option<Vec<crate::KeybindingEntry>>,
            /// With `keybindings`: the file that holds them on this machine (`<dataDir>/keybindings.json`),
            /// shown in Settings > Shortcuts. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "String")]
            pub keybindings_config_path: Option<String>,
            /// Result of `read_appearance` and `update_appearance`: this machine's appearance settings
            /// (`<dataDir>/settings/client.json`) as saved, agent-owned `environmentTheme` and
            /// `machineColor` included. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ClientAppearanceSettings")]
            pub appearance: Option<Box<crate::ClientAppearanceSettings>>,
            /// Result of `list_scheduled_tasks`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub scheduled_tasks: Option<Vec<crate::ScheduledTaskView>>,
            /// Result of `create_scheduled_task` or `update_scheduled_task`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            #[schemars(with = "crate::ScheduledTaskView")]
            pub scheduled_task: Option<Box<crate::ScheduledTaskView>>,
            /// Result of `delete_scheduled_task`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub scheduled_task_deleted: Option<bool>,
            /// Result of `run_scheduled_task`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            #[schemars(with = "crate::ScheduledTaskRunResult")]
            pub scheduled_task_run: Option<Box<crate::ScheduledTaskRunResult>>,
            /// Result of `rotate_scheduled_task_webhook_token`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            #[schemars(with = "crate::scheduled_task::RotateWebhookTokenResult")]
            pub scheduled_task_webhook_rotation:
                Option<Box<crate::scheduled_task::RotateWebhookTokenResult>>,
            /// Result of `list_webhook_deliveries`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub webhook_deliveries: Option<Vec<crate::ScheduledTaskWebhookDelivery>>,
            /// Result of `test_webhook_task` and `replay_webhook_delivery`: the id of the queued request.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub webhook_delivery_id: Option<String>,
            /// Result of `test_gate_script`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GateScriptTest")]
            pub gate_script_test: Option<Box<crate::GateScriptTest>>,
            /// Result of `pause_thread_automations`: the routines it paused.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub paused_scheduled_task_ids: Option<Vec<String>>,
            /// Result of `list_app_event_catalog`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub app_event_catalog: Option<Vec<crate::AppEventCatalogItem>>,
            /// Result of `list_app_event_attempts`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub app_event_attempts: Option<Vec<crate::AppEventAttemptView>>,
            /// Result of `test_app_event_task`: the attempt the test event produced.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub app_event_attempt: Option<Box<crate::AppEventAttemptView>>,
            /// Result of `bot_exchange_list`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::BotExchangeList")]
            pub bot_exchanges: Option<Box<crate::BotExchangeList>>,
            /// Result of `bot_exchange_read`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::BotExchangePage")]
            pub bot_exchange_page: Option<Box<crate::BotExchangePage>>,
            /// Result of `bot_exchange_action`: the exchange after it.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::BotExchangeSummary")]
            pub bot_exchange: Option<Box<crate::BotExchangeSummary>>,
            /// Result of `list_bot_waits`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::BotWaitsSnapshot")]
            pub bot_waits: Option<Box<crate::BotWaitsSnapshot>>,
            /// Result of `cancel_bot_wait`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::BotWaitCancelResult")]
            pub bot_wait_cancelled: Option<Box<crate::BotWaitCancelResult>>,
            /// Result of `list_team_routines`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::TeamRoutinesListResult")]
            pub team_routines: Option<Box<crate::TeamRoutinesListResult>>,
            /// Result of `list_secrets`: metadata-only secret entries (never raw values).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "Vec<crate::ManagedSecretEntry>")]
            pub secrets: Option<Box<Vec<crate::ManagedSecretEntry>>>,
            /// Result of `create_secret` and `rotate_secret`: metadata-only secret entry (never raw value).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ManagedSecretEntry")]
            pub secret: Option<Box<crate::ManagedSecretEntry>>,
            /// Result of `revoke_secret`: id of the revoked host-managed secret.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "String")]
            pub revoked_secret_id: Option<Box<String>>,
            /// Result of `slack_channel`: the Slack connection (never its tokens) and the op's answer.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::SlackChannelResult")]
            pub slack_channel: Option<Box<crate::SlackChannelResult>>,
            /// Result of `bot_channel`: unified Slack/Discord/Telegram channel op answer
            /// (never carries stored credentials).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::BotChannelResult")]
            pub bot_channel: Option<Box<crate::BotChannelResult>>,
            /// Result of `bot_api` (B-08). Carries a plaintext key only after `enable` and
            /// `rotate_key`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::bot_api::BotApiResult")]
            pub bot_api: Option<Box<crate::bot_api::BotApiResult>>,
            /// Result of `proactive_action`: status, briefings, drafts, audit entries, or run outcome.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ProactiveActionResult")]
            pub proactive: Option<Box<crate::ProactiveActionResult>>,
            /// Result of `ssh_host_prepare`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::SshHostPrepareResult")]
            pub ssh_host_prepare: Option<Box<crate::SshHostPrepareResult>>,
            /// Result of `code_join_start`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::CodeJoinStarted")]
            pub code_join_started: Option<Box<crate::CodeJoinStarted>>,
            /// Result of `code_join_finish`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::CodeJoinResult")]
            pub code_join_result: Option<Box<crate::CodeJoinResult>>,
            /// Result of `code_join_answer`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::CodeJoinAnswer")]
            pub code_join_answer: Option<Box<crate::CodeJoinAnswer>>,
            /// Result of `account_join_answer`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::AccountJoinAnswer")]
            pub account_join_answer: Option<Box<crate::AccountJoinAnswer>>,
            /// Result of `machine_invite_create`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::MachineInvite")]
            pub machine_invite: Option<Box<crate::MachineInvite>>,
            /// Result of `machine_join_invite`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::MachineJoinResult")]
            pub machine_join: Option<Box<crate::MachineJoinResult>>,
            /// Result of `tailnet_peers_list`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::TailnetPeerList")]
            pub tailnet_peers: Option<Box<crate::TailnetPeerList>>,
            /// Result of `lan_lease`: connections on this network after the lease changed.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::LanConnectionsStatus")]
            pub lan_connections: Option<Box<crate::LanConnectionsStatus>>,
            /// Result of `ssh_hosts_list`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::SshHostList")]
            pub ssh_hosts: Option<Box<crate::SshHostList>>,
            /// Result of `ssh_connect`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::SshConnectResult")]
            pub ssh_connect: Option<Box<crate::SshConnectResult>>,
            /// Result of `ssh_forget`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::SshForgetResult")]
            pub ssh_forget: Option<Box<crate::SshForgetResult>>,
            /// Result of `identity_read` and `identity_set`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::MachineIdentity")]
            pub identity: Option<Box<crate::MachineIdentity>>,
            /// Result of `fleet_update_check`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::FleetUpdateCheckResult")]
            pub fleet_update_check: Option<Box<crate::FleetUpdateCheckResult>>,
            /// Result of `fleet_update_apply`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::FleetUpdateApplyResult")]
            pub fleet_update_apply: Option<Box<crate::FleetUpdateApplyResult>>,
            /// Result of `opencodex_sync`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::OpenCodexSyncResult")]
            pub opencodex_sync: Option<Box<crate::OpenCodexSyncResult>>,
            /// Soft-delete recovery receipt returned by `delete_thread` when 7-day soft-delete is active.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "ThreadDeleteReceipt")]
            pub delete_receipt: Option<Box<ThreadDeleteReceipt>>,
            /// Result of `list_delete_receipts`: active, non-expired soft-delete recovery receipts.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "Vec<ThreadDeleteReceipt>")]
            pub delete_receipts: Option<Box<Vec<ThreadDeleteReceipt>>>,
            /// Result of `purge_delete_receipt`: id of the permanently removed recovery receipt.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "String")]
            pub purged_delete_receipt_id: Option<Box<String>>,
            /// Result of `import_from_dev` (owner sessions: local UI or owner-paired Pen device; refused for MCP agents). Absent-only.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::DevImportReport")]
            pub dev_import: Option<crate::DevImportReport>,
            /// Result of `import_goat1_threads` (local UI only). Absent-only.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::Goat1ImportReport")]
            pub goat1_import: Option<Box<crate::Goat1ImportReport>>,
            /// Result of `list_codex_threads`. Absent-only.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::CodexCatalog")]
            pub codex_catalog: Option<Box<crate::CodexCatalog>>,
            /// Result of `import_codex_threads`. Absent-only.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::CodexImportReport")]
            pub codex_import: Option<Box<crate::CodexImportReport>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestActivity")]
            pub pull_request_timeline: Option<Box<crate::PullRequestActivity>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            pub pull_request_viewed_files: Option<Box<PullRequestViewedFiles>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            pub pull_request_check_log: Option<Box<PullRequestCheckLog>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            pub pull_request_workflow_runs: Option<Box<PullRequestWorkflowRuns>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestActionResult")]
            pub pull_request_action: Option<Box<crate::PullRequestActionResult>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestPermissionsResult")]
            pub pull_request_capabilities: Option<Box<crate::PullRequestPermissionsResult>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestReviewerCandidateList")]
            pub pull_request_reviewer_candidates: Option<Box<crate::PullRequestReviewerCandidateList>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestLabelCandidateList")]
            pub pull_request_label_candidates: Option<Box<crate::PullRequestLabelCandidateList>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "Vec<String>")]
            pub pull_request_base_candidates: Option<Vec<String>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestAssigneeCandidateList")]
            pub pull_request_assignee_candidates: Option<Box<crate::PullRequestAssigneeCandidateList>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[schemars(with = "crate::PullRequestMilestoneCandidateList")]
            #[ts(optional)]
            pub pull_request_milestone_candidates: Option<Box<crate::PullRequestMilestoneCandidateList>>,

            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestDiffResult")]
            pub pull_request_diff: Option<Box<crate::PullRequestDiffResult>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestDiffFileContentsResult")]
            pub pull_request_diff_file_contents: Option<Box<crate::PullRequestDiffFileContentsResult>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestLinkedThreads")]
            pub pull_request_linked_threads: Option<Box<crate::PullRequestLinkedThreads>>,
            /// Result of `live_view_take_control` and `live_view_release_control`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::LiveViewControlState")]
            pub live_view_control: Option<Box<crate::LiveViewControlState>>,
            /// Result of `live_view_remote_guard`: remote viewers' live-view control on this machine.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::LiveViewRemoteState")]
            pub live_view_remote: Option<Box<crate::LiveViewRemoteState>>,
            /// Result of `live_view_input` (carries `editable` for `probe` events).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::LiveViewInputAck")]
            pub live_view_input: Option<Box<crate::LiveViewInputAck>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            pub pull_request_deployments: Option<Box<PullRequestDeployments>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::IssueCommentPage")]
            pub issue_comments: Option<Box<crate::IssueCommentPage>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::IssueSearchPage")]
            pub issue_search: Option<Box<crate::IssueSearchPage>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::IssueWriteResult")]
            pub issue_write: Option<Box<crate::IssueWriteResult>>,
            /// Result of `orchestration_change` create_group and update_group: the group as it is now.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ThreadGroup")]
            pub thread_group: Option<Box<crate::ThreadGroup>>,
            /// Result of `orchestration_change` delete_group (or an update that left a batch empty).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ThreadGroupDeleteResult")]
            pub thread_group_deleted: Option<Box<crate::ThreadGroupDeleteResult>>,
            /// Result of `orchestration_change` force_stop.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ThreadForceStopResult")]
            pub force_stop: Option<Box<crate::ThreadForceStopResult>>,
            /// Result of queued-turn RPCs (`hold_queue`, `list_queued`, `edit_queued`,
            /// `cancel_queued`, `reorder_queued`, `resume_queue`): queue items, hold flag, and
            /// monotonic `queueRevision`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ThreadQueueSnapshot")]
            pub queue_state: Option<Box<crate::ThreadQueueSnapshot>>,
            /// Result of `create_side_chat` / `thread.side_chat.create`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ThreadSideChatCreateResult")]
            pub side_chat: Option<Box<crate::ThreadSideChatCreateResult>>,
            /// Result of `pre_compact_fork` / `thread.pre_compact_fork`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PreCompactForkResult")]
            pub pre_compact_fork: Option<Box<crate::PreCompactForkResult>>,
            /// Result of `external_job_list`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ExternalJobListPage")]
            pub external_job_list: Option<Box<crate::ExternalJobListPage>>,
            /// Result of `external_job_detail`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ExternalJobDetail")]
            pub external_job_detail: Option<Box<crate::ExternalJobDetail>>,
            /// Result of `external_job_mark_read`, `external_job_stop_running` and `external_job_archive`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ExternalJobActionResult")]
            pub external_job_action: Option<Box<crate::ExternalJobActionResult>>,
            /// Result of `codex_hooks` (`list` or `update`).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::CodexHooksResult")]
            pub codex_hooks: Option<Box<crate::CodexHooksResult>>,
            /// Result of `subscribe_board`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::BoardSubscription")]
            pub board_subscription: Option<Box<crate::BoardSubscription>>,
            /// Result of `board_action`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::BoardWsActionResult")]
            pub board_action: Option<Box<crate::BoardWsActionResult>>,
            /// Result of patch_provider_accounts: the driver's account settings right after the edit.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ProviderAccounts")]
            pub provider_accounts: Option<Box<crate::ProviderAccounts>>,
            /// Result of provider_consume_reset_credit.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ProviderResetCreditOutcome")]
            pub reset_credit_outcome: Option<crate::ProviderResetCreditOutcome>,
            /// set_provider_instance: the change is saved, and this is why GOAT does not use something of it while the Vault
            /// fence is on. A sentence for the person. Absent when everything counts.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "String")]
            pub provider_notice: Option<String>,
            /// Result of `delete_finished_threads`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ThreadCleanupResult")]
            pub thread_cleanup: Option<Box<crate::ThreadCleanupResult>>,
            /// Result of `offload_thread`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ThreadOffloadResult")]
            pub thread_offload: Option<Box<crate::ThreadOffloadResult>>,
            /// Result of `cloud_agent`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::CloudAgentResult")]
            pub cloud_agent: Option<Box<crate::CloudAgentResult>>,
            /// Result of `mark_group_read`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GroupReadResult")]
            pub group_read: Option<Box<crate::GroupReadResult>>,
            /// Result of mark_read_many.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::MarkReadManyResult")]
            pub mark_read_many: Option<Box<crate::MarkReadManyResult>>,
        }
    };
}
