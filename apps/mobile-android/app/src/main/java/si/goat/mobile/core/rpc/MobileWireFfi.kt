package si.goat.mobile.core.rpc

import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.threads.RequestAnswer
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.core.ffi.DirectHostRpcUniFfi
import si.goat.mobile.core.ffi.DirectMobileWireUniFfi
import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
import si.goat.mobile.core.ffi.RustActiveRemoteSubscription
import si.goat.mobile.core.ffi.RustHydratedThreadMetadata
import si.goat.mobile.core.ffi.RustPlannedRemoteSubscriptionFrame
import si.goat.mobile.core.ffi.RustRemoteCommandBlock
import si.goat.mobile.core.ffi.RustRemoteCommandGateFlags
import si.goat.mobile.core.ffi.RustRemoteFleetPeerInput
import si.goat.mobile.core.ffi.RustRemoteGateCheckResult
import si.goat.mobile.core.ffi.RustRemoteSubscriptionCapabilities
import si.goat.mobile.core.ffi.RustRemoteSubscriptionPlan
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTopic
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTransportMode
import si.goat.mobile.core.ffi.RustResolvedCardMetadata
import si.goat.mobile.core.ffi.RustRoutedRpcEnvelope
import si.goat.mobile.core.ffi.RustRoutedRpcResult
import si.goat.mobile.core.ffi.RustShellCardV3Record
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ProviderApprovalDecision
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.util.Locale

/** Delivery state matching Rust `FfiFeedRowDeliveryState` (`RS-8`). */
internal enum class FeedRowDeliveryState(val rustEnumName: String) {
    QUEUED("QUEUED"), SENDING("SENDING"), SENT("SENT"), DELIVERED("DELIVERED"), READ("READ"), FAILED("FAILED"),
}

/** Row input matching Rust `FfiFeedReadReceiptRow` (`RS-8`). */
internal data class FeedReadReceiptRow(val id: String, val isUser: Boolean, val delivery: FeedRowDeliveryState)

/** Outcome of R-19A canonical routed RPC validation and `machine` injection/stripping. */
internal sealed interface RoutedRpcParamsOutcome {
    data class Allowed(
        val wireParams: JSONObject,
        val injectedMachine: MobileWireFfi.WireMachineRef? = null,
        val envelope: RustRoutedRpcEnvelope? = null,
    ) : RoutedRpcParamsOutcome

    data class Rejected(val code: String, val reason: String) : RoutedRpcParamsOutcome
}

/**
 * Rust `mobile_wire_ffi` (`RS-9`), `mobile_ui_contracts_ffi` (`RS-8`), `rpc_ffi` (`R-19A`), and
 * `remote_catalog_ffi` (`R-19B`) UniFFI facade with deterministic `uniffiStub` JVM fallback.
 */
internal object MobileWireFfi {
    data class PairedHost(val environmentId: String, val penNodeId: String? = null, val displayName: String? = null)
    data class WireMachineRef(val nodeId: String, val name: String)
    data class ParsedRemoteThreadId(val machineNodeId: String, val rawThreadId: String)
    data class ContractValidation(val valid: Boolean, val errorCode: String? = null, val reason: String? = null)

    /** Injectable seam for verifying Rust FFI delegation in JVM unit tests without `.so`. */
    interface Adapter {
        fun isValidHostEnvironmentId(raw: String): Boolean? = null
        fun isValidPenNodeId(raw: String): Boolean? = null
        fun parseRemoteThreadId(threadId: String): ParsedRemoteThreadId? = null
        fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String? = null
        fun resolveMachineRef(targetEnvId: String, pairedHosts: List<PairedHost>): WireMachineRef? = null
        fun resolvePenRelays(relays: List<String>, directEndpoints: List<String>, defaultRelays: List<String>): List<String>? = null
        fun isAssistantMarkdownStream(streamKind: String?): Boolean? = null
        fun isNoReplySuppressed(text: String): Boolean? = null
        fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): String? = null
        fun projectThreadCaughtUpJson(rawJson: String): String? = null
        fun projectBoardReadResultJson(rawJson: String): String? = null
        fun projectBoardUpdateJson(rawJson: String): String? = null
        fun validatePhoneClientFrame(method: String, paramsJson: String): ContractValidation? = null
        fun buildRoutedRpcEnvelopeWithGates(
            method: String, paramsJson: String, targetNodeId: String, targetMachineName: String?,
            transportEnvId: String, reqId: String, clientRequestId: String?, gateFlags: RustRemoteCommandGateFlags?,
        ): RustRoutedRpcResult? = null
        fun checkRemoteCommandGate(
            method: String, paramsJson: String, machine: WireMachineRef?, gateFlags: RustRemoteCommandGateFlags,
        ): RustRemoteGateCheckResult? = null
        fun parseRemoteGateFlagsJson(hostStatusJson: String): RustRemoteCommandGateFlags? = null
        fun classifyClientFrameMachineSupport(method: String): String? = null
        fun remoteCatalogLookupCardMetadata(
            rawCardIndexes: Any?, nodeId: String?, rawThreadId: String, transportEnvironmentId: String?, machineNamesJson: String?,
        ): RustResolvedCardMetadata? = null
        fun remoteCatalogParseCardMetadataJson(
            cardJson: String, fallbackNodeId: String?, transportEnvironmentId: String?, cardSeq: Long, updatedAtMs: Long, machineNamesJson: String?,
        ): RustResolvedCardMetadata? = null
        fun remoteCatalogHydrateReadPage(
            readPageJson: String, requestedNodeId: String?, requestedThreadId: String, existingCard: RustResolvedCardMetadata?, machineNamesJson: String?,
        ): RustHydratedThreadMetadata? = null
        fun remoteCatalogHydrateReadPageIntoIndexes(
            rawCardIndexes: Any?, readPageJson: String, requestedNodeId: String?, requestedThreadId: String,
            transportEnvironmentId: String?, machineNamesJson: String?, updatedAtMs: Long,
        ): RustHydratedThreadMetadata? = null
        fun remoteCatalogMergeHydratedMetadata(
            current: RustHydratedThreadMetadata, incoming: RustHydratedThreadMetadata,
        ): RustHydratedThreadMetadata? = null
        fun remoteCatalogSynthesizeShellCard(hydrated: RustHydratedThreadMetadata, updatedAtMs: Long): RustShellCardV3Record? = null
        fun remoteCatalogParseHostStatusCapabilities(hostStatusJson: String): RustRemoteSubscriptionCapabilities? = null
        fun remoteCatalogPlanPeerSubscriptions(
            transportEnvironmentId: String, peers: List<RustRemoteFleetPeerInput>, capabilities: RustRemoteSubscriptionCapabilities,
            requestedTopics: List<RustRemoteSubscriptionTopic>, activeSubscriptions: List<RustActiveRemoteSubscription>,
            transportMode: RustRemoteSubscriptionTransportMode,
        ): RustRemoteSubscriptionPlan? = null
        fun remoteCatalogPlanDirectPeerSubscriptions(
            peerNodeId: String, displayName: String, requestedTopics: List<RustRemoteSubscriptionTopic>,
        ): List<RustPlannedRemoteSubscriptionFrame>? = null
    }

    @Volatile private var testAdapter: Adapter? = null
    fun setTestAdapter(adapter: Adapter?) { testAdapter = adapter }
    fun resetTestAdapter() { testAdapter = null }

    private val UUID_REGEX = Regex("^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
    private val WIRE_ID_REGEX = Regex("^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$")
    // Matches both canonical lowercase Pen 2 node IDs (`id_space.rs`) and uppercase base32 fixtures.
    private val PEN_NODE_ID_REGEX = Regex("^([a-z2-7]{26}|[A-Z2-7]{26})$")
    internal val EXACT_SILENT_MARKERS = setOf("nothing_to_do", "[nothing_to_do]", "no_report", "no_reply", "heartbeat_ok")
    private val NO_REPLY_PHRASES = setOf(
        "no response", "no reply", "no final message", "no further response",
        "no response needed", "no reply needed", "응답 없음", "답변 없음",
    )
    private const val NO_REPLY_WRAPPING = "()[]<>\"'*_.!…-—–。`~“”‘’"
    private val RESERVED_ENVELOPE_KEYS = arrayOf("type", "reqId", "clientRequestId", "subId")
    private val THREAD_ID_FIELDS = arrayOf("threadId", "targetThreadId", "parentThreadId", "sideChatOf")

    private fun csvSet(vararg chunks: String): HashSet<String> =
        HashSet<String>().apply { chunks.forEach { c -> c.split(',').forEach { s -> if (s.isNotEmpty()) add(s) } } }

    // 1:1 stub tables mirroring `crates/goat2-client-core/src/rpc/remote_gates_tables.rs`.
    private val LOCAL_ONLY_METHODS = csvSet(
        "account_join_answer,answer_phone_pairing,bot_api,cancel_bot_wait,cancel_phone_invite,cancel_project_clone,checkpoint_redo,clean_worktree_build_artifacts,client_settings_get,client_settings_update,clone_project,code_join_answer,code_join_finish,code_join_start,compact_storage,create_attachment_upload_url,create_phone_invite,create_scheduled_task,delete_attachment_upload,delete_project,delete_scheduled_task,dismiss_dev_import_offer,fleet_update_apply,fleet_update_check,forget_machine,identity_read,identity_set,import_from_dev,import_goat1_threads,keybindings_get,keybindings_save,lan_lease,list_app_event_attempts,list_app_event_catalog,list_bot_notes,list_bot_proposals,list_bot_waits,list_bot_work,list_delete_receipts,list_desktop_apps,list_scheduled_tasks,list_team_routines,list_webhook_deliveries,list_worktrees,live_view_remote_guard,locate_thread,machine_invite_create,machine_join_invite,measure_storage,memory_approve_pending_l1,memory_reject_pending_l1,native_app_icon_url,opencodex_sync,orchestration_change,permission_guide_reply,pong,pool_primary_set,proactive_action,purge_delete_receipt,push_seal_key,read_appearance,remove_phones,replay_webhook_delivery,resolve_bot_proposal,respond_worktree_cleanup_preview,restore_deleted_thread,resync_item,rotate_scheduled_task_webhook_token,rotate_webhook_token,run_scheduled_task,screen_tab_event,screen_tab_favicon,screen_tab_reply,search_threads,send_chat_approval,set_client_presence,set_push,ssh_connect,ssh_forget,ssh_host_prepare,ssh_hosts_list,subscribe_attention,subscribe_cards,subscribe_fleet,subscribe_fleet_summary,subscribe_fleet_usage,subscribe_host_status,subscribe_inbox,subscribe_phones,subscribe_project_clones,subscribe_pull_request_refreshes,subscribe_thread_groups,subscribe_usage,surface_icon_url,tailnet_peers_list,test_app_event_task,test_webhook_task,trust_machine,unsubscribe,update_appearance,update_project,update_scheduled_task,work_stall_stop,work_stall_wait,write_bot_notes",
    )
    private val OPTIONAL_MACHINE_METHODS = csvSet(
        "accept_acp_registry_url_auth,answer_secret_request,approve_worktree_script,archive_bot,archive_thread,artifact_create,artifact_delete,artifact_get,artifact_list,artifact_promote,artifact_read_text,artifact_rename,artifact_render_open,artifact_restore,artifact_save_to_workspace,artifact_set_pinned,artifact_set_starred,artifact_update,board_action,bot_channel,bot_chat_tab,browse_directory,cancel_queued,change_thread,change_thread_workspace,clear_session,codex_hooks,computer_use_install_driver,computer_use_permissions,create_asset_url,create_bot,create_directory,create_project,create_secret,create_side_chat,delete_bot,delete_provider_instance,delete_thread,device_settings,edit_queued,find_in_thread,fleet_routing,forge_github_app,forge_providers,fork_thread,get_thread_workspace_status,get_turn_item,git_apply_patch,git_checkout_branch,git_create_branch,git_delete_branch,git_init,git_prepare_pull_request_thread,git_pull,git_run_action,git_status,goal_control,handoff_take_over,handoff_worktree,history_backfill,hold_queue,import_codex_threads,issue_comments,issue_get,issue_search,issue_write,link_thread_pull_request,list_acp_registry_sessions,list_bots,list_codex_threads,list_computer_use_apps,list_queued,list_refs,list_secrets,live_view_close_tab,live_view_input,live_view_navigate,live_view_release_control,live_view_take_control,mark_read,mark_read_many,mcp_app_request,memory_cancel_dream,memory_compact,memory_dream_now,memory_dream_pending,memory_dream_resolve,memory_effective_prompt,memory_external_source_add,memory_external_source_refresh,memory_external_source_remove,memory_external_sources,memory_forget,memory_list_files,memory_list_history_runs,memory_read_file,memory_rebuild_index,memory_remove_file,memory_revert_run,memory_search,memory_semantic_action,memory_sync_now,memory_turn_receipt,memory_write_file,merge_back,open_project_folder,patch_mcp_server,persistence_control,pin_thread,pre_compact_fork,prepare_acp_registry_agent,promote_to_steer,provider_auth_cancel,provider_auth_complete,provider_auth_logout,provider_auth_respond,provider_auth_start,provider_install_cancel,provider_install_remove,provider_install_start,publish_repository,pull_request_assignee_candidates,pull_request_base_candidates,pull_request_capabilities,pull_request_check_log,pull_request_comment,pull_request_deployments,pull_request_diff,pull_request_diff_file_contents,pull_request_get,pull_request_label_candidates,pull_request_linked_threads,pull_request_list,pull_request_milestone_candidates,pull_request_reply_thread,pull_request_request_reviewers,pull_request_reviewer_candidates,pull_request_run_action,pull_request_search,pull_request_set_assignees,pull_request_set_file_viewed,pull_request_set_labels,pull_request_set_milestone,pull_request_set_reaction,pull_request_set_thread_resolution,pull_request_submit_review,pull_request_timeline,pull_request_update,pull_request_update_comment,pull_request_viewed_files,pull_request_workflow_runs,query_usage,read_page,refresh_providers,regenerate_thread_title,remove_global_skill,remove_mcp_server,remove_worktree,rename_thread,reorder_pinned_thread,reorder_queued,rescan_global_skills,reset_bot_memory,resolve_request,restore_bot,restore_thread_workspace,resume_computer_use,resume_queue,retry_thread,revert_checkpoint,revoke_computer_use_app,revoke_secret,rotate_secret,run_storage_cleanup,search_acp_registry,send_input,set_auto_settle,set_provider_instance,set_thread_parent,set_thread_project,settle_thread,slack_channel,snooze_thread,start_thread,stop_agents,stop_computer_use,stop_held_turn,stop_thread,subscribe_artifacts,subscribe_board,subscribe_memory,subscribe_preview_frames,subscribe_projects,subscribe_providers,subscribe_pull_request,subscribe_settings,subscribe_storage_cleanup,subscribe_terminal,subscribe_thread,subscribe_vcs_branch,subscribe_vcs_status,subscribe_workspace,terminal_clear,terminal_close,terminal_input,terminal_list,terminal_open,terminal_open_tui,terminal_resize,terminal_restart,thread_pull_request,uninstall_acp_registry_managed_binary,unlink_thread_pull_request,unpin_thread,unsettle_thread,unsnooze_thread,unsubscribe_board,update_bot,update_provider,update_settings,upsert_mcp_server,vcs_commits,vcs_diff,vcs_diff_file_contents,vcs_patch,vcs_refresh_upstream,watch_thread_pull_request,workspace_asset_url,workspace_create_directory,workspace_git_status,workspace_list_entries,workspace_read_file,workspace_search_contents,workspace_search_entries,workspace_write_file",
    )
    private val REQUIRED_MACHINE_METHODS = csvSet("get_machine_new_thread_options,open_machine,retry_machine,set_machine_enabled,set_machine_interest")
    // Another computer gets these only through a host with host_status.remoteConversationBranching (PR #7061). Rust gates
    // checkpoint_redo the same way. A phone may never send that one (phone_policy.rs), so it stays with the local-only frames.
    private const val CHECKPOINT_REDO = "checkpoint_redo"
    private const val MARK_GROUP_READ = "mark_group_read"
    private const val CHECKPOINT_RESTORE = "checkpoint_restore"
    private const val REWIND_BRANCH = "rewind_branch"
    private val REMOTE_BRANCHING_METHODS = csvSet("$CHECKPOINT_RESTORE,$REWIND_BRANCH,switch_branch")
    private val PANEL_METHODS = csvSet(
        "forge_providers,git_apply_patch,git_checkout_branch,git_create_branch,git_delete_branch,git_init,git_prepare_pull_request_thread,git_run_action,git_status,issue_comments,issue_get,issue_search,issue_write,link_thread_pull_request,publish_repository,pull_request_assignee_candidates,pull_request_base_candidates,pull_request_capabilities,pull_request_check_log,pull_request_comment,pull_request_deployments,pull_request_diff,pull_request_diff_file_contents,pull_request_get,pull_request_label_candidates,pull_request_linked_threads,pull_request_list,pull_request_milestone_candidates,pull_request_reply_thread,pull_request_request_reviewers,pull_request_reviewer_candidates,pull_request_run_action,pull_request_set_assignees,pull_request_set_file_viewed,pull_request_set_labels,pull_request_set_milestone,pull_request_set_reaction,pull_request_set_thread_resolution,pull_request_submit_review,pull_request_timeline,pull_request_update,pull_request_update_comment,pull_request_viewed_files,pull_request_workflow_runs,terminal_clear,terminal_close,terminal_list,terminal_open,terminal_open_tui,terminal_restart,thread_pull_request,unlink_thread_pull_request,watch_thread_pull_request,workspace_asset_url,workspace_git_status,workspace_list_entries,workspace_read_file,workspace_search_contents,workspace_search_entries,workspace_write_file",
    )
    private val PROVIDER_SETUP_METHODS = csvSet("provider_auth_logout,provider_install_cancel,provider_install_start")
    private val PROVIDER_FLOW_METHODS = csvSet(
        "accept_acp_registry_url_auth,list_acp_registry_sessions,prepare_acp_registry_agent,provider_auth_cancel,provider_auth_complete,provider_auth_respond,provider_auth_start,provider_install_remove,search_acp_registry,uninstall_acp_registry_managed_binary,update_provider",
    )
    private val BOT_METHODS = csvSet("archive_bot,bot_channel,create_bot,delete_bot,list_bots,reset_bot_memory,restore_bot,slack_channel,update_bot")
    private val SKILLS_MCP_METHODS = csvSet("patch_mcp_server,remove_global_skill,remove_mcp_server,rescan_global_skills")
    private val SETTINGS_METHODS = csvSet("delete_provider_instance,refresh_providers,set_provider_instance,update_settings")
    private val COMPUTER_USE_GATE_METHODS = csvSet("computer_use_permissions,computer_use_install_driver,list_computer_use_apps,revoke_computer_use_app")
    private val SECRETS_GATE_METHODS = csvSet("list_secrets,create_secret,rotate_secret,revoke_secret")

    fun isValidWireMachineId(raw: String): Boolean {
        val t = raw.trim()
        return t.isNotEmpty() && WIRE_ID_REGEX.matches(t) && !isValidPenNodeId(t)
    }

    fun isValidHostEnvironmentId(raw: String): Boolean {
        testAdapter?.isValidHostEnvironmentId(raw)?.let { return it }
        DirectMobileWireUniFfi.isValidHostEnvironmentId(raw)?.let { return it }
        val t = raw.trim()
        return t.isNotEmpty() && !PEN_NODE_ID_REGEX.matches(t) && UUID_REGEX.matches(t)
    }

    fun isValidPenNodeId(raw: String): Boolean {
        testAdapter?.isValidPenNodeId(raw)?.let { return it }
        DirectMobileWireUniFfi.isValidPenNodeId(raw)?.let { return it }
        return PEN_NODE_ID_REGEX.matches(raw.trim())
    }

    fun parseRemoteThreadId(threadId: String): ParsedRemoteThreadId? {
        testAdapter?.parseRemoteThreadId(threadId)?.let { return it }
        when (val d = DirectMobileWireUniFfi.parseRemoteThreadId(threadId)) {
            is DirectMobileWireUniFfi.ParseRemoteThreadIdResult.Resolved -> return d.value
            DirectMobileWireUniFfi.ParseRemoteThreadIdResult.Unavailable -> Unit
        }
        if (!threadId.startsWith("goat2-remote:")) return null
        val rest = threadId.removePrefix("goat2-remote:")
        val sep = rest.indexOf(':')
        if (sep <= 0 || sep >= rest.lastIndex) return null
        val nodeId = decodeUriComponentStrict(rest.substring(0, sep)) ?: return null
        val rawTid = rest.substring(sep + 1)
        return if (nodeId.isNotEmpty() && rawTid.isNotEmpty()) ParsedRemoteThreadId(nodeId, rawTid) else null
    }

    fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String {
        testAdapter?.encodeRemoteThreadId(nodeId, rawThreadId)?.let { return it }
        DirectMobileWireUniFfi.encodeRemoteThreadId(nodeId, rawThreadId)?.let { return it }
        return "goat2-remote:${encodeUriComponentStrict(nodeId)}:$rawThreadId"
    }

    fun resolveMachineRef(targetEnvId: String, pairedHosts: List<PairedHost>): WireMachineRef? {
        testAdapter?.resolveMachineRef(targetEnvId, pairedHosts)?.let { return it }
        when (val d = DirectMobileWireUniFfi.resolveMachineRef(targetEnvId, pairedHosts)) {
            is DirectMobileWireUniFfi.ResolveMachineRefResult.Resolved -> return d.value
            DirectMobileWireUniFfi.ResolveMachineRefResult.Rejected -> return null
            DirectMobileWireUniFfi.ResolveMachineRefResult.Unavailable -> Unit
        }
        val t = targetEnvId.trim()
        if (t.isEmpty() || isValidPenNodeId(t)) return null
        if (pairedHosts.any { it.penNodeId == t && it.environmentId != t }) return null
        val name = pairedHosts.firstOrNull { it.environmentId == t }?.displayName?.trim()?.ifEmpty { null } ?: t
        return WireMachineRef(t, name)
    }

    fun resolvePenRelays(relays: List<String>, directEndpoints: List<String>, defaultRelays: List<String>): List<String> {
        testAdapter?.resolvePenRelays(relays, directEndpoints, defaultRelays)?.let { return it }
        DirectMobileWireUniFfi.resolvePenRelays(relays, directEndpoints, defaultRelays)?.let { return it }
        val clean = relays.map(String::trim).filter(String::isNotEmpty)
        if (clean.isNotEmpty()) return clean
        return if (directEndpoints.any { it.trim().isNotEmpty() }) emptyList() else defaultRelays.map(String::trim).filter(String::isNotEmpty)
    }

    fun isAssistantMarkdownStream(streamKind: String?): Boolean {
        testAdapter?.isAssistantMarkdownStream(streamKind)?.let { return it }
        DirectMobileWireUniFfi.isAssistantMarkdownStream(streamKind)?.let { return it }
        val t = streamKind?.trim().orEmpty()
        return t.isEmpty() || t == "assistant_text"
    }

    fun isNoReplySuppressed(raw: String, bot: Boolean = false): Boolean {
        val text = if (bot) InlineMarkScanner.strip(LeafDirectives.strip(raw, streaming = false)) else raw
        // Unlike generic no-answer placeholders, heartbeats belong only to bot conversations.
        val bare = text.trim { it.isWhitespace() || it in NO_REPLY_WRAPPING }
        if (bare.equals("HEARTBEAT_OK", ignoreCase = true)) return bot
        if (bare.equals("NO_REPORT", ignoreCase = true) && !text.trim { it.isWhitespace() || it in "`~*_'\"“”‘’.!…。>" }.equals(bare, ignoreCase = true)) {
            return bot && text.any { it in "`~*" }
        }
        testAdapter?.isNoReplySuppressed(text)?.let { return it }
        DirectMobileWireUniFfi.isNoReplySuppressed(text)?.let { return it }
        val t = text.trim()
        if (t.isEmpty()) return false
        val low = t.lowercase(Locale.US)
        if (low in EXACT_SILENT_MARKERS || (low.startsWith("[silent]") && (low.length == 8 || low[8].isWhitespace()))) return true
        if (low.trim { it.isWhitespace() || it in "\"'“”‘’*_" } == "[silent]") return true
        val stripped = t.trim { it.isWhitespace() || it in NO_REPLY_WRAPPING }.lowercase(Locale.US)
        return stripped in EXACT_SILENT_MARKERS || stripped in NO_REPLY_PHRASES
    }

    fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): String? {
        testAdapter?.resolveLatestReadUserRowId(rows)?.let { return it }
        when (val d = DirectMobileWireUniFfi.resolveLatestReadUserRowId(rows)) {
            is DirectMobileWireUniFfi.LatestReadRowResult.Resolved -> return d.rowId
            DirectMobileWireUniFfi.LatestReadRowResult.Unavailable -> Unit
        }
        return rows.lastOrNull { it.isUser && it.delivery == FeedRowDeliveryState.READ && it.id.isNotBlank() }?.id
    }

    fun projectThreadCaughtUpJson(rawJson: String): String? =
        testAdapter?.projectThreadCaughtUpJson(rawJson) ?: DirectMobileWireUniFfi.projectThreadCaughtUpJson(rawJson)

    fun projectBoardReadResultJson(rawJson: String): String? =
        testAdapter?.projectBoardReadResultJson(rawJson) ?: DirectMobileWireUniFfi.projectBoardReadResultJson(rawJson)

    fun projectBoardUpdateJson(rawJson: String): String? =
        testAdapter?.projectBoardUpdateJson(rawJson) ?: DirectMobileWireUniFfi.projectBoardUpdateJson(rawJson)

    fun validatePhoneClientFrame(method: String, paramsJson: String): ContractValidation =
        testAdapter?.validatePhoneClientFrame(method, paramsJson)
            ?: DirectMobileWireUniFfi.validatePhoneClientFrame(method, paramsJson)
            ?: ContractValidation(valid = true)

    // ---- R-19A: Remote Command Gates & Canonical Routed RPC Envelopes ----

    fun defaultRemoteCommandGateFlags(): RustRemoteCommandGateFlags =
        DirectHostRpcUniFfi.defaultRemoteCommandGateFlags() ?: RustRemoteCommandGateFlags()

    fun allSupportedRemoteCommandGateFlags(): RustRemoteCommandGateFlags =
        DirectHostRpcUniFfi.allSupportedRemoteCommandGateFlags() ?: RustRemoteCommandGateFlags(
            remotePanels = true, remoteSettings = true, remoteStorageSupported = true, remoteProviderSetup = true,
            remoteProviderFlowsSupported = true, remoteMcpEdit = true, remoteSourceControl = true,
            remoteComputerUse = true, remoteDevices = true, remoteSecrets = true, remoteMemory = true,
            remoteFleetRouting = true, remoteBots = true, remoteSkillsMcp = true, remoteConversationBranching = true,
            multiAccountSettingsSupported = true,
        )

    /**
     * Opens or closes only the branching frames. The other gates stay open here as before, and the host refuses what it
     * does not support.
     */
    fun branchingGateFlags(isAnnounced: Boolean): RustRemoteCommandGateFlags =
        allSupportedRemoteCommandGateFlags().copy(remoteConversationBranching = isAnnounced)

    fun buildRoutedRpcEnvelope(
        method: String, paramsJson: String, targetNodeId: String, transportEnvId: String,
        reqId: String, clientRequestId: String?,
    ): RustRoutedRpcResult = buildRoutedRpcEnvelopeWithGates(
        method, paramsJson, targetNodeId, null, transportEnvId, reqId, clientRequestId, null,
    )

    fun buildRoutedRpcEnvelopeWithGates(
        method: String, paramsJson: String, targetNodeId: String, targetMachineName: String?,
        transportEnvId: String, reqId: String, clientRequestId: String?, gateFlags: RustRemoteCommandGateFlags?,
    ): RustRoutedRpcResult {
        testAdapter?.buildRoutedRpcEnvelopeWithGates(
            method, paramsJson, targetNodeId, targetMachineName, transportEnvId, reqId, clientRequestId, gateFlags,
        )?.let { return it }
        return DirectMobileWireUniFfi.buildRoutedRpcEnvelopeWithGates(
            method, paramsJson, targetNodeId, targetMachineName, transportEnvId, reqId, clientRequestId, gateFlags,
        )
    }

    fun checkRemoteCommandGate(
        method: String, paramsJson: String, machine: WireMachineRef?, gateFlags: RustRemoteCommandGateFlags,
    ): RustRemoteGateCheckResult {
        testAdapter?.checkRemoteCommandGate(method, paramsJson, machine, gateFlags)?.let { return it }
        if (isBranchingFrame(method)) return evaluateStubRemoteGate(method, paramsJson, machine, gateFlags)
        val direct = DirectMobileWireUniFfi.checkRemoteCommandGate(method, paramsJson, machine, gateFlags)
        if (direct != RustRemoteGateCheckResult.Unavailable) return direct
        return evaluateStubRemoteGate(method, paramsJson, machine, gateFlags)
    }

    fun parseRemoteGateFlagsJson(hostStatusJson: String): RustRemoteCommandGateFlags? {
        testAdapter?.parseRemoteGateFlagsJson(hostStatusJson)?.let { return it }
        val obj = runCatching { JSONObject(hostStatusJson) }.getOrNull()
        fun flag(k: String) = obj?.opt(k) == true
        // The branching frames are decided in Kotlin, so their flag is read here as well.
        DirectMobileWireUniFfi.parseRemoteGateFlagsJson(hostStatusJson)
            ?.let { return it.copy(remoteConversationBranching = flag("remoteConversationBranching")) }
        if (obj?.opt("type") != "host_status") return null
        return RustRemoteCommandGateFlags(
            remotePanels = flag("remotePanels"), remoteSettings = flag("remoteSettings"),
            remoteStorageSupported = flag("remoteStorage"), remoteProviderSetup = flag("remoteProviderSetup"),
            remoteProviderFlowsSupported = flag("remoteProviderFlows"), remoteMcpEdit = flag("remoteMcpEdit"),
            remoteSourceControl = flag("remoteSourceControl"), remoteComputerUse = flag("remoteComputerUse"),
            remoteDevices = flag("remoteDevices"), remoteSecrets = flag("remoteSecrets"),
            remoteMemory = flag("remoteMemory"), remoteFleetRouting = flag("remoteFleetRouting"),
            remoteBots = flag("remoteBots"), remoteSkillsMcp = flag("remoteSkillsMcp"),
            remoteConversationBranching = flag("remoteConversationBranching"), multiAccountSettingsSupported = flag("multiAccountSettings"),
        )
    }

    fun classifyClientFrameMachineSupport(method: String): String? {
        testAdapter?.classifyClientFrameMachineSupport(method)?.let { return it }
        if (method == MARK_GROUP_READ) return "optional_machine_ref" else if (method in REMOTE_BRANCHING_METHODS) return "machine_scoped_but_refused"
        if (method == CHECKPOINT_REDO) return "local_only"
        DirectMobileWireUniFfi.classifyClientFrameMachineSupport(method)?.let { return it }
        // Distinguish authoritative Rust `None` (unknown method while `.so` is loaded) from LinkageError/stub.
        if (DirectMobileWireUniFfi.methodSupportsRemoteMachine(method) != null) {
            return if (method.startsWith("notes.")) "local_only" else null
        }
        return when {
            method in LOCAL_ONLY_METHODS || method.startsWith("notes.") -> "local_only"
            method in REQUIRED_MACHINE_METHODS -> "required_machine_ref"
            method == "desktop_screen_attach" -> "screen_relay_machine"
            method in OPTIONAL_MACHINE_METHODS -> "optional_machine_ref"
            else -> null
        }
    }

    fun methodSupportsRemoteMachine(method: String): Boolean {
        testAdapter?.classifyClientFrameMachineSupport(method)?.let {
            return it == "optional_machine_ref" || it == "required_machine_ref"
        }
        DirectMobileWireUniFfi.methodSupportsRemoteMachine(method)?.let { return it }
        val kind = classifyClientFrameMachineSupport(method)
        return kind == "optional_machine_ref" || kind == "required_machine_ref"
    }

    /**
     * [methodSupportsRemoteMachine] for a host with these flags, like Rust wire_method_supports_remote_machine_with_gates:
     * rewind, version switch and restore preview also count once the host announces them.
     */
    fun methodSupportsRemoteMachineWithGates(method: String, flags: RustRemoteCommandGateFlags?): Boolean =
        methodSupportsRemoteMachine(method) || (flags?.remoteConversationBranching == true && method in REMOTE_BRANCHING_METHODS)

    /** Always decided in Kotlin: Rust would let checkpoint_redo through, and does not know mark_group_read. */
    private fun isBranchingFrame(method: String): Boolean = method in REMOTE_BRANCHING_METHODS || method == CHECKPOINT_REDO || method == MARK_GROUP_READ

    private fun branchingOutdatedMessage(machineName: String): String =
        "Update GOAT 2 on the connected host to edit earlier messages and switch versions on $machineName."

    /** Why a branching frame may not go to another computer, or null when it may. Unknown flags refuse it. */
    private fun remoteBranchingRefusal(
        method: String, params: JSONObject, machineName: String, clientRequestId: String?, flags: RustRemoteCommandGateFlags?,
    ): RoutedRpcParamsOutcome.Rejected? = when {
        method == CHECKPOINT_RESTORE && params.opt("dryRun") != true ->
            RoutedRpcParamsOutcome.Rejected("local_ui_only", "$method is only supported on a direct local host unless it is a dry run.")
        flags == null -> RoutedRpcParamsOutcome.Rejected("remote_unsupported", "$method does not support remote execution.")
        !flags.remoteConversationBranching ->
            RoutedRpcParamsOutcome.Rejected("remote_unsupported", branchingOutdatedMessage(machineName))
        method != CHECKPOINT_RESTORE && clientRequestId.isNullOrBlank() ->
            RoutedRpcParamsOutcome.Rejected("invalid_request", "$method requires a clientRequestId.")
        method == REWIND_BRANCH && !params.isNull("restoreCheckpointTurn") && params.isNull("expectedPlanHash") ->
            RoutedRpcParamsOutcome.Rejected("invalid_request", "$method with restoreCheckpointTurn needs expectedPlanHash.")
        else -> null
    }

    private fun normalizeRoutedRpcErrorCode(rawCode: String): String = when (rawCode) {
        "LocalOnlyRemoteAttempt" -> "local_ui_only"
        "RemoteUnsupported" -> "remote_unsupported"
        "UnknownRemoteMethod" -> "unknown_remote_method"
        "PayloadTooLarge" -> "payload_too_large"
        "InvalidIdentifier", "InvalidHostEnvironmentId", "ConflatedPenNodeId", "InvalidParamsJson",
        "ReservedEnvelopeKey", "UnparsedRemoteThreadId", "InvalidMachineRef", "ConflictingMachineTarget",
        "MissingClientRequestId" -> "invalid_request"
        else -> rawCode
    }

    /** Validates reserved envelope keys and unparsed `goat2-remote:` thread IDs on any local/routed params. */
    fun validateCommonParams(params: JSONObject): RoutedRpcParamsOutcome.Rejected? {
        for (key in RESERVED_ENVELOPE_KEYS) {
            if (params.has(key)) return RoutedRpcParamsOutcome.Rejected("invalid_request", "params must not override reserved key '$key'.")
        }
        for (field in THREAD_ID_FIELDS) {
            if (!params.has(field) || params.isNull(field)) continue
            val raw = params.opt(field) as? String
                ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.$field must be a string.")
            if (isUnparsedRemoteId(raw)) {
                return RoutedRpcParamsOutcome.Rejected("invalid_request", "$field must not carry unparsed goat2-remote: prefix.")
            }
        }
        // mark_read_many names its threads in entries.
        val entries = params.optJSONArray("entries") ?: return null
        val hasRemoteId = (0 until entries.length()).any { isUnparsedRemoteId(entries.optJSONObject(it)?.optString("threadId").orEmpty()) }
        return if (hasRemoteId) RoutedRpcParamsOutcome.Rejected("invalid_request", "entries must not carry unparsed goat2-remote: prefix.") else null
    }

    private fun isUnparsedRemoteId(raw: String): Boolean =
        raw.trim().let { it.startsWith("goat2-remote:") || parseRemoteThreadId(it) != null }

    /**
     * Canonical R-19A routed RPC parameter preparation: delegates to Rust
     * `wireBuildRoutedRpcEnvelopeWithGates` when available, with strict fail-closed `uniffiStub`
     * parity for headless JVM unit tests.
     */
    fun prepareRoutedRpcParams(
        method: String,
        params: JSONObject,
        targetNodeId: String,
        targetMachineName: String?,
        transportEnvId: String,
        clientRequestId: String?,
        gateFlags: RustRemoteCommandGateFlags? = null,
        reqId: String = "req-r19a",
    ): RoutedRpcParamsOutcome {
        val cleanTarget = targetNodeId.trim()
        val cleanTransport = transportEnvId.trim()
        val cleanName = sanitizeDisplayName(targetMachineName)
        val isDecidedHere = cleanTarget != cleanTransport && isBranchingFrame(method)
        when (
            val rust = if (isDecidedHere) RustRoutedRpcResult.Unavailable else buildRoutedRpcEnvelopeWithGates(
                method, params.toString(), cleanTarget, cleanName, cleanTransport, reqId, clientRequestId, gateFlags,
            )
        ) {
            is RustRoutedRpcResult.Ok -> {
                val out = runCatching { JSONObject(rust.envelope.payloadJson) }.getOrNull()
                    ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "Malformed routed RPC envelope from Rust FFI.")
                RESERVED_ENVELOPE_KEYS.forEach(out::remove)
                return RoutedRpcParamsOutcome.Allowed(out, rust.envelope.injectedMachine, rust.envelope)
            }
            is RustRoutedRpcResult.Rejected ->
                return RoutedRpcParamsOutcome.Rejected(normalizeRoutedRpcErrorCode(rust.code), rust.reason)
            RustRoutedRpcResult.Unavailable -> Unit
        }
        if (!isValidWireMachineId(cleanTarget)) {
            return RoutedRpcParamsOutcome.Rejected("invalid_request", "Invalid or Pen-conflated target machine id.")
        }
        if (!isValidWireMachineId(cleanTransport)) {
            return RoutedRpcParamsOutcome.Rejected("invalid_request", "Invalid or Pen-conflated transport environment id.")
        }
        validateCommonParams(params)?.let { return it }

        val support = classifyClientFrameMachineSupport(method)
        val isRemote = cleanTarget != cleanTransport
        val out = JSONObject(params.toString())
        val existingMachine = if (out.has("machine") && !(support == "screen_relay_machine" && !isRemote)) {
            if (out.isNull("machine")) return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine must be a { nodeId, name } object.")
            val obj = out.optJSONObject("machine")
                ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine must be a { nodeId, name } object.")
            val keys = obj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                if (k != "nodeId" && k != "name") return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine must contain only nodeId and name.")
            }
            val rawNode = obj.opt("nodeId") as? String
                ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine.nodeId must be a string.")
            val trimmedNode = rawNode.trim()
            if (!isValidWireMachineId(trimmedNode)) return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine.nodeId is invalid or Pen-conflated.")
            if (trimmedNode != cleanTarget) return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine.nodeId conflicts with targetNodeId.")
            val rawName = obj.opt("name") as? String
                ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine.name must be a string.")
            val validName = validateStrictDisplayName(rawName)
                ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine.name must be non-empty and free of control characters.")
            WireMachineRef(trimmedNode, validName)
        } else null

        val resolvedName = existingMachine?.name ?: cleanName ?: cleanTarget
        if (isRemote) {
            when (support) {
                "local_only", "screen_relay_machine" ->
                    return RoutedRpcParamsOutcome.Rejected("local_ui_only", "$method is only supported on a direct local host.")
                "machine_scoped_but_refused" ->
                    remoteBranchingRefusal(method, out, resolvedName, clientRequestId, gateFlags)?.let { return it }
                null -> return RoutedRpcParamsOutcome.Rejected("unknown_remote_method", "Unknown remote method '$method'.")
            }
            val machineRef = WireMachineRef(cleanTarget, resolvedName)
            if (gateFlags != null) {
                when (val gate = checkRemoteCommandGate(method, out.toString(), machineRef, gateFlags)) {
                    is RustRemoteGateCheckResult.Blocked -> return RoutedRpcParamsOutcome.Rejected(gate.block.code, gate.block.detailMessage)
                    is RustRemoteGateCheckResult.Rejected -> return RoutedRpcParamsOutcome.Rejected("invalid_request", gate.reason)
                    RustRemoteGateCheckResult.Allowed, RustRemoteGateCheckResult.Unavailable -> Unit
                }
            }
            out.put("machine", JSONObject().put("nodeId", machineRef.nodeId).put("name", machineRef.name))
            return RoutedRpcParamsOutcome.Allowed(out, machineRef)
        }
        return when (support) {
            "required_machine_ref" -> {
                val ref = WireMachineRef(cleanTarget, resolvedName)
                out.put("machine", JSONObject().put("nodeId", ref.nodeId).put("name", ref.name))
                RoutedRpcParamsOutcome.Allowed(out, ref)
            }
            "optional_machine_ref", "machine_scoped_but_refused" -> {
                out.remove("machine")
                RoutedRpcParamsOutcome.Allowed(out, null)
            }
            "local_only", null -> {
                if (existingMachine != null) RoutedRpcParamsOutcome.Rejected("local_ui_only", "$method does not accept machine.")
                else RoutedRpcParamsOutcome.Allowed(out, null)
            }
            else -> RoutedRpcParamsOutcome.Allowed(out, null)
        }
    }

    // ---- R-19B: Remote Catalog Lookup, read_page Hydration & Peer Subscription Planner ----

    fun remoteCatalogLookupCardMetadata(
        rawCardIndexes: Any?, nodeId: String?, rawThreadId: String, transportEnvironmentId: String?, machineNamesJson: String? = null,
    ): RustResolvedCardMetadata? =
        testAdapter?.remoteCatalogLookupCardMetadata(rawCardIndexes, nodeId, rawThreadId, transportEnvironmentId, machineNamesJson)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogLookupCardMetadata(
                rawCardIndexes, nodeId, rawThreadId, transportEnvironmentId, machineNamesJson,
            )

    fun remoteCatalogParseCardMetadataJson(
        cardJson: String, fallbackNodeId: String?, transportEnvironmentId: String?, cardSeq: Long, updatedAtMs: Long, machineNamesJson: String? = null,
    ): RustResolvedCardMetadata? =
        testAdapter?.remoteCatalogParseCardMetadataJson(cardJson, fallbackNodeId, transportEnvironmentId, cardSeq, updatedAtMs, machineNamesJson)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogParseCardMetadataJson(
                cardJson, fallbackNodeId, transportEnvironmentId, cardSeq, updatedAtMs, machineNamesJson,
            )

    fun remoteCatalogHydrateReadPage(
        readPageJson: String, requestedNodeId: String?, requestedThreadId: String, existingCard: RustResolvedCardMetadata?, machineNamesJson: String? = null,
    ): RustHydratedThreadMetadata? =
        testAdapter?.remoteCatalogHydrateReadPage(readPageJson, requestedNodeId, requestedThreadId, existingCard, machineNamesJson)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogHydrateReadPage(
                readPageJson, requestedNodeId, requestedThreadId, existingCard, machineNamesJson,
            )

    fun remoteCatalogHydrateReadPageIntoIndexes(
        rawCardIndexes: Any?, readPageJson: String, requestedNodeId: String?, requestedThreadId: String,
        transportEnvironmentId: String?, machineNamesJson: String? = null, updatedAtMs: Long,
    ): RustHydratedThreadMetadata? =
        testAdapter?.remoteCatalogHydrateReadPageIntoIndexes(
            rawCardIndexes, readPageJson, requestedNodeId, requestedThreadId, transportEnvironmentId, machineNamesJson, updatedAtMs,
        ) ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogHydrateReadPageIntoIndexes(
            rawCardIndexes, readPageJson, requestedNodeId, requestedThreadId, transportEnvironmentId, machineNamesJson, updatedAtMs,
        )

    fun remoteCatalogMergeHydratedMetadata(
        current: RustHydratedThreadMetadata, incoming: RustHydratedThreadMetadata,
    ): RustHydratedThreadMetadata? =
        testAdapter?.remoteCatalogMergeHydratedMetadata(current, incoming)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogMergeHydratedMetadata(current, incoming)

    fun remoteCatalogSynthesizeShellCard(hydrated: RustHydratedThreadMetadata, updatedAtMs: Long): RustShellCardV3Record? =
        testAdapter?.remoteCatalogSynthesizeShellCard(hydrated, updatedAtMs)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogSynthesizeShellCard(hydrated, updatedAtMs)

    fun remoteCatalogParseHostStatusCapabilities(hostStatusJson: String): RustRemoteSubscriptionCapabilities? =
        testAdapter?.remoteCatalogParseHostStatusCapabilities(hostStatusJson)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogParseHostStatusCapabilities(hostStatusJson)

    fun remoteCatalogPlanPeerSubscriptions(
        transportEnvironmentId: String, peers: List<RustRemoteFleetPeerInput>, capabilities: RustRemoteSubscriptionCapabilities,
        requestedTopics: List<RustRemoteSubscriptionTopic>, activeSubscriptions: List<RustActiveRemoteSubscription>,
        transportMode: RustRemoteSubscriptionTransportMode,
    ): RustRemoteSubscriptionPlan? =
        testAdapter?.remoteCatalogPlanPeerSubscriptions(
            transportEnvironmentId, peers, capabilities, requestedTopics, activeSubscriptions, transportMode,
        ) ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogPlanPeerSubscriptions(
            transportEnvironmentId, peers, capabilities, requestedTopics, activeSubscriptions, transportMode,
        )

    fun remoteCatalogPlanDirectPeerSubscriptions(
        peerNodeId: String, displayName: String, requestedTopics: List<RustRemoteSubscriptionTopic>,
    ): List<RustPlannedRemoteSubscriptionFrame>? =
        testAdapter?.remoteCatalogPlanDirectPeerSubscriptions(peerNodeId, displayName, requestedTopics)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogPlanDirectPeerSubscriptions(peerNodeId, displayName, requestedTopics)

    private fun evaluateStubRemoteGate(
        method: String, paramsJson: String, machine: WireMachineRef?, flags: RustRemoteCommandGateFlags,
    ): RustRemoteGateCheckResult {
        val target = machine ?: return RustRemoteGateCheckResult.Allowed
        if (!isValidWireMachineId(target.nodeId)) return RustRemoteGateCheckResult.Rejected("Invalid target machine nodeId.")
        val obj = runCatching { JSONObject(paramsJson) }.getOrNull() ?: return RustRemoteGateCheckResult.Rejected("Invalid JSON.")
        if (obj.has("threadId") && !obj.isNull("threadId") && obj.opt("threadId") !is String) {
            return RustRemoteGateCheckResult.Rejected("params.threadId must be a string.")
        }
        val hasTid = (obj.opt("threadId") as? String)?.isNotEmpty() == true
        val label = target.name.trim().ifEmpty { target.nodeId }
        fun block(cat: String, code: String, msg: String) = RustRemoteGateCheckResult.Blocked(
            RustRemoteCommandBlock(cat, code, "remote_outdated", msg, false),
        )
        if (method == CHECKPOINT_REDO) return RustRemoteGateCheckResult.Rejected("$method is only supported on a direct local host.")
        if (method in REMOTE_BRANCHING_METHODS) {
            return if (flags.remoteConversationBranching) RustRemoteGateCheckResult.Allowed
            else block("branching", "failed_precondition", branchingOutdatedMessage(label))
        }
        if (!flags.remotePanels && ((method in PANEL_METHODS && !(method == "forge_providers" && !hasTid)) || (method == "list_refs" && hasTid))) {
            return block("panels", "unavailable", "This host runs an older GOAT 2; update it to use remote Files, terminal and Git on $label.")
        }
        if (method == "run_storage_cleanup" || method == "subscribe_storage_cleanup") {
            return if (flags.remoteStorageSupported != true) block("storage", "failed_precondition", "This host runs an older GOAT 2; update it to manage storage on $label.") else RustRemoteGateCheckResult.Allowed
        }
        val settingsBlocked = when {
            method in PROVIDER_SETUP_METHODS -> !flags.remoteProviderSetup
            method == "upsert_mcp_server" -> !flags.remoteMcpEdit
            method == "forge_github_app" || (method == "forge_providers" && !hasTid) -> !flags.remoteSourceControl
            method in COMPUTER_USE_GATE_METHODS -> !flags.remoteComputerUse
            method == "device_settings" -> !flags.remoteDevices
            method in SECRETS_GATE_METHODS -> !flags.remoteSecrets
            method.startsWith("memory_") && method != "memory_turn_receipt" -> !flags.remoteMemory
            method == "fleet_routing" -> !flags.remoteFleetRouting
            method in BOT_METHODS -> !flags.remoteBots
            method in SKILLS_MCP_METHODS && !hasTid -> !flags.remoteSkillsMcp
            method in PROVIDER_FLOW_METHODS -> return if (flags.remoteProviderFlowsSupported != true) {
                block("provider_flows", "failed_precondition", "Update GOAT 2 on this machine to install or sign in to providers on $label from here.")
            } else RustRemoteGateCheckResult.Allowed
            method in SETTINGS_METHODS -> !flags.remoteSettings
            else -> false
        }
        return if (settingsBlocked) block("settings", "failed_precondition", "This host runs an older GOAT 2; update it to manage settings on $label.")
        else RustRemoteGateCheckResult.Allowed
    }

    private fun validateStrictDisplayName(raw: String): String? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || trimmed.length > 256 || trimmed.any { it.isISOControl() || it == '\u2028' || it == '\u2029' }) return null
        return trimmed
    }

    internal fun sanitizeDisplayName(raw: String?): String? =
        raw?.filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }?.trim()?.take(256)?.takeIf { it.isNotEmpty() }

    private fun encodeUriComponentStrict(value: String): String {
        val hex = "0123456789ABCDEF"
        return buildString(value.length) {
            for (b in value.toByteArray(Charsets.UTF_8)) {
                val c = b.toInt() and 0xFF
                if (c in 'A'.code..'Z'.code || c in 'a'.code..'z'.code || c in '0'.code..'9'.code || c.toChar() in "-_.!~*'()") {
                    append(c.toChar())
                } else {
                    append('%').append(hex[c ushr 4]).append(hex[c and 0x0F])
                }
            }
        }
    }

    private fun decodeUriComponentStrict(encoded: String): String? {
        val bytes = ByteArrayOutputStream()
        var i = 0
        while (i < encoded.length) {
            if (encoded[i] == '%') {
                if (i + 2 >= encoded.length) return null
                bytes.write(encoded.substring(i + 1, i + 3).toIntOrNull(16) ?: return null)
                i += 3
            } else {
                val cp = encoded.codePointAt(i)
                bytes.write(String(Character.toChars(cp)).toByteArray(Charsets.UTF_8))
                i += Character.charCount(cp)
            }
        }
        return runCatching {
            Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes.toByteArray())).toString()
        }.getOrNull()
    }
}

/** Compact Rust-validated `resolve_request` wire builder replacing deleted `LiveRequestWire.kt`. */
internal object LiveRequestWire {
    private fun validated(threadId: String, requestId: String, outcome: String, block: JSONObject.() -> Unit = {}): JSONObject =
        JSONObject().put("threadId", threadId).put("requestId", requestId).put("outcome", outcome).apply(block).also { p ->
            val check = MobileWireFfi.validatePhoneClientFrame("resolve_request", p.toString())
            if (!check.valid) GoatCoreLog.w("resolve_request validation failed code=${check.errorCode ?: "unknown"} reason=${check.reason ?: ""}")
        }

    fun approval(threadId: String, requestId: String, decision: ProviderApprovalDecision): JSONObject = validated(
        threadId, requestId,
        when (decision) {
            ProviderApprovalDecision.ACCEPT -> "accept"
            ProviderApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
            ProviderApprovalDecision.ACCEPT_ALWAYS -> "acceptAlways"
            ProviderApprovalDecision.DECLINE -> "decline"
            ProviderApprovalDecision.CANCEL -> "cancel"
        },
    )

    fun answer(threadId: String, requestId: String, answer: RequestAnswer): JSONObject = validated(threadId, requestId, answer.outcome) { putAnswer(answer) }

    /** The one place that writes an answer, for the thread, the Inbox, the bot chat and a notification. */
    fun JSONObject.putAnswer(answer: RequestAnswer) {
        when (answer) {
            is RequestAnswer.Option -> put("optionId", answer.id)
            is RequestAnswer.Words -> put("text", answer.text)
            is RequestAnswer.ToSummary -> put("text", answer.text).put("answers", JSONObject().put(answer.requestId, answer.text))
            is RequestAnswer.ByQuestion -> put("answers", JSONObject().apply {
                answer.answers.forEach { (id, value) ->
                    when (value) {
                        is InboxQuestionAnswer.Single -> put(id, value.value)
                        is InboxQuestionAnswer.Multiple -> put(id, JSONArray(value.values))
                    }
                }
            })
        }
    }

    fun dismiss(threadId: String, requestId: String): JSONObject = validated(threadId, requestId, "cancel")

    fun hasAttachments(attachments: Map<String, List<ComposerAttachment>>): Boolean = attachments.values.any { it.isNotEmpty() }
}
