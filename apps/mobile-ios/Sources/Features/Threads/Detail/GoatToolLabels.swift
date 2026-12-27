import Foundation

/// Readable names of the GOAT tools an agent calls (`packages/shared/src/goatMcpToolPresentation.ts`), so a row says
/// "Read a GOAT thread" where the host sends "mcp__goat__goat_thread_read".
enum GoatToolLabels {
    /// The label of a GOAT tool, or nil for any other tool. A `goat_call` reads as the tool its path names. It is English, as
    /// the feed keeps it. `localized` translates it where it is drawn.
    static func label(toolName: String, input: Any?) -> String? {
        guard let tool = goatTool(toolName) else { return nil }
        if tool == "goat_call", let path = calledPath(input) {
            return names[path] ?? goatTool(path).flatMap { names[$0] } ?? words(path)
        }
        return names[tool] ?? words(tool)
    }

    /// The label of a path or a tool name inside a Code Mode cell, in the app's language.
    static func label(path: String) -> String {
        localized(names[path] ?? goatTool(path).flatMap { names[$0] } ?? words(path) ?? path)
    }

    /// A label of the table below in the app's language. Any other text stays as it is.
    static func localized(_ label: String, _ locale: Locale? = nil) -> String {
        known.contains(label) ? GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: label), locale: locale) : label
    }

    // MARK: Recognizing a GOAT tool

    private static let servers = ["goat-direct", "goat_direct", "goatdirect", "goat", "t3-code", "t3_code", "t3 code", "t3code"]
    private static let separators = ["__", " · ", "-", "_", ".", ":", "/", " "]

    /// The tool's own name without the provider's server prefix (`resolveGoatMcpToolName`).
    static func goatTool(_ raw: String) -> String? {
        var name = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        // Antigravity titles a call "Run mcp_goat_goat_thread_read".
        for verb in ["Run ", "Running ", "Ran "] where name.hasPrefix(verb + "mcp_") {
            name = String(name.dropFirst(verb.count)).trimmingCharacters(in: CharacterSet(charactersIn: "?"))
        }
        if !name.contains("."), names[name] != nil { return name }
        let lower = name.lowercased()
        guard lower.contains("goat") || lower.contains("t3") else { return nil }
        if lower.hasPrefix("mcp__") {
            let rest = name.dropFirst("mcp__".count)
            guard let split = rest.range(of: "__"), servers.contains(rest[..<split.lowerBound].lowercased()) else { return nil }
            return String(rest[split.upperBound...])
        }
        for prefix in ["", "mcp--", "mcp-", "mcp_"] {
            for server in servers where lower.hasPrefix(prefix + server) {
                let rest = name.dropFirst(prefix.count + server.count)
                for separator in separators where rest.hasPrefix(separator) {
                    let tool = String(rest.dropFirst(separator.count))
                    if names[tool] != nil { return tool }
                    // OpenCode 2 names its server after the thread, "goat-<thread>_<tool>".
                    if separator == "-", let known = names.keys.filter({ !$0.contains(".") && tool.hasSuffix("_" + $0) }).max(by: { $0.count < $1.count }) {
                        return known
                    }
                }
            }
        }
        // A GOAT tool this build does not know yet.
        let isPlain = name.allSatisfy { $0.isASCII && ($0.isLowercase || $0 == "_") }
        return name.hasPrefix("goat_") && isPlain ? name : nil
    }

    /// The path a `goat_call` names, however the agent spelled it (`agentSurface/callArguments.ts`).
    private static func calledPath(_ input: Any?) -> String? {
        if let input = input as? [String: Any] {
            for key in ["path", "name", "tool"] {
                if let path = (input[key] as? String)?.feedTrimmedNonEmpty { return path }
            }
            if let resource = input["resource"] as? String, let verb = input["verb"] as? String { return "\(resource).\(verb)" }
            return (input["summary"] as? String).flatMap(calledPath(inText:))
        }
        return (input as? String).flatMap(calledPath(inText:))
    }

    /// A summarized input is the start of its JSON.
    private static func calledPath(inText text: String) -> String? {
        guard let match = text.firstMatch(of: /"(?:path|name|tool)"\s*:\s*"([A-Za-z0-9_.]+)"/) else { return nil }
        return String(match.1)
    }

    /// "memory.source_read" reads "Memory source read".
    private static func words(_ name: String) -> String? {
        let bare = name.hasPrefix("goat_") ? String(name.dropFirst("goat_".count)) : name
        let text = bare.replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: ".", with: " ").trimmingCharacters(in: .whitespaces)
        return text.first.map { $0.uppercased() + text.dropFirst() }
    }

    // MARK: Names

    private static let names: [String: String] = {
        var result: [String: String] = [:]
        for line in table.split(separator: "\n") {
            let parts = line.split(separator: "|", maxSplits: 1)
            guard parts.count == 2 else { continue }
            for name in parts[1].split(separator: ",") { result[String(name)] = String(parts[0]) }
        }
        return result
    }()

    private static let known = Set(names.values)

    /// Label, then every tool name and `goat_call` path that carries it. Written from goatMcpToolPresentation.ts and
    /// agentSurface/registry.ts.
    private static let table = """
    Add a provider|goat_provider_add,provider.add
    Add an SSH device|connection.add_ssh,goat_connection_add_ssh,goat_ssh_host_add,ssh.host_add
    Answer a GOAT task question|channel.task_answer,channel_task_answer,goat_channel_task_answer
    Answer pending questions|goat_pending_request_respond,pending_request.respond,t3_pending_request_respond
    Apply a fleet goal|goal.apply,goat_goal_apply
    Ask a person to finish a step|goat_preview_request_handoff,preview.request_handoff
    Ask for a secret|goat_handoff_create,handoff.create,request_secret
    Attach a disposable machine|goat_hub_machine_attach,hub.machine_attach
    Attach files to the reply|attachment.deliver,goat_attachment_deliver
    Browse folders over SSH|goat_ssh_browse,ssh.browse,t3_ssh_browse
    Call a GOAT capability|goat_call
    Cancel a delegated task|goat_task_cancel,task.cancel,task_cancel
    Cancel a provider sign-in|goat_provider_login_cancel,provider.login_cancel
    Cancel a queued run|goat_queue_cancel,queue.cancel,t3_queue_cancel
    Cancel an operation|goat_operation_cancel,operation.cancel
    Change a Child's routes|goat_hub_device_routes_update,hub.device_routes_update
    Change pull request state|goat_pull_request_action,pull_request.action
    Change this Child's connection|goat_hub_child_connection,hub.child_connection
    Check a GOAT thread's status|goat_thread_status,thread.status
    Check a checkpoint recovery|goat_thread_checkpoint_reconcile,thread.checkpoint_reconcile
    Check a provider sign-in|goat_provider_login_status,provider.login_status
    Check an SSH host's runtime|goat_ssh_host_status,ssh.host_status
    Check cloud access to repositories|cloud.preflight,goat_cloud_preflight
    Check linked pull requests|goat_pull_request_list,list_thread_pull_requests,pull_request.list
    Check provider sync progress|goat_provider_sync_read,goat_provider_sync_status,provider.sync_read,provider.sync_status
    Check pull request checks|goat_pull_request_checks,pull_request.checks
    Check where GOAT Bot lives|channel.bot_home_read,channel_bot_home,goat_channel_bot_home_read
    Choose an option in the preview browser|goat_preview_select,preview.select,preview_select
    Clean up GOAT storage|goat_storage_clean,storage.clean
    Clean up stale worktrees|goat_worktree_cleanup,worktree.cleanup
    Click in the preview browser|goat_preview_click,preview.click,preview_click
    Clone a repository|goat_project_clone,project.clone,t3_project_clone
    Close a device|device.close,device_close,goat_device_close
    Close a preview tab|goat_preview_close,preview.close,t3_preview_close
    Close a pull request|goat_pull_request_close,pull_request.close
    Collect from the scrolling preview page|goat_preview_scroll_collect,preview.scroll_collect
    Comment on a pull request|goat_pull_request_comment,pull_request.comment
    Continue a GOAT task on another machine|channel.task_move,channel_task_move,goat_channel_task_move
    Continue a thread on another machine|goat_ssh_thread_handoff,ssh.thread_handoff
    Copy a thread checkpoint|goat_thread_checkpoint_capture,thread.checkpoint_capture
    Cordon a host|goat_host_cordon,host.cordon
    Create GOAT threads|create_threads,goat_thread_create_many,thread.create_many
    Create a cloud machine|cloud_machine.create,goat_cloud_machine_create
    Delegate a child task|delegate_task,goat_task_create,task.create
    Delete a bound origin thread|goat_origin_bound_delete,origin.bound_delete
    Delete a fleet goal|goal.delete,goat_goal_delete
    Delete a project|goat_project_delete,project.delete,t3_project_delete
    Delete a scheduled task|delete_scheduled_task,goat_schedule_delete,schedule.delete
    Delete an inactive thread|goat_thread_delete,thread.delete
    Describe GOAT capabilities|goat_describe
    Detach a disposable machine|goat_hub_machine_detach,hub.machine_detach
    Diagnose a provider|goat_provider_diagnose,provider.diagnose
    Discard a pending attachment|attachment.discard,goat_attachment_discard,t3_attachment_discard
    Disconnect a provider session|goat_provider_session_detach,provider_session.detach
    Drag in the preview browser|goat_preview_drag,preview.drag,preview_drag
    Drain a host|goat_host_drain,host.drain
    Edit a pull request comment|goat_pull_request_comment_update,pull_request.comment_update
    Edit a queued message|goat_queue_edit,queue.edit,t3_queue_edit
    Evaluate script in the preview browser|goat_preview_evaluate,preview.evaluate,preview_evaluate
    Export GOAT ledger tasks|channel.task_export,channel_task_export,goat_channel_task_export
    Export review finding history|goat_review_findings_export,review_findings.export
    Fetch from the preview page|goat_preview_fetch,preview.fetch
    Fill a one-time code|goat_preview_fill_one_time_code,preview.fill_one_time_code
    Fill a saved card|goat_preview_fill_card,preview.fill_card
    Fill a saved login|goat_preview_fill_login,preview.fill_login
    Fill a saved password|goat_preview_fill_secret,preview.fill_secret
    Follow up on a GOAT task|channel.task_follow_up,channel_task_follow_up,goat_channel_task_follow_up
    Force stop a bound origin task|goat_origin_force_stop,origin.force_stop
    Forget a cloud run|cloud_agent.run_forget,goat_cloud_agent_run_forget,goat_cloud_run_forget
    Forget an SSH host|goat_ssh_host_forget,ssh.host_forget
    Fork this thread|goat_thread_fork,t3_thread_fork,thread.fork
    Get delegated task status|goat_task_read,task.read,task_status
    Get orchestration capabilities|goat_provider_list,orchestrator_capabilities,provider.list
    Get preview browser status|goat_preview_status,preview.status,preview_status
    Get thread worktree status|goat_worktree_status,t3_worktree_status,worktree.status
    Go back in the preview browser|goat_preview_back,preview.back,preview_back
    Go forward in the preview browser|goat_preview_forward,preview.forward,preview_forward
    Hand off thread to a git worktree|goat_worktree_handoff,t3_worktree_handoff,worktree.handoff
    Hover in the preview browser|goat_preview_hover,preview.hover,preview_hover
    Interrupt a GOAT thread|goat_thread_interrupt,t3_thread_interrupt,thread.interrupt
    Join a device to the hub|goat_hub_device_join,hub.device_join
    Keep a cloud session awake|cloud.keep_awake,goat_cloud_keep_awake
    Launch a cloud agent|cloud_agent.launch,goat_cloud_agent_launch,goat_cloud_launch
    Launch a project thread|goat_thread_launch,t3_thread_launch,thread.launch
    Let a cloud session sleep|cloud.sleep,goat_cloud_sleep
    Link a GOAT host|goat_host_link_create,host_link.create
    Link a cloud provider's login|goat_provider_link,provider.link
    Link a pull request|goat_pull_request_link,link_pull_request,pull_request.link
    Link pull requests|goat_pull_request_link_many,pull_request.link_many
    List ACP sessions|acp_session.list,goat_acp_session_list
    List GOAT bots|channel.bot_list,goat_channel_bot_list
    List GOAT ledger tasks|channel.task_list,channel_task_list,goat_channel_task_list
    List GOAT threads|goat_thread_list,t3_thread_list,thread.list
    List SSH hosts|goat_ssh_host_list,ssh.host_list,t3_ssh_host_list
    List a Child's routes|goat_hub_device_routes,hub.device_routes
    List addable providers|goat_provider_addable_list,provider.addable_list
    List browser tab claims|browser_claim.list,goat_browser_claim_list
    List cloud agent providers|cloud.capabilities,goat_cloud_capabilities
    List cloud credential holders|cloud_agent.holders,goat_cloud_agent_holders,goat_cloud_holders
    List cloud machines|cloud_machine.list,goat_cloud_machine_list
    List cloud runs|cloud_agent.run_list,goat_cloud_agent_run_list,goat_cloud_run_list
    List disposable machines|goat_hub_machine_list,hub.machine_list
    List fleet goals|goal.list,goat_goal_list
    List linked GOAT hosts|goat_host_link_list,host_link.list
    List pending attachment uploads|attachment.pending_list,goat_attachment_pending_list
    List pending questions|goat_pending_request_list,pending_request.list,t3_pending_request_list
    List preview tabs|goat_preview_list,preview.list,t3_preview_list
    List projects|goat_project_list,project.list,t3_project_list
    List pull request filters|goat_pull_request_filter_options,pull_request.filter_options
    List queued messages|goat_queue_list,queue.list,t3_queue_list
    List remote thread reports|goat_ssh_reports,ssh.reports
    List saved HTML pages|goat_html_list,html.list
    List saved connections|connection.list,goat_connection_list
    List scheduled tasks|goat_schedule_list,list_scheduled_tasks,schedule.list
    List simulators and emulators|device.list,device_list,goat_device_list
    List watched GOAT threads|goat_thread_watch_list,thread.watch_list
    List webhook deliveries|goat_schedule_delivery_list,schedule.delivery_list
    List workspace branches|goat_worktree_list,t3_worktree_list,worktree.list
    List worktrees|goat_worktree_inventory,worktree.inventory
    Merge thread context|goat_thread_merge_back,t3_thread_merge_back,thread.merge_back
    Message GOAT's front desk|channel.ingest,channel_ingest,goat_channel_ingest
    Move GOAT Bot to this machine|channel.bot_home_claim,channel_bot_home_claim,goat_channel_bot_home_claim
    Move a hub device to another alias|goat_hub_device_move,hub.device_move
    Navigate the preview browser|goat_preview_navigate,preview.navigate,preview_navigate
    Open a device in the Device panel|device.open,device_open,goat_device_open
    Open a page in the preview browser|goat_preview_open,preview.open,preview_open
    Organize a thread|goat_thread_organize,t3_thread_organize,thread.organize
    Pause a fleet goal|goal.pause,goat_goal_pause
    Prepare an SSH host|goat_ssh_host_prepare,ssh.host_prepare
    Prepare an attachment upload|attachment.prepare_upload,goat_attachment_prepare_upload,t3_attachment_prepare_upload
    Prepare this Child|goat_hub_child_prepare,hub.child_prepare
    Press a key in the preview browser|goat_preview_press,preview.press,preview_press
    Preview an HTML page|goat_html_preview,html.preview,html_preview
    Propose a GOAT bot|channel.bot_propose,goat_channel_bot_propose
    Raise a cloud session's cost limit|cloud.raise_budget,goat_cloud_raise_budget
    Read Child setup|goat_hub_child_status,hub.child_status
    Read GOAT disk usage|goat_storage_usage,storage.usage
    Read GOAT docs|docs.read,goat_docs_read
    Read a GOAT ledger task|channel.task_read,channel_task_get,goat_channel_task_read
    Read a GOAT thread|goat_thread_read,t3_thread_read,thread.read
    Read a bound delete receipt|goat_origin_bound_delete_receipt,origin.bound_delete_receipt
    Read a fleet goal|goal.get,goat_goal_get
    Read a front desk reply|channel.input_read,channel_input_get,goat_channel_input_read
    Read a permission profile|goat_permission_profile_get,goat_permission_profile_read,permission_profile.get,permission_profile.read
    Read a project|goat_project_read,project.read,t3_project_read
    Read a provider session disconnection receipt|goat_provider_session_receipt,provider_session.receipt
    Read a pull request file|goat_pull_request_file,pull_request.file
    Read a pull request|goat_pull_request_read,pull_request.read
    Read a queue resumption receipt|goat_queue_receipt,queue.receipt
    Read a queued message|goat_queue_read,queue.read,t3_queue_read
    Read a queued run start receipt|goat_queued_run_receipt,queued_run.receipt
    Read a repository snapshot|goat_repository_snapshot,repository.snapshot
    Read a review guide|goat_pull_request_guide_read,pull_request_guide.read,read_pull_request_guide
    Read a review thread|goat_pull_request_review_thread,pull_request.review_thread
    Read a site note|browser_site_note.read,goat_browser_site_note_read
    Read a thread deletion receipt|goat_thread_lifecycle_receipt,thread.lifecycle_receipt
    Read a thread's diff|goat_thread_diff,thread.diff
    Read a turn's diff|goat_thread_turn_diff,thread.turn_diff
    Read an operation|goat_operation_read,operation.read
    Read an origin report receipt|goat_origin_report_receipt,origin.report_receipt
    Read cloud sessions|cloud.status,goat_cloud_status
    Read environment preferences|environment.read,goat_environment_read,t3_environment_read
    Read environment settings|environment.settings_read,goat_environment_settings_read
    Read environment usage|environment.usage,goat_environment_usage
    Read fallback chains|fallback_chain.get,goat_fallback_chain_get
    Read host resource history|goat_host_resource_history,host.resource_history
    Read host status|goat_host_status,host.status
    Read preview browser logs|goat_preview_logs,preview.logs,preview_logs
    Read process resource history|goat_host_process_history,host.process_history
    Read providers on each machine|goat_provider_host_matrix,provider.host_matrix
    Read pull request activity|goat_pull_request_activity,pull_request.activity
    Read pull request line counts|goat_pull_request_stats,pull_request.stats
    Read questions|goat_pending_request_read,pending_request.read,t3_pending_request_read
    Read rendered browser text|goat_preview_read,preview.read
    Read scheduler status|goat_scheduler_status,scheduler.status
    Read the sign-in state|goat_preview_sign_in_state,preview.sign_in_state
    Read thread configuration|goat_thread_configuration,goat_thread_configuration_read,t3_thread_configuration,thread.configuration,thread.configuration_read
    Read thread transfers|goat_thread_transfers,t3_thread_transfers,thread.transfers
    Read worktree diff preview|goat_worktree_diff_preview,worktree.diff_preview
    Read worktree file contents|goat_worktree_diff_file,worktree.diff_file
    Record review finding decisions|goat_review_findings_record,review_findings.record
    Recover a watched thread|goat_thread_handoff_host,thread.handoff_host
    Register a cloud run|cloud_agent.run_register,goat_cloud_agent_run_register,goat_cloud_run_register
    Register a project|goat_project_create,project.create,t3_project_create
    Reissue a disposable machine invite|goat_hub_machine_reissue,hub.machine_reissue
    Reload the preview browser|goat_preview_reload,preview.reload,preview_reload
    Remove a device from the hub|goat_hub_device_leave,hub.device_leave
    Remove a linked GOAT host|goat_host_link_remove,host_link.remove
    Remove a provider|goat_provider_remove,provider.remove
    Remove a saved connection|connection.remove,goat_connection_remove
    Remove a worktree|goat_worktree_remove,worktree.remove
    Render an HTML page|goat_html_render,html.render,html_render
    Reorder a queued run|goat_queue_reorder,queue.reorder,t3_queue_reorder
    Repair a hub device|goat_hub_device_repair,hub.device_repair
    Reply to a review thread|goat_pull_request_thread_reply,pull_request.thread_reply
    Report on a GOAT ledger task|channel.task_report,channel_task_report,goat_channel_task_report
    Report this thread's result|goat_thread_report_result,thread.report_result
    Report to the origin|goat_origin_report,origin.report
    Request Codex Home approval|goat_provider_home_request,provider.home_request
    Request a GOAT Bot notes change|channel.notes_change,goat_channel_notes_change
    Request browser tab access|browser_claim.request,goat_browser_claim_request
    Request computer use approval|computer_use.request,goat_computer_use_request
    Request merge of a pull request|goat_pull_request_merge,pull_request.merge
    Request provider setup|goat_provider_setup_open,provider.setup_open
    Reschedule a thread|goat_thread_reschedule,thread.reschedule
    Resize the preview browser|goat_preview_resize,preview.resize,preview_resize
    Resolve a lost remote launch|goat_origin_resolve_binding,origin.resolve_binding
    Respond to a preview browser dialog|goat_preview_dialog,preview.dialog,preview_dialog
    Restore a thread checkpoint|goat_thread_checkpoint_restore,thread.checkpoint_restore
    Resume a cloud machine|cloud_machine.resume,goat_cloud_machine_resume
    Resume a fleet goal|goal.resume,goat_goal_resume
    Resume a thread queue|goat_queue_resume,queue.resume
    Retry a GOAT thread's workspace preparation|goat_thread_retry,thread.retry
    Run a GOAT program|goat_eval
    Run a scheduled task|goat_schedule_run,run_scheduled_task_now,schedule.run
    Run code mode|code.run,goat_code_run,goat_run
    Run screen code|goat_screen_run
    Save a site note|browser_site_note.write,goat_browser_site_note_write
    Schedule a recurring task|goat_schedule_create,schedule.create,schedule_task
    Scroll the preview browser|goat_preview_scroll,preview.scroll,preview_scroll
    Search GOAT docs|docs.search,goat_docs_search
    Search pull requests|goat_pull_request_search,pull_request.search
    Search thread content|goat_thread_search,t3_thread_search,thread.search
    Send a message|goat_message_show,message.show
    Send attachments|goat_thread_send_attachments,t3_thread_send_attachments,thread.send_attachments
    Send to a GOAT thread|goat_thread_send,t3_thread_send,thread.send
    Set a fallback chain|fallback_chain.set,goat_fallback_chain_set
    Set a pull request reaction|goat_pull_request_react,pull_request.react
    Set checkpoint replication|goat_thread_replication_set,thread.replication_set
    Set environment theme|goat_theme_set,theme.set
    Set preview browser appearance|goat_preview_set_appearance,preview.set_appearance,preview_set_appearance
    Set pull request labels|goat_pull_request_labels,pull_request.labels
    Set pull request reviewers|goat_pull_request_reviewers,pull_request.reviewers
    Set resolution of a review thread|goat_pull_request_thread_resolve,pull_request.thread_resolve
    Set thread model|goat_thread_configure,t3_thread_configure,thread.configure
    Set up a Child|goat_hub_device_setup,hub.device_setup
    Snapshot the preview page|goat_preview_snapshot,preview.snapshot,preview_snapshot
    Start a GOAT thread|t3_thread_start
    Start a cloud session|cloud.start,goat_cloud_start
    Start a provider sign-in|goat_provider_login_start,provider.login_start
    Start a queued run|goat_queued_run_start,queued_run.start
    Start a thread on another machine|goat_ssh_thread_launch,ssh.thread_launch,t3_ssh_thread_launch
    Start recording the preview browser|goat_preview_recording_start,preview.recording_start,preview_recording_start
    Steer with a queued message|goat_queue_promote_to_steer,queue.promote_to_steer,t3_queue_promote_to_steer
    Stop a GOAT task|channel.task_stop,channel_task_stop,goat_channel_task_stop
    Stop a cloud machine|cloud_machine.stop,goat_cloud_machine_stop
    Stop a cloud session|cloud.stop,goat_cloud_stop
    Stop a provider sync|goat_provider_sync_cancel,provider.sync_cancel
    Stop a workflow|goat_workflow_stop,t3_workflow_stop,workflow.stop
    Stop recording the preview browser|goat_preview_recording_stop,preview.recording_stop,preview_recording_stop
    Stop the preview page|goat_preview_stop,preview.stop
    Stop watching a GOAT thread|goat_thread_unwatch,thread.unwatch
    Stop watching a pull request|goat_pull_request_unwatch,pull_request.unwatch,unwatch_pull_request
    Submit a pull request review|goat_pull_request_review_submit,pull_request.review_submit
    Sync OpenCodex models|goat_hub_opencodex_sync,hub.opencodex_sync
    Sync a provider to other machines|goat_provider_sync,provider.sync
    Sync goatclaw policy|goat_goatclaw_sync,goat_permission_profile_sync,permission_profile.sync
    Take a screenshot of the device|device.screenshot,device_screenshot,goat_device_screenshot
    Type in the preview browser|goat_preview_type,preview.type,preview_type
    Uncordon a host|goat_host_uncordon,host.uncordon
    Unlink a pull request|goat_pull_request_unlink,pull_request.unlink,unlink_pull_request
    Unlink pull requests|goat_pull_request_unlink_many,pull_request.unlink_many
    Update GOAT thread metadata|goat_thread_update,t3_thread_update,thread.update
    Update a project|goat_project_update,project.update,t3_project_update
    Update a provider|goat_provider_update,provider.update
    Update a pull request|goat_pull_request_update,pull_request.update
    Update a scheduled task|goat_schedule_update,schedule.update,update_scheduled_task
    Update an SSH host's runtime|goat_ssh_runtime_update,ssh.runtime_update
    Update background waits|background.wait,goat_background_wait,t3_background_wait
    Update environment preferences|environment.preferences_update,goat_environment_preferences_update,t3_environment_preferences_update
    Update environment settings|environment.settings_update,goat_environment_settings_update
    Upload files to the preview browser|goat_preview_upload,preview.upload,preview_upload
    Verify device parity|goat_hub_device_verify,hub.device_verify
    Wait for a GOAT thread|goat_thread_wait,t3_thread_wait,thread.wait
    Wait for an operation|goat_operation_wait,operation.wait
    Wait for origin reports|goat_origin_report_wait,goat_origin_reports_wait,origin.report_wait,origin.reports_wait
    Wait for the preview page|goat_preview_wait,preview.wait,preview.wait_for,preview_wait_for
    Wake a cloud session|cloud.wake,goat_cloud_wake
    Watch a GOAT thread|goat_thread_watch,thread.watch
    Watch a pull request|goat_pull_request_watch,pull_request.watch,watch_pull_request
    Withdraw an approval request|goat_handoff_withdraw,handoff.withdraw
    Write review guides|goat_pull_request_guide_update,pull_request_guide.update,write_pull_request_guides
    """
}
