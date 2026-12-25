/** The frame types runThreadCommands answers before handing the rest to runStartCommands. */
export type ThreadCommandType =
  | "respond_worktree_cleanup_preview" | "workspace_search_entries" | "workspace_search_contents" | "list_worktrees"
  | "remove_worktree" | "clean_worktree_build_artifacts" | "get_thread_workspace_status" | "restore_thread_workspace" | "run_storage_cleanup"
  | "create_phone_invite" | "answer_phone_pairing" | "create_attachment_upload_url" | "list_computer_use_apps"
  | "list_desktop_apps" | "revoke_computer_use_app" | "device_settings" | "list_bots" | "fleet_routing" | "cloud_agent"
  | "computer_use_permissions" | "computer_use_install_driver" | "live_view_take_control" | "live_view_release_control" | "live_view_navigate" | "live_view_close_tab" | "live_view_remote_guard" | "cancel_phone_invite"
  | "remove_phones" | "browse_directory" | "create_directory" | "workspace_create_directory" | "open_machine" | "set_machine_interest" | "set_machine_enabled"
  | "retry_machine" | "terminal_open_tui" | "terminal_list" | "terminal_close" | "terminal_clear" | "terminal_restart"
  | "list_refs" | "search_threads" | "locate_thread" | "send_input" | "send_chat_approval" | "resolve_request" | "work_stall_stop"
  | "work_stall_wait" | "stop_thread" | "stop_held_turn" | "goal_control" | "persistence_control" | "stop_agents" | "resume_queue"
  | "hold_queue" | "list_queued" | "create_side_chat" | "pre_compact_fork"
  | "edit_queued" | "cancel_queued" | "promote_to_steer" | "reorder_queued" | "change_thread" | "delete_thread" | "delete_finished_threads"
  | "list_delete_receipts" | "restore_deleted_thread" | "purge_delete_receipt" | "create_project" | "update_project"
  | "delete_project" | "open_project_folder" | "regenerate_thread_title" | "rename_thread" | "archive_thread" | "clear_session" | "rewind_branch" | "switch_branch"
  | "settle_thread" | "unsettle_thread" | "snooze_thread" | "unsnooze_thread" | "set_auto_settle" | "pin_thread"
  | "unpin_thread" | "reorder_pinned_thread" | "set_thread_parent" | "set_thread_project";
