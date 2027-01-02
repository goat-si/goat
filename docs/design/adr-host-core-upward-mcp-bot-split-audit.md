# Audit tables: host-core upward split of the MCP host halves and the bot services

- **Status:** dated measurement (2026-12-10), taken before the split landed on 2026-12-11; not the current tree.
- **Base:** `origin/goat2` `e5d3e47385a`; paths are relative to `crates/goat2-host-core/src/`.
- **Decision and reading guide:** [adr-host-core-upward-mcp-bot-split.md](adr-host-core-upward-mcp-bot-split.md).
- **Tool:** [adr-host-core-upward-probe.py](adr-host-core-upward-probe.py), run from the repository root on a clean
  `crates/goat2-host-core/src`. Each `backrefs` or `needs` run first checks that the untouched base builds, then runs two
  `cargo check -p goat2-host-core --lib` passes (all items, then members only) and restores the files it rewrote. The
  sections below are its output, unedited.

The two move sets:

- **MCP cluster** (moves to `goat2-host-mcp-dispatch`): `mcp/artifacts mcp/control_extended mcp/device_dispatch mcp/docs mcp/environment mcp/extra_dispatch mcp/host_status mcp/part5_ops mcp/schedule mcp/ssh_connect core/mcp_ops`.
- **Bot move set** (moves to `goat2-host-bot`): `bot/alerts bot/attention bot/brief bot/chat_tabs bot/commands bot/decisions bot/expiry bot/guards bot/mcp bot/notes bot/pool bot/pool_brain bot/pool_sync bot/pool_view bot/proposals bot/receipt_lang bot/tools bot/waits bot/waits_ssrf bot/watchdog bot/work_ledger bot/async_promise bot/mod.rs`.

## A1. Every line outside `mcp/` that names an item inside it

Used in ADR §5.1 and §5.2. A `re-export` line reaches the item only through a re-export.

```sh
python3 docs/design/adr-host-core-upward-probe.py backrefs mcp
```

```text
back-references into mcp: 231 lines in 45 files; 43 lines reach the item only through a re-export; 0 lines are in --above (privacy errors: 291 + 23 members pass; derived errors ignored: 2)
  artifacts.rs:122  mcp::remote_dispatch::resolve_target_machine
  artifacts.rs:124  mcp::remote_dispatch::artifact_render_remote
  bot/decisions.rs:639  mcp::remote_dispatch::resolve_target_host
  bot/decisions.rs:684  mcp::remote_dispatch::decision_list_launched
  bot/decisions.rs:694  mcp::remote_dispatch::RemoteDecisions::default
  bot/decisions.rs:704  mcp::remote_dispatch::RemoteDecisions
  bot/decisions.rs:710  field mcp::remote_dispatch::decisions::RemoteDecisions.items
  bot/decisions.rs:711  field mcp::remote_dispatch::decisions::RemoteDecisions.unreadable
  bot/decisions.rs:715  field mcp::remote_dispatch::decisions::RemoteDecisions.truncated
  bot/decisions.rs:734  field mcp::remote_dispatch::decisions::RemoteDecisions.unavailable_hosts
  bot/decisions.rs:735  field mcp::remote_dispatch::decisions::RemoteDecisions.unavailable_hosts
  bot/decisions.rs:790  mcp::remote_dispatch::decision_machine
  bot/decisions.rs:798  mcp::remote_dispatch::decision_read_remote
  bot/pool_sync.rs:631  mcp::remote_dispatch::pool_replica_push_rpc
  bot/tools.rs:142  method queue_cancels_from
  bot/tools.rs:150  mcp::remote_dispatch::run_pending_cancels
  bot/tools.rs:196  method queue_cancels_from
  bot/tools.rs:204  mcp::remote_dispatch::run_pending_cancels
  bot/tools.rs:261  mcp::remote_dispatch::run_pending_cancels
  bot/tools.rs:273  mcp::remote_dispatch::RemoteDispatchService
  bot/tools.rs:279  method pending_cancels
  control/decommission.rs:36  mcp::remote_dispatch::MachineDrainAnswer
  control/machine.rs:785  mcp::remote_dispatch::machine_drain_rpc
  control/machine.rs:786  mcp::remote_dispatch::MachineDrainAnswer::Answered
  control/machine.rs:794  mcp::remote_dispatch::MachineDrainAnswer::Outdated
  control/machine.rs:798  mcp::remote_dispatch::MachineDrainAnswer::Unreachable
  control/machine.rs:801  mcp::remote_dispatch::MachineDrainAnswer::Unknown
  control/remote_settings.rs:244  mcp::remote_dispatch::ui_remote_patch_provider_instance
  control/remote_settings.rs:274  mcp::remote_dispatch::ui_remote_settings
  core/actor/finish.rs:748  method record_local_run_wait_delivered
  core/actor/finish.rs:809  method record_local_run_wait_delivered
  core/actor/started.rs:828  mcp::remote_dispatch::resolve_remote_thread_contexts_for_batch
  core/card_overlay.rs:108  mcp::remote_dispatch::bound_origin_environment_id
  core/commands.rs:510  mcp::remote_dispatch::ui_remote_projects
  core/commands.rs:2090  method reconcile_card_holds
  core/commands.rs:2097  mcp::remote_dispatch::ui_list_refs
  core/commands.rs:2235  mcp::remote_dispatch::PeerDialer
  core/commands.rs:2236  method current_dialer
  core/commands.rs:2243  mcp::remote_dispatch::ui_thread_panel
  core/commands.rs:2253  mcp::remote_dispatch::ui_remote_settings
  core/commands.rs:2263  mcp::remote_dispatch::ui_remote_projects
  core/commands.rs:2273  mcp::remote_dispatch::resolve_target_machine
  core/commands.rs:2279  mcp::remote_dispatch::ui_asset_url
  core/commands.rs:2380  method view_thread
  core/commands.rs:2385  method open_remote_view
  core/commands.rs:2396  method thread_child_machines
  core/commands.rs:2839  mcp::remote_dispatch::PeerRpcRequest
  core/commands.rs:2840  mcp::remote_dispatch::PeerRpcResponse
  core/commands.rs:2841  mcp::remote_dispatch::handle_peer_rpc
  core/commands.rs:2847  mcp::remote_dispatch::PeerRpcRequest
  core/commands.rs:2849  mcp::remote_dispatch::PeerRpcResponse
  core/commands.rs:2850  mcp::remote_dispatch::handle_peer_rpc_with_access
  core/commands/execute_0_1.rs:190  mcp::remote_dispatch::ui_start_remote
  core/commands/execute_0_1.rs:193  mcp::remote_dispatch::UiStartRequest
  core/commands/execute_11_13.rs:22  mcp::schedule::validate_time_of_day
  core/commands/execute_11_13.rs:60  mcp::schedule::validate_nonblank_bounded
  core/commands/execute_8_9_14.rs:138  mcp::part5_ops::box_person_worktree_handoff
  core/commands/merge_back.rs:257  mcp::remote_dispatch::resolve_target_machine
  core/commands/routing.rs:80  mcp::artifacts::ui_command
  core/commands/routing.rs:162  mcp::remote_dispatch::local_device_id
  core/commands/routing.rs:292  mcp::remote_dispatch::ui_asset_url
  core/commands/routing.rs:503  mcp::remote_dispatch::ui_new_thread_options
  core/commands/routing.rs:590  mcp::remote_dispatch::local_device_id
  core/commands/routing.rs:621  mcp::remote_dispatch::resolve_target_machine
  core/commands/routing.rs:652  mcp::remote_dispatch::ui_thread_control
  core/commands/routing.rs:672  mcp::remote_dispatch::local_device_id
  core/commands/routing.rs:683  mcp::remote_dispatch::resolve_target_machine
  core/commands/routing.rs:741  mcp::remote_dispatch::local_device_id
  core/commands/routing.rs:752  mcp::remote_dispatch::resolve_target_machine
  core/commands/workspace.rs:169  mcp::remote_dispatch::check_peer_workspace_binding
  core/fork/merge_receipt.rs:11  keys
  core/host_lifecycle.rs:40  method restore_watchers
  core/host_lifecycle.rs:41  mcp::remote_dispatch::start_cancel_retries
  core/host_lifecycle.rs:248  mcp::remote_dispatch::PeerDialer
  core/host_lifecycle.rs:249  method set_dialer
  core/host_lifecycle.rs:258  mcp::remote_dispatch::RemoteDispatchService
  core/host_lifecycle.rs:296  method shutdown
  core/host_mcp.rs:36  mcp::keys::KeysHandle
  core/host_mcp.rs:197  mcp::keys::KeysHandle
  core/host_mcp.rs:198  mcp::keys::open_handle_explained
  core/host_mesh.rs:37  mcp::remote_dispatch::RemoteDispatchService
  core/host_mesh.rs:70  mcp::remote_dispatch::RemoteDispatchService::open; method open
  core/host_mesh.rs:72  mcp::remote_dispatch::PenPeerDialer::new; method new
  core/host_mesh.rs:175  mcp::remote_dispatch::RemoteDispatchService
  core/host_open.rs:601  mcp::remote_dispatch::PeerPhoneTransport
  core/host_open.rs:607  mcp::remote_dispatch::PeerAssetReader
  core/mcp_ops.rs:557  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops.rs:565  mcp::remote_dispatch::project_remote
  core/mcp_ops.rs:603  mcp::keys::KeysHandle
  core/mcp_ops.rs:833  mcp::remote_dispatch::surface_with_host
  core/mcp_ops.rs:875  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops.rs:877  mcp::remote_dispatch::thread_stop_remote
  core/mcp_ops.rs:912  mcp::remote_dispatch::thread_launch
  core/mcp_ops.rs:920  mcp::remote_dispatch::task_create
  core/mcp_ops.rs:942  mcp::remote_dispatch::thread_status
  core/mcp_ops.rs:950  mcp::remote_dispatch::origin_report
  core/mcp_ops.rs:958  mcp::remote_dispatch::artifact_transfer::pull
  core/mcp_ops.rs:966  mcp::remote_dispatch::artifact_transfer::push
  core/mcp_ops.rs:1123  mcp::schedule::ScheduleCreateArgs
  core/mcp_ops.rs:1131  mcp::schedule::ScheduleListArgs
  core/mcp_ops.rs:1133  mcp::schedule::validate_list
  core/mcp_ops.rs:1163  mcp::schedule::ScheduleUpdateArgs
  core/mcp_ops.rs:1171  mcp::schedule::ScheduleDeleteArgs
  core/mcp_ops.rs:1179  mcp::schedule::ScheduleRunArgs
  core/mcp_ops.rs:1187  mcp::schedule::ScheduleDeliveryListArgs
  core/mcp_ops.rs:1189  mcp::schedule::validate_delivery_list
  core/mcp_ops.rs:1214  mcp::schedule::SchedulerStatusArgs
  core/mcp_ops.rs:1216  mcp::schedule::execute_scheduler_status
  core/mcp_ops.rs:1265  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops.rs:1292  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops.rs:1294  mcp::remote_dispatch::thread_resend_remote
  core/mcp_ops.rs:1325  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops.rs:1584  mcp::host_status::execute
  core/mcp_ops.rs:1605  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops.rs:1620  mcp::extra_dispatch::queue_with_host
  core/mcp_ops.rs:1692  mcp::remote_dispatch::decision_machine
  core/mcp_ops.rs:1700  mcp::remote_dispatch::decision_answer_remote
  core/mcp_ops.rs:1755  mcp::control_extended::precheck_write
  core/mcp_ops.rs:1765  mcp::extra_dispatch::authorize_extra_write
  core/mcp_ops.rs:2120  mcp::remote_dispatch::thread_unwatch
  core/mcp_ops.rs:2129  mcp::artifacts::handles
  core/mcp_ops.rs:2130  mcp::artifacts::handle_host
  core/mcp_ops.rs:2132  mcp::device_dispatch::handles
  core/mcp_ops.rs:2133  mcp::device_dispatch::handle_host
  core/mcp_ops.rs:2135  mcp::control_extended::handles
  core/mcp_ops.rs:2136  mcp::control_extended::handle_host
  core/mcp_ops.rs:2138  mcp::extra_dispatch::handle_host
  core/mcp_ops.rs:2142  mcp::device_dispatch::authorize_device_access
  core/mcp_ops.rs:2151  mcp::part5_ops::authorize_host
  core/mcp_ops.rs:2160  mcp::part5_ops::handle_host
  core/mcp_ops/access.rs:315  method is_local_launch_of
  core/mcp_ops/attachments_requests.rs:486  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/attachments_requests.rs:512  mcp::remote_dispatch::host_diagnostics_remote
  core/mcp_ops/child_start.rs:419  mcp::agent_attachments::upload_into
  core/mcp_ops/child_wait.rs:276  mcp::remote_dispatch::resolve_target_machine
  core/mcp_ops/decisions_tasks.rs:220  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/decisions_tasks.rs:225  mcp::remote_dispatch::thread_status
  core/mcp_ops/decisions_tasks.rs:304  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/decisions_tasks.rs:345  mcp::extra_dispatch::authorize_task_cancel
  core/mcp_ops/decisions_tasks.rs:349  mcp::keys::key_for
  core/mcp_ops/decisions_tasks.rs:359  mcp::keys::Keys::Durable
  core/mcp_ops/decisions_tasks.rs:364  mcp::keys::now_ms
  core/mcp_ops/decisions_tasks.rs:368  mcp::keys::Found::Reserved
  core/mcp_ops/decisions_tasks.rs:369  mcp::keys::Found::Replay
  core/mcp_ops/decisions_tasks.rs:370  mcp::keys::Found::Mismatch
  core/mcp_ops/decisions_tasks.rs:377  mcp::keys::Found::Unknown
  core/mcp_ops/decisions_tasks.rs:394  mcp::keys::Keys::Unavailable
  core/mcp_ops/decisions_tasks.rs:402  mcp::keys::Keys::Memory
  core/mcp_ops/decisions_tasks.rs:409  mcp::remote_dispatch::task_cancel_remote
  core/mcp_ops/decisions_tasks.rs:448  mcp::keys::now_ms
  core/mcp_ops/decisions_tasks.rs:465  mcp::keys::KeyStore
  core/mcp_ops/decisions_tasks.rs:466  mcp::keys::Key
  core/mcp_ops/decisions_tasks.rs:468  mcp::remote_dispatch::RemoteCancelOutcome
  core/mcp_ops/decisions_tasks.rs:470  mcp::remote_dispatch::RemoteCancelOutcome
  core/mcp_ops/decisions_tasks.rs:483  mcp::keys::now_ms
  core/mcp_ops/environment.rs:213  mcp::host_status::order_members_by_work
  core/mcp_ops/inbox_watch.rs:502  mcp::remote_dispatch::thread_wait_remote
  core/mcp_ops/mailbox.rs:316  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/projects.rs:12  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/projects.rs:20  mcp::remote_dispatch::project_remote
  core/mcp_ops/schedules.rs:210  mcp::schedule::ScheduleCreateArgs
  core/mcp_ops/schedules.rs:297  mcp::schedule::ScheduleCreateArgs
  core/mcp_ops/schedules.rs:342  mcp::schedule::ScheduleUpdateArgs
  core/mcp_ops/schedules.rs:388  mcp::schedule::ScheduleUpdateArgs
  core/mcp_ops/schedules.rs:501  mcp::schedule::ScheduleTriggerKind::Webhook
  core/mcp_ops/schedules.rs:552  mcp::schedule::ScheduleDeleteArgs
  core/mcp_ops/schedules.rs:554  mcp::schedule::validate_delete
  core/mcp_ops/schedules.rs:617  mcp::schedule
  core/mcp_ops/schedules.rs:671  mcp::schedule
  core/mcp_ops/schedules.rs:744  mcp::schedule::ScheduleRunArgs
  core/mcp_ops/schedules.rs:746  mcp::schedule::validate_run
  core/mcp_ops/schedules.rs:810  mcp::schedule::ScheduleCreateArgs
  core/mcp_ops/schedules.rs:812  mcp::schedule::validate_create
  core/mcp_ops/schedules.rs:818  mcp::schedule::ScheduleTriggerKind::Webhook
  core/mcp_ops/schedules.rs:824  mcp::schedule::ScheduleUpdateArgs
  core/mcp_ops/schedules.rs:826  mcp::schedule::validate_update
  core/mcp_ops/schedules.rs:834  mcp::schedule::ScheduleTriggerKind::Webhook
  core/mcp_ops/summaries.rs:190  mcp::schedule::NotificationPolicy
  core/mcp_ops/summaries.rs:192  mcp::schedule::NotificationPolicy
  core/mcp_ops/summaries.rs:202  mcp::schedule::ScheduleTriggerInput
  core/mcp_ops/summaries.rs:208  mcp::schedule::ScheduleTriggerKind
  core/mcp_ops/thread_actions.rs:171  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/thread_actions.rs:176  mcp::remote_dispatch::thread_organize_remote
  core/mcp_ops/thread_list.rs:14  mcp::remote_dispatch::thread_list_everywhere
  core/mcp_ops/thread_list.rs:17  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/thread_list.rs:22  mcp::remote_dispatch::thread_list_remote
  core/mcp_ops/thread_read_wait.rs:60  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/thread_read_wait.rs:65  mcp::remote_dispatch::thread_read_remote
  core/mcp_ops/thread_read_wait.rs:199  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/thread_read_wait.rs:204  mcp::remote_dispatch::thread_wait_remote
  core/mcp_ops/thread_read_wait.rs:346  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/thread_read_wait.rs:397  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/thread_read_wait.rs:399  mcp::remote_dispatch::thread_interrupt_remote
  core/mcp_ops/thread_read_wait.rs:421  mcp::remote_dispatch::stop_cascade_here
  core/mcp_ops/thread_search.rs:28  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/thread_send.rs:28  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/thread_send.rs:58  mcp::agent_attachments::admit_for_caller
  core/mcp_ops/thread_send.rs:69  mcp::agent_attachments::guard
  core/mcp_ops/thread_send.rs:78  mcp::remote_dispatch::thread_send_remote
  core/mcp_ops/thread_send.rs:338  mcp::agent_attachments::admit_for_caller
  core/mcp_ops/thread_send.rs:345  mcp::agent_attachments::guard
  core/mcp_ops/thread_send.rs:477  mcp::agent_attachments::upload_into
  core/mcp_ops/thread_send.rs:643  mcp::agent_attachments::deliver
  core/mcp_ops/thread_send.rs:648  mcp::agent_attachments::Delivery::InputWithCeiling
  core/mcp_ops/thread_send.rs:653  mcp::agent_attachments::DeliverError::Refused
  core/mcp_ops/thread_send.rs:654  mcp::agent_attachments::DeliverError::Surface
  core/mcp_ops/thread_start.rs:96  mcp::remote_dispatch::resolve_target_machine
  core/mcp_ops/thread_start.rs:104  mcp::remote_dispatch::task_create
  core/mcp_ops/thread_start.rs:134  mcp::agent_attachments::admit_for_caller
  core/mcp_ops/thread_start.rs:353  mcp::agent_attachments::deliver
  core/mcp_ops/thread_start.rs:358  mcp::agent_attachments::Delivery::Input
  core/mcp_ops/thread_start.rs:363  mcp::agent_attachments::DeliverError::Surface
  core/mcp_ops/thread_start.rs:369  mcp::agent_attachments::DeliverError::Refused
  core/mcp_ops/thread_start.rs:513  mcp::remote_dispatch::place_project
  core/mcp_ops/thread_start.rs:664  mcp::agent_attachments::deliver
  core/mcp_ops/thread_start.rs:669  mcp::agent_attachments::Delivery::Input
  core/mcp_ops/thread_start.rs:674  mcp::agent_attachments::DeliverError::Surface
  core/mcp_ops/thread_start.rs:681  mcp::agent_attachments::DeliverError::Refused
  core/mcp_ops/waits.rs:347  mcp::remote_dispatch::resolve_target_host
  core/mcp_ops/waits.rs:352  mcp::remote_dispatch::thread_wait_remote
  core/wait_promotion.rs:125  method completion_wake_covered
  opencodex_child_sync.rs:68  mcp::remote_dispatch::opencodex_child_sync_rpc
  opencodex_child_sync.rs:113  method current_dialer
  opencodex_child_sync.rs:151  mcp::remote_dispatch::fleet_update_report_rpc
  opencodex_child_sync.rs:191  mcp::remote_dispatch::fleet_update_apply_rpc
  worktree/restore/fresh.rs:140  mcp::remote_dispatch::check_peer_workspace_binding
  worktree/restore/fresh.rs:142  mcp::remote_dispatch::check_peer_restore_project
  worktree/restore/fresh.rs:176  mcp::remote_dispatch::check_peer_workspace_binding
  worktree/restore/in_place.rs:77  mcp::remote_dispatch::check_peer_workspace_binding
  worktree/restore/in_place.rs:79  mcp::remote_dispatch::check_peer_restore_project
  worktree/restore/in_place.rs:143  mcp::remote_dispatch::check_peer_workspace_binding
  re-export control/gate.rs:749  mcp::code_run::current_active_code_cell [through a re-export]
  re-export core/actor.rs:207  mcp::listed [through a re-export]
  re-export core/actor.rs:228  mcp::listed [through a re-export]
  re-export core/actor.rs:231  mcp::code_mode::static_native_code_mode [through a re-export]
  re-export core/actor/begin_run_helpers.rs:266  mcp::listed [through a re-export]
  re-export core/actor/permit.rs:474  mcp::code_mode::static_native_code_mode [through a re-export]
  re-export core/actor/permit.rs:527  mcp::listed [through a re-export]
  re-export core/actor/permit.rs:650  mcp::listed [through a re-export]
  re-export core/actor/permit.rs:651  mcp::listed [through a re-export]
  re-export core/actor/permit.rs:669  mcp::listed [through a re-export]
  re-export core/actor/permit.rs:782  mcp::listed [through a re-export]
  re-export core/actor/permit.rs:795  mcp::listed [through a re-export]
  re-export core/actor/permit.rs:837  mcp::listed [through a re-export]
  re-export core/actor/started.rs:885  mcp::listed [through a re-export]
  re-export core/actor/started.rs:889  mcp::listed [through a re-export]
  re-export core/commands/merge_back.rs:338  mcp::key_domains::merge_back::Rejection [through a re-export]
  re-export core/commands/merge_back.rs:340  mcp::key_domains::merge_back::Rejection [through a re-export]
  re-export core/commands/merge_back.rs:362  mcp::key_domains::merge_back::Rejection [through a re-export]
  re-export core/fork/merge.rs:6  mcp::key_domains::merge_back::Boundary [through a re-export]
  re-export core/fork/merge_receipt.rs:10  key_domains [through a re-export]
  re-export core/host_mcp.rs:16  mcp::code_mode::CodeModeProbeStore [through a re-export]
  re-export core/host_mcp.rs:26  mcp::cell_recover::CellRecovery [through a re-export]
  re-export core/host_mcp.rs:52  mcp::code_mode::CodeModeProbeStore::new [through a re-export]
  re-export core/host_mcp.rs:110  mcp::code_mode::CodeModeProbeStore [through a re-export]
  re-export core/host_mcp.rs:156  mcp::cell_recover::CellRecovery [through a re-export]
  re-export core/host_publish.rs:575  mcp::cell_recover::CodeRunSnapshot [through a re-export]
  re-export core/host_publish.rs:616  mcp::cell_recover::apply_code_run_snapshot [through a re-export]
  re-export core/mcp_ops.rs:34  mcp::outbound::MCP_LIST_PAGE_MAX_BYTES [through a re-export]
  re-export core/mcp_ops.rs:1822  mcp::code_mode::DEFAULT_PROBE_WAIT [through a re-export]
  re-export core/mcp_ops.rs:1923  mcp::cell_recover::CodeRunSnapshot [through a re-export]
  re-export core/mcp_ops.rs:1948  mcp::cell_recover::CodeRunSnapshot [through a re-export]
  re-export core/mcp_ops/thread_start.rs:22  mcp::code_run::current_active_code_cell [through a re-export]
  re-export core/mcp_ops/workspace.rs:237  mcp::workspace_path::AgentPathError [through a re-export]
  re-export core/mcp_ops/workspace.rs:239  mcp::workspace_path::AgentPathError::Io [through a re-export]
  re-export core/mcp_ops/workspace.rs:255  mcp::workspace_path::PrivateData [through a re-export]
  re-export core/mcp_ops/workspace.rs:256  mcp::workspace_path::PrivateData::new [through a re-export]
  re-export core/mcp_ops/workspace_files.rs:12  mcp::workspace_path::valid_agent_relative_path [through a re-export]
  re-export core/mcp_ops/workspace_files.rs:173  mcp::workspace_path::valid_agent_relative_path [through a re-export]
  re-export core/mcp_ops/workspace_files.rs:355  mcp::workspace_path::valid_agent_relative_path [through a re-export]
  re-export core/mcp_ops/workspace_files.rs:471  mcp::workspace_path::valid_agent_relative_path [through a re-export]
  re-export cua/desk/open.rs:70  mcp::code_run::current_active_code_cell [through a re-export]
  re-export grants.rs:343  mcp::code_run::current_active_code_cell [through a re-export]
  re-export scheduled_tasks/gate.rs:455  mcp::code_run::current_active_code_cell [through a re-export]
```

## A2. Every line outside `bot/` that names an item inside it

Used in ADR §6.1.

```sh
python3 docs/design/adr-host-core-upward-probe.py backrefs bot
```

```text
back-references into bot: 404 lines in 82 files; 0 lines reach the item only through a re-export; 0 lines are in --above (privacy errors: 411 + 51 members pass; derived errors ignored: 0)
  channels/slack_runtime/flow.rs:254  bot::untrusted::frame_channel_inbound
  core/actor.rs:643  bot::escalation::Pending
  core/actor.rs:644  bot::escalation::Grant
  core/actor.rs:1453  bot::registry::bot_of_thread
  core/actor.rs:1498  bot::registry::bot_of_thread
  core/actor.rs:1712  bot::models::ModelRefusal
  core/actor.rs:1837  bot::registry::persisted_pending_deferred_switch
  core/actor.rs:2061  bot::routing::exceeds
  core/actor.rs:2188  bot::engine_steers
  core/actor.rs:2387  bot::from_person
  core/actor.rs:2817  bot::capabilities::effective_thread_capabilities
  core/actor.rs:2858  bot::capabilities::personal_memory_access
  core/actor/accept.rs:16  bot::escalation::consume_grant; field escalation::Pending.digest
  core/actor/accept.rs:44  method recipient_mode
  core/actor/accept.rs:57  bot::escalation::Pending
  core/actor/accept.rs:66  bot::capabilities::effective_thread_capabilities
  core/actor/accept.rs:68  bot::capabilities::effective_thread_capabilities
  core/actor/accept.rs:72  field escalation::Pending.run
  core/actor/accept.rs:81  bot::capabilities::evaluate_message_escalation
  core/actor/accept.rs:94  bot::routing::exceeds
  core/actor/accept.rs:96  bot::escalation::approval_matches
  core/actor/accept.rs:117  bot::capabilities::EscalationVerdict::Allow
  core/actor/accept.rs:118  bot::capabilities::EscalationVerdict::HardBlock
  core/actor/accept.rs:126  bot::capabilities::EscalationVerdict::NeedsHumanApproval
  core/actor/accept.rs:128  bot::capabilities::EscalationVerdict::NeedsHumanApproval
  core/actor/accept.rs:216  bot::routing::exceeds
  core/actor/accept.rs:346  bot::escalation::Pending
  core/actor/accept.rs:368  bot::escalation::Pending
  core/actor/accept.rs:375  bot::guards::nudge_is_stale
  core/actor/accept.rs:436  bot::routing::exceeds
  core/actor/accept.rs:492  bot::capabilities::effective_thread_capabilities
  core/actor/accept.rs:507  bot::input_mode
  core/actor/accept.rs:778  bot::waits::wake_fence_valid
  core/actor/accept.rs:811  bot::guards::watch_child_report
  core/actor/accept.rs:834  bot::input_accepted
  core/actor/begin_run.rs:42  bot::tools::refusal
  core/actor/begin_run.rs:275  bot::capabilities::personal_memory_access
  core/actor/begin_run.rs:281  bot::apply_brief
  core/actor/begin_run.rs:290  bot::apply_restricted_brief
  core/actor/begin_run.rs:294  bot::capabilities::personal_memory_access
  core/actor/begin_run.rs:298  method withhold_notes_in
  core/actor/begin_run.rs:323  bot::frame_turn
  core/actor/begin_run.rs:332  bot::inputs_bound
  core/actor/begin_run.rs:452  method withhold_notes_in
  core/actor/begin_run.rs:584  method withhold_notes_in
  core/actor/begin_run.rs:685  bot::brief_taken
  core/actor/begin_run.rs:759  bot::inputs_dropped
  core/actor/begin_run.rs:798  bot::inputs_unbound
  core/actor/begin_run.rs:858  bot::inputs_dropped
  core/actor/begin_run_helpers.rs:8  bot::brief::HandoffContext
  core/actor/begin_run_helpers.rs:142  bot::capabilities::personal_memory_access
  core/actor/begin_run_helpers.rs:143  bot::brief::HandoffContext
  core/actor/begin_run_helpers.rs:189  bot::brief::HandoffContext
  core/actor/begin_run_helpers.rs:294  bot::capabilities::effective_thread_capabilities
  core/actor/begin_run_helpers.rs:396  bot::capabilities::personal_memory_access
  core/actor/begin_run_helpers.rs:404  bot::capabilities::effective_thread_capabilities
  core/actor/engine_events.rs:331  bot::routing::opened
  core/actor/engine_events.rs:750  bot::inputs_unbound
  core/actor/finish.rs:513  bot::capabilities::personal_memory_access
  core/actor/finish.rs:540  bot::capabilities::effective_thread_capabilities
  core/actor/finish.rs:580  bot::run_finished
  core/actor/finish.rs:594  bot::guards::check_promise
  core/actor/finish.rs:602  bot::guards::schedule_finished
  core/actor/handle.rs:172  bot::watchdog::stall_can_stop
  core/actor/handle.rs:383  bot::waits::claim_wake_fence
  core/actor/handle.rs:433  bot::waits::wake_fence_valid
  core/actor/handle.rs:445  bot::waits::wake_fence_valid
  core/actor/handle.rs:642  bot::registry::thread_selection
  core/actor/handle.rs:653  bot::models::deferred_selection
  core/actor/handle.rs:686  bot::escalation::is_request
  core/actor/handle.rs:699  bot::escalation::is_request
  core/actor/handle.rs:712  bot::escalation::is_request
  core/actor/handle.rs:721  bot::routing::exceeds
  core/actor/permit.rs:141  bot::tools::refusal
  core/actor/permit.rs:195  bot::rotation_due
  core/actor/permit.rs:500  bot::capabilities::effective_thread_capabilities
  core/actor/permit.rs:549  bot::capabilities::effective_thread_capabilities
  core/actor/permit.rs:554  bot::capabilities::personal_memory_access
  core/actor/permit.rs:708  bot::capabilities::effective_thread_capabilities
  core/actor/permit.rs:852  bot::capabilities::effective_thread_capabilities
  core/actor/resolve.rs:37  bot::escalation::is_request
  core/actor/resolve.rs:67  bot::asks::is_agent_ask
  core/actor/resolve.rs:68  bot::escalation::is_request
  core/actor/resolve.rs:69  bot::asks::expired
  core/actor/resolve.rs:304  bot::asks::is_agent_ask
  core/actor/resolve.rs:329  bot::asks::questions_of
  core/actor/resolve.rs:359  bot::asks::is_agent_ask
  core/actor/resolve.rs:363  bot::asks::questions_of
  core/actor/resolve.rs:370  bot::asks::answers_text
  core/actor/resolve.rs:378  bot::asks::delivery_text
  core/actor/resolve.rs:497  bot::routing::exceeds
  core/actor/started.rs:66  bot::brief_needed
  core/actor/started.rs:67  bot::capabilities::personal_memory_access
  core/actor/started.rs:566  bot::model_policy
  core/actor/started.rs:589  bot::registry::bot_of_thread
  core/actor/started.rs:606  bot::output_allowed
  core/actor/started.rs:623  bot::model_policy::enabled
  core/actor/started.rs:635  bot::model_policy::actual_execution
  core/actor/started.rs:687  bot::inputs_dropped
  core/actor/started.rs:763  bot::capabilities::effective_thread_capabilities
  core/actor/started.rs:814  bot::capabilities::effective_thread_capabilities
  core/actor/started.rs:841  bot::capabilities::is_local_owner_delegated_worker_message
  core/actor/steer.rs:86  bot::frame_steer
  core/actor/steer.rs:90  bot::inputs_bound
  core/actor/steer.rs:93  bot::capabilities::effective_thread_capabilities
  core/actor/steer.rs:154  bot::inputs_unbound
  core/actor/steer.rs:179  bot::inputs_dropped
  core/actor/stop.rs:86  bot::routing::exceeds
  core/actor/stop.rs:194  bot::guards::child_reports_answered_by_thread
  core/actor/stop.rs:266  bot::guards::child_reports_answered_by_thread
  core/actor/stop.rs:338  bot::guards::child_reports_stopped
  core/actor/switch.rs:10  bot::registry::set_pending_deferred_switch
  core/actor/switch.rs:18  bot::registry::sync_bot_after_deferred_switch
  core/actor/switch.rs:248  bot::models::deferred_selection
  core/actor/switch.rs:311  bot::registry::thread_selection
  core/commands.rs:626  bot::escalation::is_request
  core/commands.rs:659  bot::escalation::is_request
  core/commands.rs:2146  bot::model_policy::enabled
  core/commands.rs:2179  bot::watchdog::serves_rows
  core/commands.rs:2182  bot::watchdog::serves_rows
  core/commands.rs:2185  bot::watchdog::work_rows
  core/commands.rs:2353  bot::attention::serve
  core/commands.rs:2358  bot::attention::serve_snapshot
  core/commands.rs:2362  bot::attention::refresh_snapshots
  core/commands.rs:2647  bot::registry::default_model_chosen_by_host
  core/commands.rs:2706  bot::alerts::watch
  core/commands.rs:2712  bot::alerts::AlertsError
  core/commands.rs:2715  bot::alerts::page_after
  core/commands.rs:2718  field bot::alerts::AttentionPage.gap
  core/commands.rs:2720  field bot::alerts::AttentionPage.events
  core/commands.rs:2744  bot::pool_view::for_clients
  core/commands.rs:2745  bot::pool_view::brain_for_clients
  core/commands/create.rs:138  bot::registry::is_bot_thread
  core/commands/create.rs:141  bot::registry::bot_of_thread
  core/commands/create.rs:195  bot::capabilities::spawn_ceiling
  core/commands/execute_0_1.rs:185  bot::routing::exceeds
  core/commands/execute_0_1.rs:506  bot::registry::bot_of_thread
  core/commands/execute_11_13.rs:670  bot::pool_view::PrimarySetError
  core/commands/execute_11_13.rs:777  bot::capabilities::effective_bot_capabilities
  core/commands/execute_2_3.rs:704  bot::registry::bot_of_thread
  core/commands/execute_2_3.rs:717  bot::registry::default_model_chosen_by_host
  core/commands/execute_2_3.rs:732  bot::model_policy::OverrideRefusal
  core/commands/execute_2_3.rs:750  bot::registry::bot_of_thread
  core/commands/execute_2_3.rs:860  bot::registry::bot_of_thread
  core/commands/execute_4_5.rs:14  bot::asks::expired
  core/commands/execute_4_5.rs:29  bot::escalation::remove
  core/commands/execute_4_5.rs:48  bot::escalation::transaction
  core/commands/execute_4_5.rs:50  bot::escalation::load
  core/commands/execute_4_5.rs:56  field escalation::Pending.sender
  core/commands/execute_4_5.rs:82  bot::escalation::valid_now
  core/commands/execute_4_5.rs:94  field escalation::Pending.sender
  core/commands/execute_4_5.rs:96  field escalation::Pending.text
  core/commands/execute_4_5.rs:99  field escalation::Pending.mode
  core/commands/execute_4_5.rs:100  field escalation::Pending.digest
  core/commands/execute_4_5.rs:107  bot::escalation::grant; field escalation::Pending.digest
  core/commands/execute_4_5.rs:108  field escalation::Pending.recipient
  core/commands/execute_4_5.rs:120  bot::escalation::valid_now
  core/commands/execute_4_5.rs:131  bot::escalation::remove
  core/commands/execute_4_5.rs:161  bot::escalation::is_request
  core/commands/execute_4_5.rs:423  bot::model_policy::explicit_pick
  core/commands/execute_4_5.rs:430  bot::model_policy::command_refusal
  core/commands/execute_4_5.rs:437  bot::registry::bot_of_thread
  core/commands/execute_4_5.rs:446  bot::registry::primary_bot_of_thread
  core/commands/execute_4_5.rs:464  bot::commands::backups_refused
  core/commands/execute_4_5.rs:482  bot::commands::apply_bot_model_selection
  core/commands/execute_4_5.rs:491  bot::commands::check_bot_runtime_mode
  core/commands/execute_4_5.rs:511  bot::registry::update_bot
  core/commands/execute_4_5.rs:512  bot::commands::thread_runtime_mode
  core/commands/execute_4_5.rs:524  bot::registry::update_bot_selecting
  core/commands/execute_4_5.rs:553  bot::models::sanitize_selection_options
  core/commands/execute_4_5.rs:572  bot::models::sanitize_selection_options
  core/commands/execute_4_5.rs:614  bot::registry::primary_bot_of_thread
  core/commands/execute_4_5.rs:617  bot::registry::update_bot_selecting
  core/commands/execute_6_7.rs:25  bot::commands::check_bot_runtime_mode
  core/commands/execute_6_7.rs:64  bot::model_policy::explicit_pick
  core/commands/execute_6_7.rs:65  bot::model_policy::command_refusal
  core/commands/execute_6_7.rs:70  bot::registry::create_member_bot_with_runtime_mode
  core/commands/execute_6_7.rs:84  bot::registry::update_bot
  core/commands/execute_6_7.rs:91  bot::models::request
  core/commands/execute_6_7.rs:201  bot::commands::update_bot_with_memory_isolation
  core/commands/execute_6_7.rs:204  bot::commands::BotChange
  core/commands/execute_6_7.rs:219  bot::commands::archive_bot
  core/commands/execute_6_7.rs:222  bot::commands::restore_bot
  core/commands/execute_6_7.rs:226  bot::chat_tabs::bot_chat_tab
  core/commands/execute_6_7.rs:230  bot::commands::delete_bot
  core/commands/execute_6_7.rs:233  bot::proposals::list
  core/commands/execute_6_7.rs:240  bot::proposals::resolve
  core/commands/execute_6_7.rs:243  bot::commands::list_bot_notes
  core/commands/execute_6_7.rs:253  bot::watchdog::serves_rows
  core/commands/execute_6_7.rs:254  bot::watchdog::work_rows
  core/commands/execute_6_7.rs:270  bot::watchdog::serves_rows
  core/commands/execute_6_7.rs:276  bot::watchdog::stall_can_stop
  core/commands/execute_6_7.rs:303  bot::watchdog::stall_wait
  core/commands/execute_6_7.rs:320  bot::commands::write_bot_notes
  core/commands/execute_8_9_14.rs:60  bot::commands::mark_read
  core/commands/send.rs:293  bot::registry::bot_of_thread
  core/commands/thread_change.rs:317  bot::registry::bot_of_thread
  core/fork/coordinator.rs:25  bot::routing::rank
  core/fork/coordinator.rs:26  bot::routing::rank
  core/fork/coordinator.rs:437  bot::capabilities::effective_thread_capabilities
  core/fork/coordinator.rs:440  bot::capabilities::effective_thread_capabilities
  core/host_background.rs:717  bot::attention::serve_snapshot
  core/host_background.rs:719  bot::attention::serve
  core/host_bot.rs:14  bot::BotState
  core/host_bot.rs:37  bot::BotState::with_model_policy; method with_model_policy
  core/host_bot.rs:54  bot::BotState
  core/host_lifecycle.rs:49  bot::registry::load_bots
  core/host_lifecycle.rs:50  bot::start
  core/host_lifecycle.rs:73  bot::capabilities::install_vault_policy
  core/host_lifecycle.rs:502  bot::shutdown
  core/host_open.rs:65  bot::model_policy::enabled_from_env
  core/host_options.rs:146  bot::guards::GuardOptions
  core/host_options.rs:363  bot::proposals::enabled
  core/host_options.rs:390  bot::watchdog::enabled
  core/host_options.rs:391  bot::tools::SWITCH_ENV
  core/host_options.rs:409  bot::guards::GuardOptions::default
  core/host_publish.rs:344  bot::attention::begin_timer_wake
  core/host_publish.rs:351  bot::attention::commit_timer_wake
  core/host_publish.rs:357  bot::attention::clear_acked_expired_snooze
  core/host_publish.rs:364  bot::attention::rollback_timer_wake
  core/host_publish.rs:370  bot::attention::rollback_timer_wake
  core/host_publish.rs:380  bot::attention::flush
  core/host_publish.rs:474  bot::decisions::human_required
  core/host_publish.rs:487  bot::routing::parent_finished
  core/host_publish.rs:507  bot::attention::noted
  core/host_publish.rs:508  bot::alerts::noted
  core/host_publish.rs:509  bot::guards::observed
  core/host_services.rs:349  field bot::BotState.inbox_gen
  core/host_threads.rs:232  bot::attention::serve
  core/host_threads.rs:239  bot::attention::serve
  core/host_threads.rs:301  bot::attention::forget
  core/inbox_feed.rs:347  bot::decisions::InboxError
  core/inbox_feed.rs:366  bot::decisions::inbox
  core/inbox_feed.rs:367  field InboxRead.items; field InboxRead.unreadable
  core/inbox_feed.rs:412  bot::decisions::watch
  core/instructions.rs:523  bot::models::is_effort_option_id
  core/mcp_oauth_scope.rs:28  bot::capabilities::effective_thread_capabilities
  core/mcp_ops.rs:145  bot::capabilities::effective_thread_capabilities
  core/mcp_ops.rs:164  bot::capabilities::personal_memory_access
  core/mcp_ops.rs:176  bot::capabilities::effective_thread_capabilities
  core/mcp_ops.rs:645  bot::output_allowed
  core/mcp_ops.rs:658  bot::pool_brain::output_permit
  core/mcp_ops.rs:661  field BrainPermit.until
  core/mcp_ops.rs:662  field BrainPermit.until_wall_ms
  core/mcp_ops.rs:842  bot::capabilities::effective_thread_capabilities
  core/mcp_ops.rs:930  bot::capabilities::effective_thread_capabilities
  core/mcp_ops.rs:1403  bot::mcp::notes_read
  core/mcp_ops.rs:1415  bot::waits::wait_until
  core/mcp_ops.rs:1422  bot::waits::list_waits
  core/mcp_ops.rs:1433  bot::waits::cancel_wait
  core/mcp_ops.rs:1450  bot::registry::bot_of_thread
  core/mcp_ops.rs:1459  bot::proposals::list_for_bot
  core/mcp_ops.rs:1481  bot::proposals::propose
  core/mcp_ops.rs:1496  bot::mcp::notes_change
  core/mcp_ops.rs:1671  bot::decisions::DecisionListArgs
  core/mcp_ops.rs:1673  bot::decisions::list
  core/mcp_ops.rs:1679  bot::decisions::DecisionReadArgs
  core/mcp_ops.rs:1681  bot::decisions::read
  core/mcp_ops.rs:1713  bot::decisions::answer
  core/mcp_ops.rs:1725  bot::decisions::escalate
  core/mcp_ops/access.rs:86  bot::output_allowed
  core/mcp_ops/access.rs:227  bot::capabilities::effective_thread_capabilities
  core/mcp_ops/attachments_requests.rs:197  bot::asks::expiry
  core/mcp_ops/attachments_requests.rs:245  bot::asks::question_item
  core/mcp_ops/attachments_requests.rs:302  bot::guards::child_reports_answered_by_thread
  core/mcp_ops/attachments_requests.rs:305  bot::routing::opened
  core/mcp_ops/child_wait.rs:528  bot::registry::bot_of_thread
  core/mcp_ops/decisions_tasks.rs:92  bot::asks::expiry
  core/mcp_ops/decisions_tasks.rs:111  bot::decisions::items_of
  core/mcp_ops/decisions_tasks.rs:208  bot::routing::opened
  core/mcp_ops/handoffs.rs:13  bot::capabilities::effective_thread_capabilities
  core/mcp_ops/organize.rs:99  bot::routing::exceeds
  core/mcp_ops/organize.rs:165  bot::routing::exceeds
  core/mcp_ops/organize.rs:334  bot::registry::bot_of_thread
  core/mcp_ops/organize.rs:358  bot::routing::exceeds
  core/mcp_ops/organize.rs:378  bot::routing::exceeds
  core/mcp_ops/organize.rs:486  bot::routing::exceeds
  core/mcp_ops/organize.rs:506  bot::routing::exceeds
  core/mcp_ops/providers_worktrees.rs:496  bot::pool_brain::call_deadline_refusal
  core/mcp_ops/providers_worktrees.rs:585  bot::pool_brain::call_deadline_refusal
  core/mcp_ops/schedules.rs:284  bot::guards::schedule_created
  core/mcp_ops/screen_run.rs:64  bot::pool_brain::output_permit
  core/mcp_ops/screen_run.rs:65  field BrainPermit.until; field BrainPermit.until_wall_ms
  core/mcp_ops/screen_run.rs:194  bot::capabilities::install_vault_policy
  core/mcp_ops/thread_actions.rs:15  bot::output_still_valid
  core/mcp_ops/thread_actions.rs:23  bot::guards::may_send
  core/mcp_ops/thread_actions.rs:61  bot::guards::sent
  core/mcp_ops/thread_read_wait.rs:14  bot::capabilities::effective_thread_capabilities
  core/mcp_ops/thread_read_wait.rs:174  bot::capabilities::effective_thread_capabilities
  core/mcp_ops/thread_read_wait.rs:364  bot::routing::exceeds
  core/mcp_ops/thread_search.rs:16  bot::capabilities::effective_thread_capabilities
  core/mcp_ops/thread_send.rs:43  bot::capabilities::effective_thread_capabilities
  core/mcp_ops/thread_send.rs:174  bot::capabilities::effective_thread_capabilities
  core/mcp_ops/thread_send.rs:176  bot::capabilities::effective_thread_capabilities
  core/mcp_ops/thread_send.rs:179  bot::capabilities::evaluate_message_escalation
  core/mcp_ops/thread_send.rs:192  bot::capabilities::EscalationVerdict::Allow
  core/mcp_ops/thread_send.rs:193  bot::capabilities::EscalationVerdict::HardBlock
  core/mcp_ops/thread_send.rs:195  bot::routing::exceeds
  core/mcp_ops/thread_send.rs:203  bot::capabilities::EscalationVerdict::NeedsHumanApproval
  core/mcp_ops/thread_send.rs:226  bot::escalation::transaction
  core/mcp_ops/thread_send.rs:232  bot::capabilities::effective_thread_capabilities
  core/mcp_ops/thread_send.rs:241  bot::escalation::open
  core/mcp_ops/thread_send.rs:247  field EscalationRequest.escalated_axes
  core/mcp_ops/thread_send.rs:248  field EscalationRequest.approval_digest
  core/mcp_ops/thread_send.rs:266  bot::routing::exceeds
  core/mcp_ops/thread_send.rs:300  bot::routing::exceeds
  core/mcp_ops/thread_send.rs:317  bot::registry::bot_of_thread
  core/mcp_ops/thread_send.rs:439  bot::routing::exceeds
  core/mcp_ops/thread_start.rs:37  bot::registry::bot_of_thread
  core/mcp_ops/thread_start.rs:165  bot::capabilities::stored_spawn_ceiling
  core/mcp_ops/thread_start.rs:238  bot::work_ledger::admit_replayed_child
  core/mcp_ops/thread_start.rs:256  method failed
  core/mcp_ops/thread_start.rs:279  method failed
  core/mcp_ops/thread_start.rs:299  method failed
  core/mcp_ops/thread_start.rs:325  method sending
  core/mcp_ops/thread_start.rs:331  method failed
  core/mcp_ops/thread_start.rs:342  method failed
  core/mcp_ops/thread_start.rs:365  method failed
  core/mcp_ops/thread_start.rs:372  method failed
  core/mcp_ops/thread_start.rs:378  method started
  core/mcp_ops/thread_start.rs:446  bot::routing::exceeds
  core/mcp_ops/thread_start.rs:470  bot::work_ledger::admit_child_start
  core/mcp_ops/thread_start.rs:553  method bind
  core/mcp_ops/thread_start.rs:564  method failed
  core/mcp_ops/thread_start.rs:623  bot::registry::bot_of_thread
  core/mcp_ops/thread_start.rs:627  method failed
  core/mcp_ops/thread_start.rs:636  method sending
  core/mcp_ops/thread_start.rs:653  method failed
  core/mcp_ops/thread_start.rs:677  method failed
  core/mcp_ops/thread_start.rs:684  method failed
  core/mcp_ops/thread_start.rs:690  method started
  core/mcp_ops/workspace_files.rs:296  bot::pool_brain::deadline_refusal
  core/mcp_terminal.rs:226  bot::pool_brain::deadline_refusal
  core/mcp_terminal.rs:227  bot::pool_brain::deadline_refusal
  core/mcp_terminal.rs:527  bot::pool_brain::call_deadline_refusal
  core/mcp_terminal.rs:585  bot::pool_brain::call_deadline_refusal
  core/queue_policy.rs:26  bot::from_person
  core/restart_recovery_helpers.rs:65  bot::asks::answers_text
  cua/desk/approval.rs:24  bot::registry::bot_of_thread
  mcp/control_extended.rs:134  bot::registry::face_for
  mcp/control_extended.rs:171  bot::capabilities::effective_thread_capabilities
  mcp/control_extended/bots.rs:156  bot::registry::initial_main_bot_selection
  mcp/control_extended/bots.rs:200  bot::registry::update_bot
  mcp/control_extended/bots.rs:290  bot::routing::exceeds
  mcp/control_extended/bots.rs:364  bot::registry::face_for
  mcp/control_extended/channel_status.rs:23  field bot::BotState.alerts_seq
  mcp/control_extended/skills_secrets.rs:14  bot::capabilities::effective_thread_capabilities
  mcp/remote_dispatch.rs:334  bot::pool_brain::dispatch_fence
  mcp/remote_dispatch/decisions.rs:69  bot::decisions::parse_id
  mcp/remote_dispatch/decisions.rs:293  bot::decisions::Launched
  mcp/remote_dispatch/decisions.rs:316  bot::decisions::Launched
  mcp/remote_dispatch/decisions.rs:341  bot::decisions::launched_items
  mcp/remote_dispatch/decisions.rs:353  field InboxRead.items
  mcp/remote_dispatch/decisions.rs:355  field InboxRead.unreadable
  mcp/remote_dispatch/decisions.rs:374  bot::decisions::find_launched
  mcp/remote_dispatch/decisions.rs:376  bot::decisions::wire_item
  mcp/remote_dispatch/decisions.rs:396  bot::decisions::find_launched
  mcp/remote_dispatch/decisions.rs:402  field bot::decisions::Launched.launcher_title
  mcp/remote_dispatch/decisions.rs:407  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/decisions.rs:410  bot::decisions::answer_item
  mcp/remote_dispatch/deliver_report.rs:143  bot::work_ledger::remote_reported
  mcp/remote_dispatch/deliver_report.rs:245  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/peer_auth.rs:71  bot::routing::exceeds
  mcp/remote_dispatch/peer_auth.rs:72  bot::routing::exceeds
  mcp/remote_dispatch/peer_auth.rs:485  bot::routing::exceeds
  mcp/remote_dispatch/peer_auth.rs:498  bot::routing::exceeds
  mcp/remote_dispatch/peer_auth.rs:527  bot::routing::exceeds
  mcp/remote_dispatch/peer_dispatch.rs:901  bot::pool_sync::receive
  mcp/remote_dispatch/peer_dispatch.rs:909  method wire
  mcp/remote_dispatch/peer_entry.rs:163  bot::escalation::is_request
  mcp/remote_dispatch/peer_entry.rs:478  bot::pool_brain::PeerFenceRefusal
  mcp/remote_dispatch/peer_entry.rs:479  bot::pool_brain::verify_peer_fence
  mcp/remote_dispatch/peer_launch.rs:78  bot::routing::exceeds
  mcp/remote_dispatch/peer_launch.rs:599  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/peer_send.rs:364  bot::registry::bot_of_thread
  mcp/remote_dispatch/peer_send.rs:506  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/peer_thread_ops.rs:164  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/peer_thread_ops.rs:415  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/peer_ui.rs:133  bot::routing::exceeds
  mcp/remote_dispatch/pool_replica.rs:5  bot::pool_sync::PushError
  mcp/remote_dispatch/remote_launch.rs:28  bot::work_ledger::RemoteLaneHold
  mcp/remote_dispatch/remote_launch.rs:202  method sending
  mcp/remote_dispatch/remote_launch.rs:343  method failed
  mcp/remote_dispatch/remote_launch.rs:389  method started
  mcp/remote_dispatch/remote_launch.rs:442  bot::tools::narrowed_reason
  mcp/remote_dispatch/remote_phone.rs:61  bot::pool_brain::dispatch_fence
  mcp/remote_dispatch/remote_queue.rs:236  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/remote_surface.rs:41  bot::capabilities::effective_thread_capabilities
  mcp/remote_dispatch/remote_surface.rs:74  bot::guards::schedule_created
  mcp/remote_dispatch/remote_surface.rs:124  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/task_create.rs:87  bot::routing::exceeds
  mcp/remote_dispatch/task_create.rs:223  bot::work_ledger::admit_remote_start
  mcp/remote_dispatch/thread_launch.rs:42  bot::routing::exceeds
  mcp/remote_dispatch/thread_launch.rs:66  bot::routing::exceeds
  mcp/remote_dispatch/ui_start.rs:455  bot::models::best_provider_selection
  mcp/remote_dispatch/ui_start.rs:507  bot::capabilities::effective_thread_capabilities
  push/doorbell.rs:21  bot::output_allowed
  push/doorbell.rs:32  field bot::BotState.inbox_gen
  scheduled_tasks/quiet.rs:57  bot::attention::stored_marks
  scheduled_tasks/quiet.rs:63  bot::attention::mark_read
  scheduled_tasks/quiet.rs:79  bot::attention::is_news
  scheduled_tasks/runner.rs:641  bot::registry::bot_of_thread
  scheduled_tasks/runner/dispatch.rs:230  bot::registry::bot_of_thread
  scheduled_tasks/runner/dispatch.rs:555  bot::models::best_provider_selection
```

## A3. Every line outside the MCP cluster that names an item inside it

Used in ADR §5.3. After S1 only the two `mcp/remote_dispatch/remote_surface.rs` lines remain.

```sh
python3 docs/design/adr-host-core-upward-probe.py backrefs mcp/artifacts mcp/control_extended mcp/device_dispatch mcp/docs mcp/environment mcp/extra_dispatch mcp/host_status mcp/part5_ops mcp/schedule mcp/ssh_connect core/mcp_ops
```

```text
back-references into mcp/artifacts mcp/control_extended mcp/device_dispatch mcp/docs mcp/environment mcp/extra_dispatch mcp/host_status mcp/part5_ops mcp/schedule mcp/ssh_connect core/mcp_ops: 52 lines in 29 files; 13 lines reach the item only through a re-export; 0 lines are in --above (privacy errors: 168 + 76 members pass; derived errors ignored: 0)
  bot/escalation.rs:197  method supplied_card_in_plan_mode
  bot/escalation.rs:241  method supplied_card_in_plan_mode
  control/gate.rs:623  method card_in_plan_mode
  control/gate.rs:753  method is_thread_in_plan_mode
  core/actor/accept.rs:90  method supplied_card_in_plan_mode
  core/actor/accept.rs:454  method is_thread_in_plan_mode
  core/actor/accept.rs:455  method is_thread_in_plan_mode
  core/actor/accept.rs:479  method is_owned_child_or_launch
  core/actor/begin_run.rs:224  method is_thread_in_plan_mode
  core/actor/started.rs:398  method is_thread_in_plan_mode
  core/commands.rs:2065  method supplied_card_in_plan_mode
  core/commands/execute_0_1.rs:520  method is_thread_in_plan_mode
  core/commands/execute_4_5.rs:393  method is_thread_in_plan_mode
  core/commands/execute_8_9_14.rs:138  mcp::part5_ops::box_person_worktree_handoff
  core/commands/refresh.rs:72  method is_thread_in_plan_mode
  core/commands/refresh.rs:89  method is_thread_in_plan_mode
  core/commands/refresh.rs:111  method is_thread_in_plan_mode
  core/commands/routing.rs:80  mcp::artifacts::ui_command
  core/host_lifecycle.rs:74  method install_screen_surface_policy
  core/mcp_terminal.rs:343  method card_in_plan_mode
  core/pr_watch/register.rs:103  method fence
  core/pr_watch/register.rs:494  method fence
  cua/desk/approval.rs:110  method is_thread_in_plan_mode
  grants.rs:383  method park_caller
  grants.rs:474  method is_thread_in_plan_mode
  mcp/remote_dispatch/completion.rs:815  method fence
  mcp/remote_dispatch/origin_report.rs:363  method whole_log
  mcp/remote_dispatch/peer_launch.rs:763  method input_with_key
  mcp/remote_dispatch/peer_send.rs:93  method apply_outside_client_organize
  mcp/remote_dispatch/peer_send.rs:107  method drop_resends_on_archive
  mcp/remote_dispatch/peer_send.rs:173  method apply_thread_resend
  mcp/remote_dispatch/peer_send.rs:532  method add_baseline
  mcp/remote_dispatch/peer_send.rs:547  core::mcp_ops::thread_send_refusal
  mcp/remote_dispatch/peer_thread_ops.rs:109  method reply_wait_on
  mcp/remote_dispatch/peer_thread_ops.rs:121  method run_wait_on
  mcp/remote_dispatch/remote_control.rs:21  method is_thread_in_plan_mode
  mcp/remote_dispatch/remote_control.rs:183  method watch_remote_for_external_mailbox
  mcp/remote_dispatch/remote_control.rs:261  method park_caller
  mcp/remote_dispatch/remote_diagnostics.rs:85  method host_diagnostics_options
  mcp/remote_dispatch/remote_diagnostics.rs:97  method host_diagnostics_value
  mcp/remote_dispatch/remote_launch.rs:133  method is_thread_in_plan_mode
  mcp/remote_dispatch/remote_list.rs:116  method thread_list_peer_authorized
  mcp/remote_dispatch/remote_list.rs:355  method readable_local_thread
  mcp/remote_dispatch/remote_surface.rs:123  method peer_schedule_read
  mcp/remote_dispatch/remote_surface.rs:126  method peer_schedule_write
  mcp/remote_dispatch/remote_surface.rs:151  mcp::part5_ops::handle_host
  mcp/remote_dispatch/remote_surface.rs:169  mcp::extra_dispatch::handle_host
  mcp/remote_dispatch/task_create.rs:128  method is_thread_in_plan_mode
  mcp/remote_dispatch/thread_launch.rs:79  method is_thread_in_plan_mode
  mcp/remote_dispatch/thread_launch.rs:333  method is_thread_in_plan_mode
  mcp/remote_dispatch/thread_launch.rs:629  method input_with_key
  scheduled_tasks/gate.rs:458  method is_thread_in_plan_mode
  re-export core/commands/execute_11_13.rs:22  mcp::schedule::MIN_INTERVAL_MS [through a re-export]; mcp::schedule::validate_time_of_day [through a re-export]
  re-export core/commands/execute_11_13.rs:61  MAX_ID_UTF16 [through a re-export]; validate_nonblank_bounded [through a re-export]; validate_prompt [through a re-export]; validate_title [through a re-export]
  re-export mcp/agent_attachments.rs:160  core::mcp_ops::outside_client_for_caller [through a re-export]
  re-export mcp/artifact_transfer_caller.rs:8  core::mcp_ops::outside_client_for_caller [through a re-export]
  re-export mcp/remote_dispatch.rs:330  outside_client_for_caller [through a re-export]
  re-export mcp/remote_dispatch/completion.rs:835  core::mcp_ops::outside_client_for_caller [through a re-export]
  re-export mcp/remote_dispatch/remote_control.rs:20  core::mcp_ops::outside_client_for_caller [through a re-export]
  re-export mcp/remote_dispatch/remote_control.rs:97  core::mcp_ops::outside_client_for_caller [through a re-export]
  re-export mcp/remote_dispatch/remote_control.rs:376  core::mcp_ops::outside_client_for_caller [through a re-export]
  re-export mcp/remote_dispatch/remote_queue.rs:212  mcp::extra_dispatch::queue_effect [through a re-export]
  re-export mcp/remote_dispatch/remote_queue.rs:240  mcp::extra_dispatch::queue_effect [through a re-export]
  re-export mcp/remote_dispatch/task_create.rs:211  core::mcp_ops::task_with_role_prefix [through a re-export]
  re-export mcp/remote_dispatch/thread_launch.rs:29  core::mcp_ops::outside_client_for_caller [through a re-export]
```

## A4. Every line outside the bot move set that names an item inside it

Used in ADR §6.3, where every line maps to a hook method, a move down or the kernel. Lines inside the MCP cluster are listed apart (`above`), because that cluster sits above the bot crate and may call it directly. After S3 this prints 0 lines.

```sh
python3 docs/design/adr-host-core-upward-probe.py backrefs bot/alerts bot/attention bot/brief bot/chat_tabs bot/commands bot/decisions bot/expiry bot/guards bot/mcp bot/notes bot/pool bot/pool_brain bot/pool_sync bot/pool_view bot/proposals bot/receipt_lang bot/tools bot/waits bot/waits_ssrf bot/watchdog bot/work_ledger bot/async_promise bot/mod.rs --above mcp/artifacts mcp/control_extended mcp/device_dispatch mcp/docs mcp/environment mcp/extra_dispatch mcp/host_status mcp/part5_ops mcp/schedule mcp/ssh_connect core/mcp_ops
```

```text
back-references into bot/alerts bot/attention bot/brief bot/chat_tabs bot/commands bot/decisions bot/expiry bot/guards bot/mcp bot/notes bot/pool bot/pool_brain bot/pool_sync bot/pool_view bot/proposals bot/receipt_lang bot/tools bot/waits bot/waits_ssrf bot/watchdog bot/work_ledger bot/async_promise bot/mod.rs: 157 lines in 45 files; 5 lines reach the item only through a re-export; 49 lines are in --above (privacy errors: 418 + 102 members pass; derived errors ignored: 2)
  bot/asks.rs:137  bot::decisions::item_id
  bot/registry.rs:760  bot::pool::remember_role_from_env
  bot/registry.rs:861  bot::pool::blocks_local_main
  bot/routing.rs:139  bot::decisions::human_required
  bot/routing.rs:142  bot::decisions::item_id
  bot/routing.rs:148  bot::decisions::human_required
  bot/routing.rs:167  bot::decisions::item_id
  bot/routing.rs:241  bot::decisions::parse_id
  bot/routing.rs:308  bot::decisions::parse_id
  bot/routing.rs:388  bot::decisions::item_id
  bot/routing.rs:444  bot::decisions::item_id
  core/actor.rs:2188  bot::engine_steers
  core/actor.rs:2387  bot::from_person
  core/actor/accept.rs:375  bot::guards::nudge_is_stale
  core/actor/accept.rs:507  bot::input_mode
  core/actor/accept.rs:778  bot::waits::wake_fence_valid
  core/actor/accept.rs:811  bot::guards::watch_child_report
  core/actor/accept.rs:834  bot::input_accepted
  core/actor/begin_run.rs:42  bot::tools::refusal
  core/actor/begin_run.rs:281  bot::apply_brief
  core/actor/begin_run.rs:290  bot::apply_restricted_brief
  core/actor/begin_run.rs:298  method withhold_notes_in
  core/actor/begin_run.rs:323  bot::frame_turn
  core/actor/begin_run.rs:332  bot::inputs_bound
  core/actor/begin_run.rs:452  method withhold_notes_in
  core/actor/begin_run.rs:584  method withhold_notes_in
  core/actor/begin_run.rs:685  bot::brief_taken
  core/actor/begin_run.rs:759  bot::inputs_dropped
  core/actor/begin_run.rs:798  bot::inputs_unbound
  core/actor/begin_run.rs:858  bot::inputs_dropped
  core/actor/begin_run_helpers.rs:8  bot::brief::HandoffContext
  core/actor/begin_run_helpers.rs:143  bot::brief::HandoffContext
  core/actor/begin_run_helpers.rs:189  bot::brief::HandoffContext
  core/actor/engine_events.rs:750  bot::inputs_unbound
  core/actor/finish.rs:580  bot::run_finished
  core/actor/finish.rs:594  bot::guards::check_promise
  core/actor/finish.rs:602  bot::guards::schedule_finished
  core/actor/handle.rs:172  bot::watchdog::stall_can_stop
  core/actor/handle.rs:383  bot::waits::claim_wake_fence
  core/actor/handle.rs:433  bot::waits::wake_fence_valid
  core/actor/handle.rs:445  bot::waits::wake_fence_valid
  core/actor/permit.rs:141  bot::tools::refusal
  core/actor/permit.rs:195  bot::rotation_due
  core/actor/started.rs:66  bot::brief_needed
  core/actor/started.rs:606  bot::output_allowed
  core/actor/started.rs:687  bot::inputs_dropped
  core/actor/steer.rs:86  bot::frame_steer
  core/actor/steer.rs:90  bot::inputs_bound
  core/actor/steer.rs:154  bot::inputs_unbound
  core/actor/steer.rs:179  bot::inputs_dropped
  core/actor/stop.rs:194  bot::guards::child_reports_answered_by_thread
  core/actor/stop.rs:266  bot::guards::child_reports_answered_by_thread
  core/actor/stop.rs:338  bot::guards::child_reports_stopped
  core/commands.rs:2179  bot::watchdog::serves_rows
  core/commands.rs:2182  bot::watchdog::serves_rows
  core/commands.rs:2353  bot::attention::serve
  core/commands.rs:2358  bot::attention::serve_snapshot
  core/commands.rs:2362  bot::attention::refresh_snapshots
  core/commands.rs:2706  bot::alerts::watch
  core/commands.rs:2715  bot::alerts::page_after
  core/commands.rs:2718  field bot::alerts::AttentionPage.gap
  core/commands.rs:2720  field bot::alerts::AttentionPage.events
  core/commands.rs:2744  bot::pool_view::for_clients
  core/commands.rs:2745  bot::pool_view::brain_for_clients
  core/commands/execute_11_13.rs:670  bot::pool_view::PrimarySetError; bot::pool_view::set_primary
  core/commands/execute_4_5.rs:464  bot::commands::backups_refused
  core/commands/execute_4_5.rs:482  bot::commands::apply_bot_model_selection
  core/commands/execute_4_5.rs:491  bot::commands::check_bot_runtime_mode
  core/commands/execute_4_5.rs:512  bot::commands::thread_runtime_mode
  core/commands/execute_6_7.rs:25  bot::commands::check_bot_runtime_mode
  core/commands/execute_6_7.rs:201  bot::commands::update_bot_with_memory_isolation
  core/commands/execute_6_7.rs:204  bot::commands::BotChange
  core/commands/execute_6_7.rs:219  bot::commands::archive_bot
  core/commands/execute_6_7.rs:222  bot::commands::restore_bot
  core/commands/execute_6_7.rs:226  bot::chat_tabs::bot_chat_tab
  core/commands/execute_6_7.rs:230  bot::commands::delete_bot
  core/commands/execute_6_7.rs:233  bot::proposals::list
  core/commands/execute_6_7.rs:240  bot::proposals::resolve
  core/commands/execute_6_7.rs:243  bot::commands::list_bot_notes
  core/commands/execute_6_7.rs:253  bot::watchdog::serves_rows
  core/commands/execute_6_7.rs:270  bot::watchdog::serves_rows
  core/commands/execute_6_7.rs:276  bot::watchdog::stall_can_stop
  core/commands/execute_6_7.rs:303  bot::watchdog::stall_wait
  core/commands/execute_6_7.rs:320  bot::commands::write_bot_notes
  core/commands/execute_8_9_14.rs:60  bot::commands::mark_read
  core/host_background.rs:717  bot::attention::serve_snapshot
  core/host_background.rs:719  bot::attention::serve
  core/host_bot.rs:14  bot::BotState
  core/host_bot.rs:37  bot::BotState::with_model_policy; method with_model_policy
  core/host_bot.rs:54  bot::BotState
  core/host_lifecycle.rs:50  bot::start
  core/host_lifecycle.rs:502  bot::shutdown
  core/host_options.rs:146  bot::guards::GuardOptions
  core/host_options.rs:363  bot::proposals::enabled
  core/host_options.rs:391  bot::tools::SWITCH_ENV
  core/host_options.rs:409  bot::guards::GuardOptions::default
  core/host_publish.rs:344  bot::attention::begin_timer_wake
  core/host_publish.rs:351  bot::attention::commit_timer_wake
  core/host_publish.rs:357  bot::attention::clear_acked_expired_snooze
  core/host_publish.rs:364  bot::attention::rollback_timer_wake
  core/host_publish.rs:370  bot::attention::rollback_timer_wake
  core/host_publish.rs:380  bot::attention::flush
  core/host_publish.rs:474  bot::decisions::human_required
  core/host_publish.rs:507  bot::attention::noted
  core/host_publish.rs:508  bot::alerts::noted
  core/host_publish.rs:509  bot::guards::observed
  core/host_services.rs:349  field bot::BotState.inbox_gen
  core/host_threads.rs:232  bot::attention::serve
  core/host_threads.rs:239  bot::attention::serve
  core/host_threads.rs:301  bot::attention::forget
  core/inbox_feed.rs:366  bot::decisions::inbox
  core/inbox_feed.rs:367  field InboxRead.items; field InboxRead.unreadable
  core/inbox_feed.rs:412  bot::decisions::watch
  core/mcp_terminal.rs:226  bot::pool_brain::deadline_refusal
  core/mcp_terminal.rs:227  bot::pool_brain::deadline_refusal
  core/mcp_terminal.rs:527  bot::pool_brain::call_deadline_refusal
  core/mcp_terminal.rs:585  bot::pool_brain::call_deadline_refusal
  core/queue_policy.rs:26  bot::from_person
  mcp/remote_dispatch.rs:334  bot::pool_brain::dispatch_fence
  mcp/remote_dispatch/decisions.rs:69  bot::decisions::parse_id
  mcp/remote_dispatch/decisions.rs:293  bot::decisions::Launched
  mcp/remote_dispatch/decisions.rs:316  bot::decisions::Launched
  mcp/remote_dispatch/decisions.rs:341  bot::decisions::launched_items
  mcp/remote_dispatch/decisions.rs:353  field InboxRead.items
  mcp/remote_dispatch/decisions.rs:355  field InboxRead.unreadable
  mcp/remote_dispatch/decisions.rs:374  bot::decisions::find_launched
  mcp/remote_dispatch/decisions.rs:376  bot::decisions::wire_item
  mcp/remote_dispatch/decisions.rs:396  bot::decisions::find_launched
  mcp/remote_dispatch/decisions.rs:402  field bot::decisions::Launched.launcher_title
  mcp/remote_dispatch/decisions.rs:407  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/decisions.rs:410  bot::decisions::answer_item
  mcp/remote_dispatch/deliver_report.rs:143  bot::work_ledger::remote_reported
  mcp/remote_dispatch/deliver_report.rs:245  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/peer_dispatch.rs:901  bot::pool_sync::receive
  mcp/remote_dispatch/peer_dispatch.rs:909  method wire
  mcp/remote_dispatch/peer_entry.rs:478  bot::pool_brain::PeerFenceRefusal
  mcp/remote_dispatch/peer_entry.rs:479  bot::pool_brain::verify_peer_fence
  mcp/remote_dispatch/peer_launch.rs:599  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/peer_send.rs:506  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/peer_thread_ops.rs:164  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/peer_thread_ops.rs:415  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/pool_replica.rs:5  bot::pool_sync::PushError
  mcp/remote_dispatch/remote_launch.rs:28  bot::work_ledger::RemoteLaneHold
  mcp/remote_dispatch/remote_launch.rs:202  method sending
  mcp/remote_dispatch/remote_launch.rs:343  method failed
  mcp/remote_dispatch/remote_launch.rs:389  method started
  mcp/remote_dispatch/remote_launch.rs:442  bot::tools::narrowed_reason
  mcp/remote_dispatch/remote_phone.rs:61  bot::pool_brain::dispatch_fence
  mcp/remote_dispatch/remote_queue.rs:236  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/remote_surface.rs:74  bot::guards::schedule_created
  mcp/remote_dispatch/remote_surface.rs:124  bot::pool_brain::call_deadline_refusal
  mcp/remote_dispatch/task_create.rs:223  bot::work_ledger::admit_remote_start
  push/doorbell.rs:21  bot::output_allowed
  push/doorbell.rs:32  field bot::BotState.inbox_gen
  scheduled_tasks/quiet.rs:57  bot::attention::stored_marks
  scheduled_tasks/quiet.rs:63  bot::attention::mark_read
  scheduled_tasks/quiet.rs:79  bot::attention::is_news
  re-export core/commands.rs:2185  bot::watchdog::work_rows [through a re-export]
  re-export core/commands.rs:2712  bot::alerts::AlertsError [through a re-export]
  re-export core/commands/execute_6_7.rs:254  bot::watchdog::work_rows [through a re-export]
  re-export core/host_options.rs:390  bot::watchdog::enabled [through a re-export]
  re-export core/inbox_feed.rs:347  bot::decisions::InboxError [through a re-export]
  above core/mcp_ops.rs:645  bot::output_allowed
  above core/mcp_ops.rs:658  bot::pool_brain::output_permit
  above core/mcp_ops.rs:661  field BrainPermit.until
  above core/mcp_ops.rs:662  field BrainPermit.until_wall_ms
  above core/mcp_ops.rs:1403  bot::mcp::notes_read
  above core/mcp_ops.rs:1415  bot::waits::wait_until
  above core/mcp_ops.rs:1422  bot::waits::list_waits
  above core/mcp_ops.rs:1433  bot::waits::cancel_wait
  above core/mcp_ops.rs:1459  bot::proposals::list_for_bot
  above core/mcp_ops.rs:1481  bot::proposals::propose
  above core/mcp_ops.rs:1496  bot::mcp::notes_change
  above core/mcp_ops.rs:1671  bot::decisions::DecisionListArgs [through a re-export]
  above core/mcp_ops.rs:1673  bot::decisions::list
  above core/mcp_ops.rs:1679  bot::decisions::DecisionReadArgs [through a re-export]
  above core/mcp_ops.rs:1681  bot::decisions::read
  above core/mcp_ops.rs:1713  bot::decisions::answer
  above core/mcp_ops.rs:1725  bot::decisions::escalate
  above core/mcp_ops/access.rs:86  bot::output_allowed
  above core/mcp_ops/attachments_requests.rs:302  bot::guards::child_reports_answered_by_thread
  above core/mcp_ops/decisions_tasks.rs:111  bot::decisions::items_of
  above core/mcp_ops/providers_worktrees.rs:496  bot::pool_brain::call_deadline_refusal
  above core/mcp_ops/providers_worktrees.rs:585  bot::pool_brain::call_deadline_refusal
  above core/mcp_ops/schedules.rs:284  bot::guards::schedule_created
  above core/mcp_ops/screen_run.rs:64  bot::pool_brain::output_permit
  above core/mcp_ops/screen_run.rs:65  field BrainPermit.until; field BrainPermit.until_wall_ms
  above core/mcp_ops/thread_actions.rs:15  bot::output_still_valid
  above core/mcp_ops/thread_actions.rs:23  bot::guards::may_send
  above core/mcp_ops/thread_actions.rs:61  bot::guards::sent
  above core/mcp_ops/thread_start.rs:238  bot::work_ledger::admit_replayed_child
  above core/mcp_ops/thread_start.rs:256  method failed
  above core/mcp_ops/thread_start.rs:279  method failed
  above core/mcp_ops/thread_start.rs:299  method failed
  above core/mcp_ops/thread_start.rs:325  method sending
  above core/mcp_ops/thread_start.rs:331  method failed
  above core/mcp_ops/thread_start.rs:342  method failed
  above core/mcp_ops/thread_start.rs:365  method failed
  above core/mcp_ops/thread_start.rs:372  method failed
  above core/mcp_ops/thread_start.rs:378  method started
  above core/mcp_ops/thread_start.rs:470  bot::work_ledger::admit_child_start
  above core/mcp_ops/thread_start.rs:553  method bind
  above core/mcp_ops/thread_start.rs:564  method failed
  above core/mcp_ops/thread_start.rs:627  method failed
  above core/mcp_ops/thread_start.rs:636  method sending
  above core/mcp_ops/thread_start.rs:653  method failed
  above core/mcp_ops/thread_start.rs:677  method failed
  above core/mcp_ops/thread_start.rs:684  method failed
  above core/mcp_ops/thread_start.rs:690  method started
  above core/mcp_ops/workspace_files.rs:296  bot::pool_brain::deadline_refusal
  above mcp/control_extended/channel_status.rs:23  field bot::BotState.alerts_seq
```

## A5. What the MCP cluster needs from the code that stays

Used in ADR §5.4. Each count is the number of lines that use the item. After the S2 prep commit this prints 0 in every section.

```sh
python3 docs/design/adr-host-core-upward-probe.py needs mcp/artifacts mcp/control_extended mcp/device_dispatch mcp/docs mcp/environment mcp/extra_dispatch mcp/host_status mcp/part5_ops mcp/schedule mcp/ssh_connect core/mcp_ops
```

```text
mcp/artifacts mcp/control_extended mcp/device_dispatch mcp/docs mcp/environment mcp/extra_dispatch mcp/host_status mcp/part5_ops mcp/schedule mcp/ssh_connect core/mcp_ops needs 144 crate-private items and modules at 204 lines
    13  control::redact_host_value
     6  bot::registry::bot_of_thread
     6  core::secret_ledger::close_secret_request_if_open
     5  scheduled_tasks::gate::fence_and_authorize_schedule_write
     4  control::redact_host_text
     4  mcp::workspace_path::valid_agent_relative_path [through a re-export]
     3  control::gate::fence_and_authorize_write
     3  core::secret_ledger::is_expired_at
     3  mcp::agent_attachments::DeliverError::Refused
     3  mcp::agent_attachments::DeliverError::Surface
     3  mcp::agent_attachments::admit_for_caller
     3  mcp::agent_attachments::deliver
     3  worktree::restore::card_is_busy
     2  bot::output_allowed
     2  bot::pool_brain::call_deadline_refusal
     2  bot::pool_brain::output_permit
     2  bot::routing::opened
     2  control::command_error_to_surface
     2  control::command_key
     2  control::gate::request_id_for_scope
     2  core::actor::resolve_owning_bot
     2  core::commands::CallerRun
     2  core::commands::handle [through a re-export]
     2  core::commands::handle_merge_back_for [through a re-export]
     2  core::commands::start_runtime_mode [through a re-export]
     2  core::wait_promotion::InflightWaitKind::StartWait
     2  mcp::agent_attachments::Delivery::Input
     2  mcp::agent_attachments::guard
     2  mcp::agent_attachments::upload_into
     2  mcp::remote_dispatch::check_peer_workspace_binding [through a re-export]
     2  mcp::remote_dispatch::project_remote [through a re-export]
     1  bot::capabilities::install_vault_policy
     1  bot::capabilities::personal_memory_access
     1  bot::capabilities::stored_spawn_ceiling
     1  bot::decisions::answer
     1  bot::decisions::escalate
     1  bot::decisions::list
     1  bot::decisions::read
     1  bot::escalation::open
     1  bot::escalation::transaction
     1  bot::guards::child_reports_answered_by_thread
     1  bot::guards::may_send
     1  bot::guards::schedule_created
     1  bot::guards::sent
     1  bot::mcp::notes_change
     1  bot::mcp::notes_read
     1  bot::output_still_valid
     1  bot::pool_brain::deadline_refusal
     1  bot::proposals::list_for_bot
     1  bot::proposals::propose
     1  bot::registry::initial_main_bot_selection
     1  bot::registry::update_bot
     1  bot::waits::cancel_wait
     1  bot::waits::list_waits
     1  bot::waits::wait_until
     1  bot::work_ledger::admit_child_start
     1  bot::work_ledger::admit_replayed_child
     1  control::decommission::mcp_decommission
     1  control::decommission::mcp_decommission_status
     1  control::machine::complete_drain
     1  control::machine::connect
     1  control::machine::cordon
     1  control::machine::drain
     1  control::machine::forget
     1  control::machine::hide
     1  control::machine::placement
     1  control::machine::status
     1  control::machine::trust
     1  control::machine::uncordon
     1  control::machine::unhide
     1  control::provider::check
     1  control::provider::set_default
     1  control::provider::set_enabled
     1  control::provider::update
     1  control::provider_diagnosis::addable_list
     1  control::provider_diagnosis::diagnose
     1  control::remote_settings::fetch_remote_providers
     1  control::remote_settings::resolve_target
     1  control::settings::read
     1  control::settings::update
     1  core::actor::OwningBotResolution::Found
     1  core::actor::OwningBotResolution::NotABot
     1  core::actor::OwningBotResolution::OrphanedBot
     1  core::actor::START_FAILED_SUMMARY
     1  core::actor::agent_send_mode
     1  core::actor::resolve_owning_bot_status
     1  core::commands::NewThread
     1  core::commands::ask [through a re-export]
     1  core::commands::bot_work_kind_for [through a re-export]
     1  core::commands::create_thread_with_workspace_and_capabilities [through a re-export]
     1  core::commands::is_bot_work_caller [through a re-export]
     1  core::commands::provider_names [through a re-export]
     1  core::commands::spawn_close_thread_terminals [through a re-export]
     1  core::commands::spawn_release_thread_devices [through a re-export]
     1  core::mcp_terminal::authorize_operate
     1  core::mcp_terminal::clear
     1  core::mcp_terminal::close
     1  core::mcp_terminal::list
     1  core::mcp_terminal::open
     1  core::mcp_terminal::read
     1  core::mcp_terminal::restart
     1  core::mcp_terminal::write
     1  core::pr_watch::NewLink
     1  core::pr_watch::Undo
     1  core::pr_watch::eligible
     1  core::pr_watch::register
     1  core::pr_watch::unregister
     1  core::pr_watch::watching
     1  core::restart_recovery_helpers::supersede_message_questions
     1  core::secret_ledger::remaining_until_expiry_ms
     1  core::wait_promotion::InflightWaitKind::Child
     1  core::wait_promotion::InflightWaitKind::Reply
     1  core::wait_promotion::InflightWaitKind::RunEnd
     1  core::wait_promotion::PromotionReason::QueuedFollowUp
     1  core::wait_promotion::PromotionSignal
     1  cua::desk::is_full_access_cua_run [through a re-export]
     1  mcp::agent_attachments::Delivery::InputWithCeiling
     1  mcp::agent_attachments::admit_refusal
     1  mcp::agent_attachments::hold_roots
     1  mcp::agent_attachments::thread_root_candidates
     1  mcp::code_run::current_active_code_cell [through a re-export]
     1  mcp::outbound::MCP_LIST_PAGE_MAX_BYTES [through a re-export]
     1  mcp::remote_dispatch::artifact_transfer::pull
     1  mcp::remote_dispatch::artifact_transfer::push
     1  mcp::remote_dispatch::decision_answer_remote [through a re-export]
     1  mcp::remote_dispatch::decision_machine [through a re-export]
     1  mcp::remote_dispatch::place_project [through a re-export]
     1  mcp::remote_dispatch::queue_remote [through a re-export]
     1  mcp::remote_dispatch::stop_cascade_here [through a re-export]
     1  mcp::remote_dispatch::surface_with_host [through a re-export]
     1  mcp::remote_dispatch::thread_unwatch [through a re-export]
     1  mcp::workspace_path::AgentPathError [through a re-export]
     1  mcp::workspace_path::AgentPathError::Io [through a re-export]
     1  mcp::workspace_path::PrivateData [through a re-export]
     1  mcp::workspace_path::PrivateData::new [through a re-export]
     1  observe_local_active_runs
     1  relay_telemetry_json
     1  scheduled_tasks::runner::ScheduleWakes [through a re-export]
     1  thread_actions::pin_change
     1  worktree::handoff_person::HandoffOptions
     1  worktree::handoff_person::check_interrupt
     1  worktree::handoff_person::finish
     1  worktree::wiring::WorkspaceChangeGuard
     1  worktree::wiring::record_workspace
mcp/artifacts mcp/control_extended mcp/device_dispatch mcp/docs mcp/environment mcp/extra_dispatch mcp/host_status mcp/part5_ops mcp/schedule mcp/ssh_connect core/mcp_ops needs 84 methods and fields at 321 lines
    30  method runtime_of
    23  method is_shutting_down
    17  method scheduled_tasks
    16  method external_mailboxes
    12  method failed
    10  method memory
    10  method projects
     9  field core::Inner.settings
     9  method with_fence
     8  method prune_waiters
     7  field core::Inner.mesh
     6  field core::Inner.forge
     6  field core::Inner.providers
     5  method append_decided
     5  method bot
     5  method fence_lock
     5  method register_inflight_wait
     5  method secret_now_ms
     5  method stream_done
     5  method supervisor
     4  field core::Inner.screen
     4  method assets
     4  method cell_recovery
     4  method client_tokens
     4  method record_pending_dispatched_input
     4  method record_wait_mode
     4  method reserve_child
     4  method track
     4  method with_reply_inbox
     3  field core::Inner.bot
     3  method add_waiter_with_detached
     3  method child_budget_message
     3  method code_cell_approval_for_request
     3  method completion_wake_covered
     3  method spawn_background_wait
     3  method uploads
     3  method wake_wait_completion
     3  method watch
     2  field core::Inner.mcp
     2  field core::Inner.opts
     2  method acquire
     2  method code_mode_probes
     2  method detach_wait_mode_child
     2  method engine_router
     2  method has_in_flight_secret_answer
     2  method has_resource_reading
     2  method keys
     2  method pen_links_expect
     2  method rebroadcast_code_run_progress
     2  method remote_mcp
     2  method sandbox_probe
     2  method sending
     2  method started
     1  field core::Inner.files
     1  field core::Inner.sched
     1  field core::Inner.skills
     1  method approval_values
     1  method await_start_gate
     1  method bind
     1  method bots_snapshot
     1  method cancel_task
     1  method cell_journals
     1  method checkpoints
     1  method detach_child_waiters
     1  method ephemeral_scripts
     1  method grant
     1  method html_renders
     1  method interrupt_thread_with_ceiling
     1  method latest_fleet_reading
     1  method organize_with_ceiling
     1  method probe_queued_start_plan
     1  method providers_ready
     1  method publish_artifact_update
     1  method refresh_pr_card
     1  method remote_dispatch
     1  method reply_inbox_clock
     1  method start_queued_input_after_probe
     1  method stop_idle_session_for_workspace
     1  method stop_thread
     1  method stream_text
     1  method subscribe_secret_events
     1  method tab_port
     1  method turn_code_task_count
     1  method wait_mode_children
mcp/artifacts mcp/control_extended mcp/device_dispatch mcp/docs mcp/environment mcp/extra_dispatch mcp/host_status mcp/part5_ops mcp/schedule mcp/ssh_connect core/mcp_ops reads 16 Inner fields at 268 sites (lexical)
    81  inner.store
    33  inner.mcp
    27  inner.opts
    20  inner.bot
    20  inner.screen
    17  inner.forge
    15  inner.secrets
    15  inner.providers
    14  inner.settings
    10  inner.mesh
     9  inner.files
     2  inner.child_registrations
     2  inner.usage_ledger
     1  inner.stall
     1  inner.sched
     1  inner.skills
```

## A6. What the bot move set needs from the code that stays

Used in ADR §6.6. After the S4 prep commit this prints 0 in every section.

```sh
python3 docs/design/adr-host-core-upward-probe.py needs bot/alerts bot/attention bot/brief bot/chat_tabs bot/commands bot/decisions bot/expiry bot/guards bot/mcp bot/notes bot/pool bot/pool_brain bot/pool_sync bot/pool_view bot/proposals bot/receipt_lang bot/tools bot/waits bot/waits_ssrf bot/watchdog bot/work_ledger bot/async_promise bot/mod.rs
```

```text
bot/alerts bot/attention bot/brief bot/chat_tabs bot/commands bot/decisions bot/expiry bot/guards bot/mcp bot/notes bot/pool bot/pool_brain bot/pool_sync bot/pool_view bot/proposals bot/receipt_lang bot/tools bot/waits bot/waits_ssrf bot/watchdog bot/work_ledger bot/async_promise bot/mod.rs needs 44 crate-private items and modules at 90 lines
    12  bot::registry::bot_of_thread
    12  core::commands::ask [through a re-export]
     8  update_bot_if
     7  bot_of_thread
     6  bot::routing::parent_thread_id
     3  is_safe_bot_id
     2  bot::model_policy::command_refusal
     2  bot::model_policy::explicit_pick
     2  bot::models::request
     2  bot::registry::is_bot_thread
     2  bot::routing::escalate
     2  core::commands::provider_names [through a re-export]
     2  core::commands::thread_started [through a re-export]
     1  bot::capabilities::local_owner_worker_history_allowed
     1  bot::escalation::sweep
     1  bot::models::sanitize_selection_options
     1  bot::registry::create_bot_with_id
     1  bot::registry::initial_main_bot_selection
     1  core::actor::resolve_owning_bot
     1  core::actor::usage_limit::active_usage_limit_request
     1  core::actor::usage_limit::parse_usage_limit_run_id
     1  core::actor::usage_limit::usage_limit_reset_unknown
     1  core::commands::NewThread
     1  core::commands::archive_thread [through a re-export]
     1  core::commands::change_maybe_serialized [through a re-export]
     1  core::commands::create_thread [through a re-export]
     1  core::commands::engine_config [through a re-export]
     1  core::commands::start_runtime_mode [through a re-export]
     1  core::handoff::redact_handoff_text
     1  create_bot_with_id
     1  delete_bot
     1  initial_main_bot_selection
     1  is_bot_thread
     1  mcp::remote_dispatch::RemoteDecisions [through a re-export]
     1  mcp::remote_dispatch::RemoteDecisions::default [through a re-export]
     1  mcp::remote_dispatch::decision_list_launched [through a re-export]
     1  mcp::remote_dispatch::decision_machine [through a re-export]
     1  mcp::remote_dispatch::decision_read_remote [through a re-export]
     1  mcp::remote_dispatch::pool_replica_push_rpc [through a re-export]
     1  reconcile
     1  scheduled_tasks::quiet::silent_scheduled_bot_answer
     1  start
     1  update_bot
     1  update_bot_selecting
bot/alerts bot/attention bot/brief bot/chat_tabs bot/commands bot/decisions bot/expiry bot/guards bot/mcp bot/notes bot/pool bot/pool_brain bot/pool_sync bot/pool_view bot/proposals bot/receipt_lang bot/tools bot/waits bot/waits_ssrf bot/watchdog bot/work_ledger bot/async_promise bot/mod.rs needs 21 methods and fields at 283 lines
   151  field core::Inner.bot
    29  method bot
    26  field core::Inner.store
    17  field core::Inner.secrets
    16  method track
     7  field core::Inner.mesh
     6  field core::Inner.providers
     6  method fence_lock
     5  method runtime_of
     4  field core::Inner.settings
     3  field core::Inner.cards_tx
     2  method bots_snapshot
     2  method is_streaming
     2  method note_read_refreshed
     2  method publish_refreshed
     1  field core::Inner.forge
     1  method cancel_task
     1  method send
     1  method settle
     1  method stop_for_capability_change
     1  method withdraw_live_memory
bot/alerts bot/attention bot/brief bot/chat_tabs bot/commands bot/decisions bot/expiry bot/guards bot/mcp bot/notes bot/pool bot/pool_brain bot/pool_sync bot/pool_view bot/proposals bot/receipt_lang bot/tools bot/waits bot/waits_ssrf bot/watchdog bot/work_ledger bot/async_promise bot/mod.rs reads 8 Inner fields at 214 sites (lexical)
   150  inner.bot
    26  inner.store
    17  inner.secrets
     7  inner.mesh
     6  inner.providers
     4  inner.settings
     3  inner.cards_tx
     1  inner.forge
```
