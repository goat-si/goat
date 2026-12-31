import groovy.json.JsonSlurper
import java.io.File
import java.util.Collections
import java.util.zip.ZipFile

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

fun readConfigValue(propertyName: String, envName: String): String? =
    providers.gradleProperty(propertyName).orNull?.takeIf { it.isNotBlank() }
        ?: providers.environmentVariable(envName).orNull?.takeIf { it.isNotBlank() }

val explicitVersionCode = readConfigValue("goatMobileVersionCode", "GOAT_MOBILE_BUILD_NUMBER")
    ?.toIntOrNull()
val configuredVersionCode = explicitVersionCode ?: 1
val configuredVersionName = readConfigValue("goatMobileVersionName", "GOAT_MOBILE_VERSION")
    ?: "1.0.0-native"

val releaseKeystorePath = readConfigValue("goatAndroidKeystoreFile", "GOAT_ANDROID_KEYSTORE_FILE")
val releaseKeystorePassword = readConfigValue("goatAndroidKeystorePassword", "GOAT_ANDROID_KEYSTORE_PASSWORD")
val releaseKeyAlias = readConfigValue("goatAndroidKeyAlias", "GOAT_ANDROID_KEY_ALIAS")
val releaseKeyPassword = readConfigValue("goatAndroidKeyPassword", "GOAT_ANDROID_KEY_PASSWORD")
val hasReleaseSigning = releaseKeystorePath != null &&
    releaseKeystorePassword != null &&
    releaseKeyAlias != null &&
    releaseKeyPassword != null

val includeSharedNativeLibs = providers
    .gradleProperty("goatIncludeSharedNativeLibs")
    .map(String::toBoolean)
    .orElse(false)
    .get()

// ---- Push notifications (AS-01) ----
// Firebase needs the google-services.json of our Firebase project. It is never committed. Give Gradle its path the way the
// React Native app takes it: GOAT_ANDROID_GOOGLE_SERVICES_FILE (or -PgoatAndroidGoogleServicesFile). With the file, the
// build links the Firebase SDK and writes the same string resources the google-services plugin would. Without it, the
// build has no push and its manifest does not claim any. -PgoatEnableFirebaseMessaging=false turns push off with a file,
// and =true without one is an error. A release build without push stops; :app:firebasePushReport shows the state.
class FirebaseAppConfig(val appId: String, val apiKey: String, val projectId: String, val senderId: String, val storageBucket: String?)

/** The Firebase apps in google-services.json by package name. Messages name fields and packages, never values. */
fun readFirebaseApps(file: File): Map<String, FirebaseAppConfig> {
    if (!file.isFile) throw GradleException("Push: the google-services.json given to the build does not exist: $file")
    val root = runCatching { JsonSlurper().parse(file) as Map<*, *> }.getOrNull()
        ?: throw GradleException("Push: the google-services.json given to the build is not a JSON object: $file")
    fun Any?.child(key: String): Any? = (this as? Map<*, *>)?.get(key)
    fun Any?.text(key: String): String? = child(key)?.toString()?.trim()?.takeIf { it.isNotEmpty() }
    val project = root.child("project_info")
    fun required(name: String, value: String?): String = value ?: throw GradleException("Push: google-services.json has no $name.")
    return (root["client"] as? List<*>).orEmpty().mapNotNull { client ->
        val packageName = client.child("client_info").child("android_client_info").text("package_name") ?: return@mapNotNull null
        packageName to FirebaseAppConfig(
            appId = required("mobilesdk_app_id for $packageName", client.child("client_info").text("mobilesdk_app_id")),
            apiKey = required("api_key for $packageName", (client.child("api_key") as? List<*>).orEmpty().firstNotNullOfOrNull { it.text("current_key") }),
            projectId = required("project_id", project.text("project_id")),
            senderId = required("project_number", project.text("project_number")),
            storageBucket = project.text("storage_bucket"),
        )
    }.toMap()
}

val googleServicesPath = readConfigValue("goatAndroidGoogleServicesFile", "GOAT_ANDROID_GOOGLE_SERVICES_FILE")
val useDirectFirebaseMessaging = providers.gradleProperty("goatEnableFirebaseMessaging").orNull?.trim()
    ?.takeIf { it.isNotEmpty() }?.toBoolean() ?: (googleServicesPath != null)
val firebaseApps: Map<String, FirebaseAppConfig> = when {
    !useDirectFirebaseMessaging -> emptyMap()
    googleServicesPath != null -> readFirebaseApps(rootProject.file(googleServicesPath))
    else -> throw GradleException(
        "Push: goatEnableFirebaseMessaging=true needs our google-services.json. Set GOAT_ANDROID_GOOGLE_SERVICES_FILE to its path.",
    )
}

/** Why [packageName] cannot receive pushes in this build, or null when it can. */
fun firebaseProblem(packageName: String): String? = when {
    packageName in firebaseApps -> null
    useDirectFirebaseMessaging -> "google-services.json has no Android app $packageName (it has: ${firebaseApps.keys.sorted().joinToString()}). Add it to the Firebase project and download the file again."
    googleServicesPath != null -> "goatEnableFirebaseMessaging=false turns push off."
    else -> "no google-services.json was given. Set GOAT_ANDROID_GOOGLE_SERVICES_FILE to its path."
}

// Native UniFFI Kotlin bindings & .so locations (used directly when standalone, or via
// `:goat-pen-core` when `-PgoatIncludeSharedNativeLibs=true` to avoid duplicate classes).
val repoRootDir = rootDir.parentFile?.parentFile
val goatPenRsModuleDir = repoRootDir?.let { File(it, "native/goat-pen-rs") }
val configuredBindingsDir = readConfigValue("goatPenRsBindingsDir", "GOAT_PEN_RS_BINDINGS_DIR")
    ?.let { File(it) }
    ?: listOfNotNull(
        goatPenRsModuleDir?.let { File(it, "android/bindings") },
        goatPenRsModuleDir?.let { File(it, "generated") },
    ).firstOrNull { File(it, "expo/modules/goatpenrs/core/goat_client_core.kt").isFile }
val configuredJniLibsDir = readConfigValue("goatPenRsJniLibsDir", "GOAT_PEN_RS_JNILIBS_DIR")
    ?.let { File(it) }
    ?: goatPenRsModuleDir?.let { File(it, "android/src/main/jniLibs") }
val standaloneBindingsFile = configuredBindingsDir?.let {
    File(it, "expo/modules/goatpenrs/core/goat_client_core.kt")
}
val hasStandaloneUniFfiBindings = standaloneBindingsFile?.isFile == true
fun hasWave2AndWave3UniFfiExports(file: File?): Boolean {
    if (file == null || !file.isFile) return false
    var hasSettings = false
    var hasMediaStudio = false
    var hasDiskCache = false
    var hasDeviceStream = false
    var hasLiveVoiceV2 = false
    var hasRoutedRpc = false
    var hasRemoteCatalog = false
    var hasRouteHostFrame = false
    file.useLines { lines ->
        for (line in lines) {
            if (!hasSettings && line.contains("open class SettingsSuiteStoreHandle")) hasSettings = true
            if (!hasMediaStudio && line.contains("open class MediaStudioStoreHandle")) hasMediaStudio = true
            if (!hasDiskCache && line.contains("open class PenMediaDiskCache")) hasDiskCache = true
            if (!hasDeviceStream && line.contains("open class DeviceStreamSessionHandle")) hasDeviceStream = true
            if (!hasLiveVoiceV2 && line.contains("open class LiveVoiceV2TransportHandle")) hasLiveVoiceV2 = true
            if (!hasRoutedRpc && (line.contains("fun `wireBuildRoutedRpcEnvelope`(") || line.contains("fun wireBuildRoutedRpcEnvelope("))) {
                hasRoutedRpc = true
            }
            if (!hasRemoteCatalog && (line.contains("fun `remoteCatalogLookupCardMetadata`(") || line.contains("fun remoteCatalogLookupCardMetadata("))) {
                hasRemoteCatalog = true
            }
            if (!hasRouteHostFrame && (line.contains("fun `routeHostFrameJson`(") || line.contains("fun routeHostFrameJson("))) {
                hasRouteHostFrame = true
            }
            if (hasSettings && hasMediaStudio && hasDiskCache &&
                hasDeviceStream && hasLiveVoiceV2 && hasRoutedRpc && hasRemoteCatalog && hasRouteHostFrame
            ) {
                return@useLines
            }
        }
    }
    return hasSettings && hasMediaStudio && hasDiskCache &&
        hasDeviceStream && hasLiveVoiceV2 && hasRoutedRpc && hasRemoteCatalog && hasRouteHostFrame
}

// Every Wave 20-R UniFFI export (63), named by its generated scaffolding symbol
// (`uniffi_goat2_client_ffi_fn_<marker>`): unique even for methods such as `snapshot` or `reset`.
// Bindings that lack any of them compile `src/uniffiStub` and fail `verifyGoatNativeFfiArtifacts`.
val wave20RequiredUniFfiExports = listOf(
    // thread_control_ffi (R-20A/B, 20)
    "constructor_modelswitchguardhandle_new",
    "constructor_modelswitchguardhandle_with_timeouts",
    "method_modelswitchguardhandle_begin_switch",
    "method_modelswitchguardhandle_confirm_switch",
    "method_modelswitchguardhandle_fail_switch",
    "method_modelswitchguardhandle_reconcile_snapshot",
    "method_modelswitchguardhandle_pending_switch",
    "method_modelswitchguardhandle_effective_selection_json",
    "method_modelswitchguardhandle_clear_thread",
    "method_modelswitchguardhandle_clear_all",
    "constructor_threadcontrolfoldprojectorhandle_new",
    "method_threadcontrolfoldprojectorhandle_apply_checkpoint_fold_json",
    "method_threadcontrolfoldprojectorhandle_apply_card_overlay_json",
    "method_threadcontrolfoldprojectorhandle_apply_event_json",
    "method_threadcontrolfoldprojectorhandle_apply_events_json",
    "method_threadcontrolfoldprojectorhandle_snapshot",
    "method_threadcontrolfoldprojectorhandle_reset",
    "func_model_switch_plan",
    "func_sanitize_model_options",
    "func_project_thread_control_fold",
    // composer_subagent_ffi (R-20C/D, 24)
    "func_classify_thread_child",
    "func_fold_nested_thread_tree",
    "func_summarize_mixed_fold",
    "func_summarize_mixed_fold_with_host_counts",
    "func_collect_turn_thread_targets",
    "func_kept_turn_thread_result_place",
    "func_lookup_turn_thread_card_place",
    "func_composer_detect_canonical_trigger",
    "func_composer_is_cursor_in_markdown_code",
    "func_composer_is_currency_amount",
    "func_composer_parse_mention_query",
    "func_composer_should_fetch_computer_use_targets",
    "func_composer_bare_at_categories",
    "func_composer_replace_canonical_trigger",
    "func_composer_serialize_file_link",
    "func_composer_score_trigger_text",
    "func_composer_build_slash_menu",
    "func_composer_route_slash_command",
    "func_composer_canonical_capability_uri",
    "func_composer_expand_capability_chips",
    "func_composer_prepare_message_for_send",
    "func_composer_extract_goat_context_for_display",
    "func_composer_collapse_goat_context_for_draft",
    "func_composer_strip_goat_context_envelope",
    // usage_omitted_ffi (R-20E/F, 19)
    "func_usage_collapse_limit_peers",
    "func_usage_parse_omitted_machines_json",
    "func_usage_format_omitted_machines_notice",
    "func_usage_parse_scoped_fleet_payload",
    "func_usage_parse_peer_scoped_payload",
    "func_usage_aggregate_fleet_with_collapse",
    "func_deferred_parse_folded_turn_ranges_json",
    "func_deferred_resolve_turn_range",
    "func_deferred_plan_read_page",
    "func_deferred_plan_next_read_page",
    "func_deferred_merge_paginated_turn_lines_json",
    "func_omitted_is_summarized_input_json",
    "func_omitted_parse_turn_item_summary_json",
    "func_omitted_parse_get_turn_item_response_json",
    "func_turn_diff_parse_stat_json",
    "func_turn_diff_collect_stats_from_page_json",
    "func_file_change_inline_diff_line_count",
    "func_file_change_extract_file_patch",
    "func_file_change_parse_inline_diff_json",
)
// Every export Wave 21-R (#7025) added. The app calls only sanitize_assistant_reply so far, but its adapters use types that
// changed with them, so older bindings do not compile and an older library does not match.
val wave21RequiredUniFfiExports = listOf(
    "constructor_artifactstorehandle_open_with_shell_cache",
    "constructor_botsessionstorehandle_open_with_shell_cache",
    "func_apply_pull_request_filter_change",
    "func_approval_mesh_join_approve_v1_transcript",
    "func_approval_phone_bind_pair_v1_transcript",
    "func_approval_phone_bind_session_v1_transcript",
    "func_approval_temp_web_grant_v1_transcript",
    "func_classify_approval_qr_payload",
    "func_composer_rank_slash_menu",
    "func_composer_rank_trigger_candidates",
    "func_composer_score_trigger_fields",
    "func_composer_serialize_app_link",
    "func_composer_serialize_thread_link",
    "func_git_action_gates",
    "func_git_action_needs_default_branch_confirmation",
    "func_note_canonical_path",
    "func_note_classify_write_reply",
    "func_note_file_path",
    "func_parse_issue_link",
    "func_parse_pull_request_link",
    "func_parse_pull_request_query",
    "func_parse_pull_request_search_text",
    "func_pull_request_action_gates",
    "func_pull_request_menu_filters",
    "func_resolve_pull_request_author",
    "func_resolve_pull_request_merge_method",
    "func_rollup_pull_request_checks",
    "func_sanitize_assistant_reply",
    "func_should_offer_allow_replay_gap",
    "func_strip_leading_no_reply_echo",
    "func_summarize_mixed_fold_with_unfolded",
    "func_usage_format_widget_timestamp",
    "func_usage_parse_direct_machine_payload",
    "func_usage_project_widget_summary_in_zone_json",
    "func_wire_project_usage_limit_recovery",
    "func_wire_resolve_thread_card_status_json",
    "method_artifactstorehandle_attach_shell_cache",
    "method_artifactstorehandle_cache_status",
    "method_artifactstorehandle_read_detail_through",
    "method_artifactstorehandle_read_list_through",
    "method_artifactstorehandle_read_text_through",
    "method_artifactstorehandle_reopen_environment",
    "method_artifactstorehandle_retire_environment",
    "method_botsessionstorehandle_apply_bot_outbox_event_json",
    "method_botsessionstorehandle_clear_bot_outbox",
    "method_botsessionstorehandle_project_bot_outbox",
    "method_botsessionstorehandle_reopen_bot_outbox",
    "method_diffreadstorehandle_load_unified_diff_truncated",
    "method_modelswitchguardhandle_effective_config",
    "method_modelswitchguardhandle_expire_switch",
    "method_notesstorehandle_build_hub_note_request",
    "method_notesstorehandle_clear_host_catalog",
    "method_notesstorehandle_clear_host_in_flight",
    "method_notesstorehandle_clear_host_outbox",
    "method_notesstorehandle_clear_in_flight",
    "method_usageandqueueopshandle_widget_summary_in_zone_json",
)
// The Wave 22-R exports (#7043) the adapters call: the cache clear, and holding a message nobody confirmed.
val wave22RequiredUniFfiExports = listOf(
    "method_nativeclienthandle_machine_cache_sizes",
    "method_nativeclienthandle_clear_machine_cache",
    "method_nativeclienthandle_clear_all_caches",
    "method_nativeclienthandle_card_sync_restarted",
    "method_composeroutboxhandle_set_hold_uncertain_outbox_messages",
    "method_composeroutboxhandle_resend_uncertain_outbox_entry",
    "method_pentransportmanager_clear_direct_addrs",
)
// #7061 added this export together with a field of FfiRemoteCommandGateFlags that the adapters pass on.
val remoteBranchingRequiredUniFfiExports = listOf("func_wire_method_supports_remote_machine_with_gates")
// The 3D bot face (#7149, bot_face_ffi).
val botFaceRequiredUniFfiExports = listOf(
    "constructor_botfaceengine_new",
    "method_botfaceengine_advance",
    "method_botfaceengine_drag_by",
    "method_botfaceengine_drag_end",
    "method_botfaceengine_drag_start",
    "method_botfaceengine_frame",
    "method_botfaceengine_look_at",
    "method_botfaceengine_play",
    "method_botfaceengine_set_size",
    "method_botfaceengine_set_state",
    "method_botfaceengine_step",
    "method_botfaceengine_tap",
    "func_bot_face_advance_state",
    "func_bot_face_reading_until",
    "func_bot_face_rest",
    "func_bot_face_size_rule",
)
// Bot colors, the Bots tab and Connect apps (#7168, #7170).
val botRosterRequiredUniFfiExports = listOf(
    "func_bot_color_palette",
    "func_resolve_bot_color",
    "func_project_connect_apps_json",
    "method_botsessionstorehandle_change_roster_pin",
    "method_botsessionstorehandle_list_bot_rooms",
    "method_botsessionstorehandle_project_roster_view",
)
// Messages between threads and typed bot addresses (#7173, cross_thread_ffi).
val crossThreadRequiredUniFfiExports = listOf(
    "constructor_feedthreadtitleindexhandle_new",
    "method_feedthreadtitleindexhandle_title_of",
    "func_collect_cross_thread_targets",
    "func_read_typed_bot_address",
    "func_find_addressed_bot",
    "func_korean_address",
    "func_format_bot_handle",
    "func_bot_mention_aliases",
    "func_bot_chat_context_record",
    "func_bot_recipient_context_record",
)
// The Inbox of every paired computer (#7169, inbox_requests_ffi).
val inboxRequiredUniFfiExports = listOf(
    "constructor_inboxfleethandle_new",
    "method_inboxfleethandle_answer_target",
    "method_inboxfleethandle_apply_list",
    "method_inboxfleethandle_find",
    "method_inboxfleethandle_remove_computer",
    "method_inboxfleethandle_rows",
    "method_inboxfleethandle_set_computers",
    "func_inbox_action_command",
    "func_inbox_answer_failure",
    "func_inbox_available_actions",
    "func_inbox_match_request",
    "func_inbox_open_requests",
    "func_inbox_request_state_new",
    "func_inbox_request_transition",
)
// Context records and links of the composers (composer_subagent_ffi/context_wire.rs). The codec is only in Rust.
val composerContextRequiredUniFfiExports = listOf(
    "func_composer_closed_code_ranges",
    "func_composer_context_mention_id",
    "func_composer_decode_context_records",
    "func_composer_encode_context_records",
    "func_composer_format_context_reference",
    "func_composer_link_plain_mentions",
    "func_composer_serialize_tab_link",
)
// Cloud agents of a paired computer (cloud_agents ffi).
val cloudAgentsRequiredUniFfiExports = listOf(
    "func_cloud_agent_request_json",
    "func_cloud_agents_available_json",
    "func_cloud_agents_cost_limit_cents",
    "func_cloud_agents_refresh_settles",
    "func_cloud_agents_start_retry",
    "func_cloud_agents_step_outcome",
    "func_cloud_start_form_json",
    "func_cloud_start_request_json",
    "func_project_cloud_agents_json",
    "func_project_cloud_preflight_json",
)
// Workflow runs and the running work of a thread (workflows_ffi).
val workflowRequiredUniFfiExports = listOf(
    "func_workflow_item_view_json",
    "constructor_liveworkhandle_new",
    "method_liveworkhandle_subscribed",
    "method_liveworkhandle_apply_frame_json",
    "method_liveworkhandle_items",
    "method_liveworkhandle_hidden_count",
)
// Groups of threads and external jobs (thread_groups_ffi, external_jobs_ffi).
val threadGroupsRequiredUniFfiExports = listOf(
    "func_group_summary_parts",
    "func_initial_cards_page_json",
    "func_group_page_json",
    "func_sheet_page_sub_id",
    "func_mark_group_read_params_json",
    "func_external_job_detail_params_json",
    "func_past_jobs_params_json",
    "func_parse_job_list_json",
    "constructor_threadgroupshandle_new",
    "method_threadgroupshandle_apply_frame_json",
    "method_threadgroupshandle_clear_machine",
    "method_threadgroupshandle_clear",
    "method_threadgroupshandle_is_known",
    "method_threadgroupshandle_thread_groups",
    "constructor_groupsheethandle_new",
    "method_groupsheethandle_view",
    "method_groupsheethandle_begin_load",
    "method_groupsheethandle_finish_load",
    "method_groupsheethandle_fail_load",
    "method_groupsheethandle_upsert",
    "method_groupsheethandle_remove",
    "constructor_externaljobshandle_new",
    "method_externaljobshandle_set_supported",
    "method_externaljobshandle_is_supported",
    "method_externaljobshandle_apply_frame_json",
    "method_externaljobshandle_disconnected",
    "method_externaljobshandle_active",
    "method_externaljobshandle_past_total",
    "method_externaljobshandle_place",
    "constructor_jobsheethandle_new",
    "method_jobsheethandle_view",
    "method_jobsheethandle_begin_refresh",
    "method_jobsheethandle_begin_more",
    "method_jobsheethandle_finish_load_json",
    "method_jobsheethandle_fail_load",
)
// The keys and the pinch of the terminal (terminal_ergonomics ffi).
val terminalErgonomicsRequiredUniFfiExports = listOf("func_terminal_key_bar", "func_terminal_pinch_font_size")
// Quoted replies (quoted_reply_ffi).
val quotedReplyRequiredUniFfiExports = listOf(
    "func_quoted_reply_excerpt",
    "func_quoted_reply_split_legacy",
    "func_quoted_reply_fallback_text",
    "func_quoted_reply_is_command",
    "func_quoted_reply_from_json",
    "func_quoted_reply_to_json",
)
// The artifact cards of a bot chat (reply_artifacts_ffi).
val replyArtifactsRequiredUniFfiExports = listOf("func_place_reply_artifacts")
// Which side chat "Open side chat" goes back to (side_chats_ffi).
val sideChatsRequiredUniFfiExports = listOf(
    "func_is_empty_side_chat_page",
    "func_resume_side_chat",
    "func_side_chat_page_json",
)
// The approval link and web origin checks (approval_qr ffi).
val approvalLinkRequiredUniFfiExports = listOf("func_is_blocked_approval_deep_link", "func_approval_temp_web_origin_refusal")
// The two zones of the skill menus and the recent picks (skill_types ffi). composer_rank_slash_menu takes the same skills.
val skillRankingRequiredUniFfiExports = listOf(
    "func_composer_rank_skill_menu",
    "func_composer_rank_recent_mentions",
    "func_composer_record_mention_pick",
)
// Agent approvals & human_approval/1 projection (agent_approvals ffi).
val agentApprovalsRequiredUniFfiExports = listOf(
    "func_project_agent_approvals_json",
    "func_project_human_approval_card_json",
)
// Reads that wait for their computers (thread_reads_ffi).
val threadReadsRequiredUniFfiExports = listOf(
    "constructor_readqueuehandle_new",
    "method_readqueuehandle_finish",
    "method_readqueuehandle_forget",
    "method_readqueuehandle_forget_host",
    "method_readqueuehandle_host_gone",
    "method_readqueuehandle_host_ready",
    "method_readqueuehandle_machine_back",
    "method_readqueuehandle_machine_heard",
    "method_readqueuehandle_next_commands",
    "method_readqueuehandle_note",
    "method_readqueuehandle_routes",
    "method_readqueuehandle_save",
    "method_readqueuehandle_waiting",
    "func_threads_show_unread",
)
// The Threads list (partition_ffi, bot_visibility_ffi). Its rules are only in Rust.
val threadListRequiredUniFfiExports = listOf(
    "func_thread_list_v2_partition",
    "func_bot_visibility_hidden_thread_ids",
    "func_bot_visibility_known_session_keys",
    "func_bot_visibility_running_coding_threads",
    "func_bots_fold_hold_note",
)
val requiredUniFfiExports = wave20RequiredUniFfiExports + wave21RequiredUniFfiExports + wave22RequiredUniFfiExports +
    remoteBranchingRequiredUniFfiExports + botFaceRequiredUniFfiExports + crossThreadRequiredUniFfiExports + composerContextRequiredUniFfiExports +
    inboxRequiredUniFfiExports + botRosterRequiredUniFfiExports + cloudAgentsRequiredUniFfiExports + threadGroupsRequiredUniFfiExports +
    terminalErgonomicsRequiredUniFfiExports + approvalLinkRequiredUniFfiExports + quotedReplyRequiredUniFfiExports +
    replyArtifactsRequiredUniFfiExports + skillRankingRequiredUniFfiExports + workflowRequiredUniFfiExports + agentApprovalsRequiredUniFfiExports +
    sideChatsRequiredUniFfiExports + threadReadsRequiredUniFfiExports + threadListRequiredUniFfiExports
val wave20UniFfiSymbolRegex = Regex("""uniffi_goat2_client_ffi_fn_((?:func|method|constructor)_\w+)""")
// The link rules of the supervisor and client-ping/1. Not required: bindings without them compile `src/linkHealthStub`.
val linkHealthUniFfiExports = listOf(
    "method_supervisorhandle_set_foreground_keepalive_enabled",
    "method_supervisorhandle_set_parallel_replacement_enabled",
    "method_supervisorhandle_on_foreground_wake",
    "method_supervisorhandle_on_network_path_change",
    "method_supervisorhandle_on_inbound_progress",
    "method_supervisorhandle_on_keepalive_pong",
    "method_supervisorhandle_set_host_syncing",
    "method_supervisorhandle_link_health",
    "method_supervisorhandle_next_deadline_ms",
    "method_pentransportmanager_socket_link_health",
    "method_pentransportmanager_offer_transport_capabilities_with_ping",
    "method_pentransportmanager_is_client_ping_granted",
    "method_pentransportmanager_send_client_ping",
    "func_pen_retire_stale_tunnels",
)
fun missingWave20UniFfiExports(file: File?, required: List<String> = requiredUniFfiExports): List<String> {
    if (file == null || !file.isFile) return required
    val missing = required.toMutableSet()
    file.useLines { lines ->
        for (line in lines) {
            if (missing.isEmpty()) return@useLines
            wave20UniFfiSymbolRegex.findAll(line).forEach { missing.remove(it.groupValues[1]) }
        }
    }
    return missing.toList()
}
val missingWave20StandaloneExports = missingWave20UniFfiExports(standaloneBindingsFile)
val hasWave2StandaloneUniFfiBindings = hasStandaloneUniFfiBindings &&
    hasWave2AndWave3UniFfiExports(standaloneBindingsFile) &&
    missingWave20StandaloneExports.isEmpty()

// Emulator + physical device ABI matrix: `x86_64` is required for the `goat-dev` Android
// emulator alongside `arm64-v8a` for physical devices.
val configuredNativeAbis = readConfigValue("goatPenRsAbis", "GOAT_PEN_RS_ANDROID_ABIS")
    ?.split(",")
    ?.map { it.trim() }
    ?.filter { it.isNotEmpty() }
val defaultRequiredNativeAbis = listOf("arm64-v8a", "x86_64")
val requiredNativeAbis = configuredNativeAbis?.takeIf { it.isNotEmpty() }
    ?: defaultRequiredNativeAbis

// The retired RN Dev client (tag archive-rn-mobile-legacy-20261223, expo-template-bare-minimum@58.0.40) signed debug APKs with its own
// `android/app/debug.keystore` (alias `androiddebugkey`, SHA-1 5E:8F:16:06:2E:A3:CD:2C:4A:0D:54:78:76:BA:A6:F3:8C:AB:F6:25`),
// NOT the machine-local `~/.android/debug.keystore` used by AGP's default debug signingConfig.
// Installing `devCutoverDebug` over RN Dev (`si.goat.goat2.mobile.dev`) via `adb install -r` requires
// matching that keystore, otherwise Android refuses the upgrade with INSTALL_FAILED_UPDATE_INCOMPATIBLE.
val explicitDevCutoverKeystorePath = readConfigValue(
    "goatAndroidDevCutoverKeystoreFile",
    "GOAT_ANDROID_DEV_CUTOVER_KEYSTORE_FILE",
)
val devCutoverDebugKeystoreFile: File? = explicitDevCutoverKeystorePath?.let { File(it) }
val devCutoverDebugKeystorePassword = readConfigValue(
    "goatAndroidDevCutoverKeystorePassword",
    "GOAT_ANDROID_DEV_CUTOVER_KEYSTORE_PASSWORD",
) ?: "android"
val devCutoverDebugKeyAlias = readConfigValue(
    "goatAndroidDevCutoverKeyAlias",
    "GOAT_ANDROID_DEV_CUTOVER_KEY_ALIAS",
) ?: "androiddebugkey"
val devCutoverDebugKeyPassword = readConfigValue(
    "goatAndroidDevCutoverKeyPassword",
    "GOAT_ANDROID_DEV_CUTOVER_KEY_PASSWORD",
) ?: "android"

/** Whether this build compiles the bindings of the Rust library (src/uniffiDirect) and so can run what is only in Rust. */
var hasRustLibrary = false

android {
    namespace = "si.goat.mobile"
    compileSdk = 36
    ndkVersion = rootProject.extra["ndkVersion"] as String

    defaultConfig {
        applicationId = "si.goat.goat2.native"
        minSdk = 24
        targetSdk = 36
        versionCode = configuredVersionCode
        versionName = configuredVersionName

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        vectorDrawables {
            useSupportLibrary = true
        }
        if (!configuredNativeAbis.isNullOrEmpty()) {
            ndk {
                abiFilters += configuredNativeAbis
            }
        }
    }

    val hasSharedPenCoreModule = rootProject.findProject(":goat-pen-core") != null
    val sharedPenCoreBindingsFile = if (hasSharedPenCoreModule) {
        // Mirror `native/android/libs/goat-pen-core/build.gradle.kts`: that module resolves
        // UniFFI Kotlin bindings strictly from `-PgoatPenRsBindingsDir` or `android/bindings`
        // (never env vars and never `generated/`). Matching its exact lookup avoids flipping
        // `:app` to `uniffiDirect` when `:goat-pen-core` compiled zero UniFFI classes.
        val sharedBindingsDir = providers.gradleProperty("goatPenRsBindingsDir").orNull
            ?.takeIf { it.isNotBlank() }
            ?.let { File(it) }
            ?: goatPenRsModuleDir?.let { File(it, "android/bindings") }
        sharedBindingsDir
            ?.let { File(it, "expo/modules/goatpenrs/core/goat_client_core.kt") }
            ?.takeIf { it.isFile }
    } else {
        null
    }
    val hasWave2SharedUniFfiBindings = hasWave2AndWave3UniFfiExports(sharedPenCoreBindingsFile) &&
        missingWave20UniFfiExports(sharedPenCoreBindingsFile).isEmpty()
    val useDirectUniFfiBindings = if (hasSharedPenCoreModule) {
        hasWave2SharedUniFfiBindings
    } else {
        hasWave2StandaloneUniFfiBindings
    }
    hasRustLibrary = useDirectUniFfiBindings

    sourceSets {
        getByName("main") {
            // Gate standalone UniFFI sources on `:goat-pen-core` absence so `:app` and
            // `:goat-pen-core` never compile duplicate `expo.modules.goatpenrs.core.*` classes.
            if (!hasSharedPenCoreModule) {
                if (hasStandaloneUniFfiBindings) {
                    java.srcDir(configuredBindingsDir!!)
                }
                if (configuredJniLibsDir != null && configuredJniLibsDir.isDirectory) {
                    jniLibs.srcDir(configuredJniLibsDir)
                }
            }
            // Compile-time Wave-2 UniFFI activation (zero reflection, 100% R8-safe):
            // compiles direct `expo.modules.goatpenrs.core.*` bindings whenever Wave-2 UniFFI
            // sources are linked (all signed releases & Wave-2 native builds), and compiles the
            // no-op stub seam only when Wave-2 UniFFI bindings are absent (headless CI or pre-Wave-2
            // Rust trees prior to PR #6888).
            java.srcDir(if (useDirectUniFfiBindings) "src/uniffiDirect/java" else "src/uniffiStub/java")
            val linkBindingsFile = if (hasSharedPenCoreModule) sharedPenCoreBindingsFile else standaloneBindingsFile
            val hasLinkHealthBindings = missingWave20UniFfiExports(linkBindingsFile, linkHealthUniFfiExports).isEmpty()
            java.srcDir(if (hasLinkHealthBindings) "src/linkHealthDirect/java" else "src/linkHealthStub/java")
            // The Kotlin stand-ins for the shared Rust rules ship only in builds without the library.
            if (!useDirectUniFfiBindings) java.srcDir("src/coreStandIn/java")
            // Compile-time Firebase token provider seam (zero reflection, 100% R8-safe).
            java.srcDir(if (useDirectFirebaseMessaging) "src/firebaseDirect/java" else "src/firebaseStub/java")
        }
    }

    // A build with the library keeps the stand-ins for its unit tests, which run without it.
    if (useDirectUniFfiBindings) {
        sourceSets.getByName("test").java.srcDir("src/coreStandIn/java")
    }

    // Play App Signing / Beta keystore continuity: release signing is supplied exclusively via
    // Gradle properties or CI environment variables (never committed). Without them, release builds
    // remain unsigned rather than silently signing with a debug key.
    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = File(releaseKeystorePath!!)
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
        if (devCutoverDebugKeystoreFile != null) {
            create("devCutoverDebug") {
                storeFile = devCutoverDebugKeystoreFile
                storePassword = devCutoverDebugKeystorePassword
                keyAlias = devCutoverDebugKeyAlias
                keyPassword = devCutoverDebugKeyPassword
            }
        }
    }

    flavorDimensions += "channel"
    productFlavors {
        // Side-by-side preview app (M2-M4): installs alongside RN si.goat.goat2.mobile
        // while targeting PenChannel.RELEASE (production relay infrastructure).
        create("preview") {
            dimension = "channel"
            isDefault = true
            applicationId = "si.goat.goat2.native"
            manifestPlaceholders["appName"] = "GOAT2"
            manifestPlaceholders["appScheme"] = "goat2-native"
            manifestPlaceholders["rnAppScheme"] = "goat2-preview"
            // The same schemes for code: link parsing and the pairing helper text read them.
            buildConfigField("String", "APP_SCHEME", "\"goat2-native\"")
            buildConfigField("String", "RN_APP_SCHEME", "\"goat2-preview\"")
            buildConfigField("String", "GOAT_PEN_CHANNEL", "\"release\"")
            buildConfigField("String", "GOAT_APP_CHANNEL", "\"preview\"")
        }

        // Local development flavor: targets PenChannel.DEV.
        create("dev") {
            dimension = "channel"
            applicationId = "si.goat.goat2.native.dev"
            manifestPlaceholders["appName"] = "GOAT 2 Native Dev"
            manifestPlaceholders["appScheme"] = "goat2-native-dev"
            manifestPlaceholders["rnAppScheme"] = "goat2-dev"
            // The same schemes for code: link parsing and the pairing helper text read them.
            buildConfigField("String", "APP_SCHEME", "\"goat2-native-dev\"")
            buildConfigField("String", "RN_APP_SCHEME", "\"goat2-dev\"")
            buildConfigField("String", "GOAT_PEN_CHANNEL", "\"dev\"")
            buildConfigField("String", "GOAT_APP_CHANNEL", "\"dev\"")
        }

        // Dev cutover flavor: matches RN apps/mobile development identity (`si.goat.goat2.mobile.dev`,
        // scheme `goat2-dev`, PenChannel.DEV) so installing over RN Dev preserves SharedPreferences
        // (`SecureStore.xml`) and `noBackupFilesDir/goat-conversation-cache`.
        create("devCutover") {
            dimension = "channel"
            applicationId = "si.goat.goat2.mobile.dev"
            manifestPlaceholders["appName"] = "GOAT 2 Dev"
            manifestPlaceholders["appScheme"] = "goat2-dev"
            manifestPlaceholders["rnAppScheme"] = "goat2-dev"
            // The same schemes for code (RN development identity, mobileAppIdentity.ts:21-27).
            buildConfigField("String", "APP_SCHEME", "\"goat2-dev\"")
            buildConfigField("String", "RN_APP_SCHEME", "\"goat2-dev\"")
            buildConfigField("String", "GOAT_PEN_CHANNEL", "\"dev\"")
            buildConfigField("String", "GOAT_APP_CHANNEL", "\"devCutover\"")
        }

        // M5 cutover flavor: assumes si.goat.goat2.mobile in place with Play App Signing continuity.
        create("production") {
            dimension = "channel"
            applicationId = "si.goat.goat2.mobile"
            manifestPlaceholders["appName"] = "GOAT2"
            manifestPlaceholders["appScheme"] = "goat2"
            manifestPlaceholders["rnAppScheme"] = "goat2"
            // The same schemes for code: link parsing and the pairing helper text read them.
            buildConfigField("String", "APP_SCHEME", "\"goat2\"")
            buildConfigField("String", "RN_APP_SCHEME", "\"goat2\"")
            buildConfigField("String", "GOAT_PEN_CHANNEL", "\"release\"")
            buildConfigField("String", "GOAT_APP_CHANNEL", "\"production\"")
        }
    }

    // The string resources Firebase reads at launch, and the messaging service, only where the app exists in Firebase.
    productFlavors.forEach { flavor ->
        val firebase = firebaseApps[flavor.applicationId]
        flavor.manifestPlaceholders["firebaseMessagingEnabled"] = (firebase != null).toString()
        if (firebase != null) {
            flavor.resValue("string", "google_app_id", firebase.appId)
            flavor.resValue("string", "google_api_key", firebase.apiKey)
            flavor.resValue("string", "gcm_defaultSenderId", firebase.senderId)
            flavor.resValue("string", "project_id", firebase.projectId)
            firebase.storageBucket?.let { flavor.resValue("string", "google_storage_bucket", it) }
        }
    }

    buildTypes {
        debug {
            isMinifyEnabled = false
            isShrinkResources = false
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    packaging {
        // Required for Android 15+ 16 KB ELF page-size alignment of uncompressed .so libraries
        // (libgoat2_client_ffi.so, libjnidispatch.so, libghostty-vt, libgoat_highlights).
        // Native C/Rust .so targets linked into this app must pass -Wl,-z,max-page-size=16384.
        jniLibs {
            useLegacyPackaging = false
        }
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }

    testOptions {
        unitTests {
            isIncludeAndroidResources = true
        }
    }
}

val composeStabilityConfigFile = layout.buildDirectory.file("generated/compose/stability-config.conf")
val composeStabilityConfigText = """
    |// Immutable JDK & Android types passed through Compose state models.
    |java.time.Instant
    |java.time.LocalDate
    |java.time.LocalTime
    |java.time.LocalDateTime
    |java.time.OffsetDateTime
    |java.time.ZonedDateTime
    |java.time.ZoneId
    |java.time.Duration
    |java.util.UUID
    |android.net.Uri
    |
""".trimMargin()

val generateComposeStabilityConfig = tasks.register("generateComposeStabilityConfig") {
    group = "build"
    description = "Generates Compose compiler stability configuration for immutable JDK and Android value types."
    inputs.property("stabilityConfig", composeStabilityConfigText)
    outputs.file(composeStabilityConfigFile)
    doLast {
        val out = composeStabilityConfigFile.get().asFile
        out.parentFile.mkdirs()
        out.writeText(composeStabilityConfigText)
    }
}

composeCompiler {
    stabilityConfigurationFiles.add(
        generateComposeStabilityConfig.flatMap { composeStabilityConfigFile },
    )
}

tasks.withType<org.jetbrains.kotlin.gradle.tasks.KotlinCompile>().configureEach {
    dependsOn(generateComposeStabilityConfig)
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.core.splashscreen)
    implementation(libs.androidx.profileinstaller)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.process)
    implementation(libs.androidx.navigation.compose)
    implementation(libs.androidx.security.crypto)
    implementation(libs.androidx.biometric)
    // MainActivity is a FragmentActivity. Biometric alone brings fragment 1.2.5, which crashes on every permission request.
    implementation(libs.androidx.fragment)
    // Fold and hinge posture for the adaptive workspace (ui/adaptive/WindowFoldObserver.kt only).
    implementation(libs.androidx.window)
    implementation(libs.kotlinx.coroutines.android)

    // Pinned 16 KB page-aligned JNA runtime required for UniFFI Rust bindings (M1-INT).
    implementation("net.java.dev.jna:jna:${libs.versions.jna.get()}@aar")

    if (useDirectFirebaseMessaging) {
        implementation(libs.firebase.messaging)
    }

    // Terminal emulation: libghostty-vt with its canvas view (native/android/libs/goat-terminal-core).
    implementation(project(":goat-terminal-core"))

    if (includeSharedNativeLibs) {
        if (findProject(":goat-platform-core") != null) {
            implementation(project(":goat-platform-core"))
        }
        if (findProject(":goat-thread-feed-core") != null) {
            implementation(project(":goat-thread-feed-core"))
        }
        if (findProject(":goat-pen-core") != null) {
            implementation(project(":goat-pen-core"))
        }
    }

    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.foundation)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material.icons.extended)

    debugImplementation(libs.androidx.compose.ui.tooling)

    testImplementation(libs.junit)
    testImplementation(libs.robolectric)
    testImplementation(libs.androidx.test.core)
    testImplementation(libs.kotlinx.coroutines.test)
}

// Verifies standalone or shared UniFFI bindings + .so libraries (including `x86_64` for the
// `goat-dev` emulator and `arm64-v8a` for physical devices) when `-PgoatRequireNativeFfi=true`.
val requireNativeFfi = providers
    .gradleProperty("goatRequireNativeFfi")
    .map(String::toBoolean)
    .orElse(false)
    .get()

val verifyGoatNativeFfiArtifacts = tasks.register("verifyGoatNativeFfiArtifacts") {
    group = "verification"
    description = "Verifies UniFFI Kotlin bindings and libgoat2_client_ffi.so exist for all required ABIs (default: arm64-v8a, x86_64)."
    inputs.property("requiredNativeAbis", requiredNativeAbis)
    doLast {
        val missing = mutableListOf<String>()
        if (!hasStandaloneUniFfiBindings) {
            missing += "Kotlin UniFFI bindings (expo/modules/goatpenrs/core/goat_client_core.kt)"
        } else if (!hasWave2AndWave3UniFfiExports(standaloneBindingsFile)) {
            missing += "Wave-2/3/19-R UniFFI exports in goat_client_core.kt (SettingsSuiteStoreHandle / MediaStudioStoreHandle / PenMediaDiskCache / DeviceStreamSessionHandle / LiveVoiceV2TransportHandle / wireBuildRoutedRpcEnvelope / remoteCatalogLookupCardMetadata / routeHostFrameJson missing)"
        }
        if (hasStandaloneUniFfiBindings && missingWave20StandaloneExports.isNotEmpty()) {
            missing += "Wave 20-R / 21-R UniFFI exports in goat_client_core.kt (${missingWave20StandaloneExports.joinToString(" / ")} missing)"
        }
        val jniDir = configuredJniLibsDir
        for (abi in requiredNativeAbis) {
            val soFile = jniDir?.let { File(it, "$abi/libgoat2_client_ffi.so") }
            if (soFile == null || !soFile.isFile) {
                missing += "$abi/libgoat2_client_ffi.so (${soFile?.path ?: "unconfigured jniLibs dir"})"
            }
        }
        if (missing.isNotEmpty()) {
            throw GradleException(
                "app: missing native FFI artifacts: ${missing.joinToString(", ")}. " +
                    "Build them with GOAT_PEN_RS_ANDROID_ABIS=${requiredNativeAbis.joinToString(",")} " +
                    "native/goat-pen-rs/scripts/build-goat-pen-rs.sh android.",
            )
        }
    }
}

if (requireNativeFfi && rootProject.findProject(":goat-pen-core") == null) {
    tasks.matching { it.name.startsWith("assemble") || it.name.startsWith("bundle") }
        .configureEach { dependsOn(verifyGoatNativeFfiArtifacts) }
}

// A release without push looks fine until someone waits for an alert (Beta .22 shipped like that), so it stops here before
// anything is compiled. -PgoatAllowReleaseWithoutPush=true builds one without push on purpose and prints a warning.
val allowReleaseWithoutPush = providers.gradleProperty("goatAllowReleaseWithoutPush").map(String::toBoolean).orElse(false).get()
android.productFlavors.forEach { flavor ->
    val variant = flavor.name.replaceFirstChar(Char::uppercase) + "Release"
    val packageName = checkNotNull(flavor.applicationId)
    val verifyPush = tasks.register("verify${variant}Push") {
        group = "verification"
        description = "Fails when the ${flavor.name} release could not receive push notifications."
        doLast {
            val problem = firebaseProblem(packageName) ?: return@doLast
            val message = "Push: the ${flavor.name} release ($packageName) could not receive notifications: $problem"
            if (!allowReleaseWithoutPush) throw GradleException("$message To build it without push on purpose: -PgoatAllowReleaseWithoutPush=true.")
            logger.warn(message)
        }
    }
    val packaging = setOf("assemble$variant", "bundle$variant", "package$variant", "package${variant}Bundle")
    tasks.matching { it.name in packaging }.configureEach { dependsOn(verifyPush) }
    tasks.matching { it.name == "pre${variant}Build" }.configureEach { mustRunAfter(verifyPush) }
}

tasks.register("firebasePushReport") {
    group = "help"
    description = "Prints for each flavor whether this build configuration can receive push notifications."
    val lines = android.productFlavors.map { "${it.name} (${it.applicationId}): " + (firebaseProblem(checkNotNull(it.applicationId))?.let { why -> "OFF, $why" } ?: "ON") }
    doLast { lines.forEach { println(it) } }
}

// Attach the RN Dev debug keystore ONLY to the `devCutoverDebug` variant (never release, never preview/dev/production).
androidComponents {
    onVariants(selector().withFlavor("channel" to "devCutover").withBuildType("debug")) { variant ->
        if (devCutoverDebugKeystoreFile != null) {
            variant.signingConfig.setConfig(android.signingConfigs.getByName("devCutoverDebug"))
        }
    }
}

tasks.matching { it.name == "assembleDevCutoverDebug" }.configureEach {
    doFirst {
        if (explicitDevCutoverKeystorePath != null) {
            require(File(explicitDevCutoverKeystorePath).isFile) {
                "Configured devCutover keystore does not exist: $explicitDevCutoverKeystorePath"
            }
        } else if (devCutoverDebugKeystoreFile == null) {
            logger.warn(
                "devCutoverDebug is falling back to machine-local ~/.android/debug.keystore because " +
                    "goatAndroidDevCutoverKeystoreFile is unset. " +
                    "Upgrading in-place over RN Dev (si.goat.goat2.mobile.dev) requires matching RN's debug.keystore " +
                    "(SHA-1 5E:8F:16:06:2E:A3:CD:2C:4A:0D:54:78:76:BA:A6:F3:8C:AB:F6:25) or adb install -r will fail " +
                    "with INSTALL_FAILED_UPDATE_INCOMPATIBLE.",
            )
        }
    }
}

// Aggregate alias so `./gradlew :app:testDebugUnitTest` runs unit tests across every channel flavor.
tasks.register("testDebugUnitTest") {
    group = "verification"
    description = "Runs debug unit tests across preview, dev, devCutover, and production flavors."
    dependsOn(
        "testPreviewDebugUnitTest",
        "testDevDebugUnitTest",
        "testDevCutoverDebugUnitTest",
        "testProductionDebugUnitTest",
        "contactSheetPreviewDebug",
    )
}

// The headless contact sheet and other app-driving Robolectric tests under
// src/testPreviewDebug/.../contactsheet run without the Compose test rule, so they depend on Compose's
// process-wide recomposer getting frames. After other Compose tests in the same JVM it can stop getting
// them under Robolectric, and clicks no longer recompose. These tests therefore run in their own task,
// one fresh JVM per test class, and the regular preview debug unit-test task skips them.
// The shared component gallery and its semantics test (src/testPreviewDebug/.../gallery) host Compose
// the same way, so they run in that task too.
val contactSheetTestPatterns = listOf(
    "si.goat.mobile.contactsheet.*",
    "si.goat.mobile.gallery.*",
)
// Robolectric tests that drive Compose without the Compose test rule or a per-test Recomposer depend
// on Compose's process-wide AndroidUiDispatcher/Choreographer. Across 2,200+ tests spanning SDK
// 30/32/33/34/35 sandboxes in one JVM, a dropped frame or sandbox transition leaves that dispatcher
// wedged so later Compose tests never recompose. Run these classes with one JVM per class automatically
// as part of test<Variant>UnitTest (unless a CLI --tests filter targets specific tests directly).
val isolatedComposeRobolectricPatterns = listOf(
    "si.goat.mobile.Beta14HundredMachineCpuRamTest",
    "si.goat.mobile.Beta15PrBoardBotParityTest",
    "si.goat.mobile.Beta16BotsThreadsListTest",
    "si.goat.mobile.Beta17BootPerfHapticsTest",
    "si.goat.mobile.Beta17DetailP0WorktreeAutoTest",
    "si.goat.mobile.Beta17GateScriptNestedSubthreadsTest",
    "si.goat.mobile.features.bots.chat.Beta17BotChatCleanViewTest",
    "si.goat.mobile.features.richcontent.livehtml.Beta17HtmlRenderLiveFlashTest",
    "si.goat.mobile.Beta18iOSParityBoardLiveQaNestedTest",
    "si.goat.mobile.Beta19BoardHistoryUsagePtrTest",
    "si.goat.mobile.Beta19BotsDeferredFilesTest",
    "si.goat.mobile.Beta19ProdOverridesSettingsTest",
    "si.goat.mobile.Beta19SubagentVsSubthreadTest",
    "si.goat.mobile.Beta20DeadRpcsRecoveryGroupsTest",
    "si.goat.mobile.Beta20SubagentRnParityTest",
    "si.goat.mobile.Beta21BotsFullParityTest",
    "si.goat.mobile.Beta21BotsWiringTest",
    "si.goat.mobile.Beta21ComposerBannersSlashBgWorkTest",
    "si.goat.mobile.Beta21IntegratorWiringTest",
    "si.goat.mobile.Beta21LiveVoiceParityTest",
    "si.goat.mobile.Beta21NewTaskScreensTest",
    "si.goat.mobile.Beta21DarkChromeTest",
    "si.goat.mobile.Beta21PullRequestsParityTest",
    "si.goat.mobile.Beta21ThreadDetailWiringTest",
    "si.goat.mobile.Beta22BotsAndNotesTest",
    "si.goat.mobile.Beta22GhosttyTerminalTest",
    "si.goat.mobile.Beta23BotsVoiceTest",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest",
    "si.goat.mobile.Beta23MarkdownRenderTest",
    "si.goat.mobile.Beta23NewTaskPushTerminalChromeTest",
    "si.goat.mobile.Beta23Perf20HostAndCoreTest",
    "si.goat.mobile.Beta23PrPerfSettingsTest",
    "si.goat.mobile.Beta23ThreadsTopCollapseParityTest",
    "si.goat.mobile.Beta24PushNotesPairingRemoteBranchTest",
    "si.goat.mobile.Beta25IntegrationWiringTest",
    "si.goat.mobile.Beta25LiveVoiceWebRTCTest",
    "si.goat.mobile.features.devtools.diff.Beta18DiffLiveSubsWidgetVisTest",
    "si.goat.mobile.features.liveview.Beta18DevicePreviewTest",
    "si.goat.mobile.features.voiceinput.Beta18LiveVoiceV2Test",
    "si.goat.mobile.LiveTF3AndroidGoatBotParityTest",
    "si.goat.mobile.Wave12GDecisionHistoryTest",
    "si.goat.mobile.Wave12GFinalReviewUiTest",
    "si.goat.mobile.Wave12GQrApprovalLauncherUiTest",
    "si.goat.mobile.Wave12GRoundTwoCardTest",
    "si.goat.mobile.features.pairing.FirstConnectionFaceTest",
    "si.goat.mobile.features.richcontent.genui.card.GenUiCardInteractionsRobolectricTest",
    "si.goat.mobile.features.richcontent.genui.card.GenUiCardSurfaceRobolectricTest",
    "si.goat.mobile.parity4.Wave11FParity4N5203Test",
    "si.goat.mobile.parity4.Wave11FParity4N5205Test",
    "si.goat.mobile.parity6.Wave11FParity6N7403Test",
    "si.goat.mobile.parity6.Wave11FParity6N7404Test",
    "si.goat.mobile.ui.features.Wave2BSheetsComposeTest",
    "si.goat.mobile.AndroidMediaZoomAndArtifactCopyTest",
    // The Android UX batch (2026-12-26) added these Compose tests to the shared JVM, and Beta24ThreadOpenScreenTest, which waits
    // on the real clock for frames, then failed four tests there after ~95 earlier classes (never alone, never on goat2).
    "si.goat.mobile.Beta24ThreadOpenScreenTest",
    "si.goat.mobile.AndroidHitboxSafetyTest",
    "si.goat.mobile.features.threads.attach.ComposerAttachmentTapTargetsTest",
    "si.goat.mobile.features.threads.detail.ThreadActivityPillTest",
    "si.goat.mobile.features.threads.detail.ThreadSideChatsScreenTest",
)
// Tests that make the Threads list, send composer references, read a delivery or a silent reply, parse a GenUI card or a chart, or find a key in a text. Those rules are only in Rust, so in a
// build without the library (src/uniffiStub) a reference test skips and the others fail.
// This is the only place that says which these are: without the library the unit test tasks leave them out, and
// testPreviewDebugRustListUnitTest runs exactly these with it, so each of them runs in one of the two. A test that needs the list and is
// missing here fails in the run without the library and says what it needs. A name that matches no test any more fails the run with it.
// Some only open a screen with the list and do not look at it. They belong here too: the error of the missing library would reach whichever
// test runs next. A class stands here by test where its other tests fail with the library.
val rustListTestPatterns = listOf(
    "si.goat.mobile.AndroidBlindSpotCoreTest.inlineMarkdownHandlesKoreanParticleBoldItalicUnderscoreAndBareUrls",
    "si.goat.mobile.AndroidBlindSpotCoreTest.markdownParagraphImmediatelyFollowedByTableParsesTableWithAlignments",
    "si.goat.mobile.AndroidTF5AShellPushResilienceTest",
    "si.goat.mobile.AndroidTF5AWireAndCoreTest.p0_06_userNotifiedClassifiedAsAssistantOrSystemAndNeverWipesStreamingOnAck",
    "si.goat.mobile.AndroidTF5AWireAndCoreTest.p0_16_and_p1_20_phoneAlertPosterUsesAppSchemeRawThreadIdAndReadsThreadIdInOnAttention",
    "si.goat.mobile.AndroidTF5EWidgetRobolectricTest.s10_08_widgetUsesBuildConfigAppSchemeAndAllowsPreviewScheme",
    "si.goat.mobile.AndroidTF5EWireAndWave11FTest.p0_12_liveBoardWiresAllWireFramesDecodesPrincipalReceiptsActivePlanResyncAndMachine",
    "si.goat.mobile.AndroidTF5EWireAndWave11FTest.p1_15_usageCatalogUsesHostEnvironmentIdForLocalNodeIdAndSelectsQuarter90dBucket",
    "si.goat.mobile.AndroidTF5EWireAndWave11FTest.s2_01_s9_03_s9_07_s10_05_p1_15_liveCloudAndNewTaskCallsWireContracts",
    "si.goat.mobile.ApprovalFullTextSurfacesTest.aNotificationNeverAllowsALongCommand",
    "si.goat.mobile.Beta10RealPhoneFixesTest",
    "si.goat.mobile.Beta11PairingEnvHardeningTest.livePairingHost_allFivePreviouslyOmittedMethodsAreWiredEndToEnd",
    "si.goat.mobile.Beta12FastSyncAndParityTest.botThreadsAreExcludedFromPriorityThreadsSettledAndRunningCodingBotWorkFoldsAbovePriority",
    "si.goat.mobile.Beta14HundredMachineCpuRamTest",
    "si.goat.mobile.Beta14RealBugParityTest.cgateR1_p1_1_sanitizerPreservesProseMentionsAndStripsMultiBlockSingleLinesAndRoleHeaders",
    "si.goat.mobile.Beta14RealBugParityTest.cgateR1_p1_6_and_p2_3_liveMultiFrameReadAtPersistsAcrossFramesAndBotDecisionStripsRuntimeNote",
    "si.goat.mobile.Beta14RealBugParityTest.d2_feedParserEmitsRemoteReportsAndCrossThreadEnvelopesAsSystemNotUserOrDropped",
    "si.goat.mobile.Beta14RealBugParityTest.d2_remoteReportsParserAndSanitizerStripLeaksWhilePreservingFencedCodeBlocks",
    "si.goat.mobile.Beta15InboxLibraryProvidersP0Test.p0_s5_02_fcmPushSuppressesNotificationWhenAppIsInForegroundAndPostsInBackground",
    "si.goat.mobile.Beta15PrBoardBotParityTest.addendum_remoteReportAndCrossThreadResolveRealTitlesAcrossMachinesAndNavigateOnTap",
    "si.goat.mobile.Beta15PrBoardBotParityTest.d1_prWatchParserStripsBoilerplatePreservesLinksCommentsAndCodeFences",
    "si.goat.mobile.Beta15PrBoardBotParityTest.r1_p1_5_6_remoteEncodedHubIsolationAndReactiveWorkspaceTitleUpdate",
    "si.goat.mobile.Beta16ThreadsListPerfTest",
    "si.goat.mobile.Beta17ComposerBounceVideoTest.aVideoPlaysOnlyFromAPathOrTheWeb",
    "si.goat.mobile.Beta17ComposerBounceVideoTest.collectMarkdownImagesExcludesVideoEmbedsFromLightboxGallery",
    "si.goat.mobile.Beta17ComposerBounceVideoTest.composerSyncPreviewExternalIsPureAcrossAbortedFramesAndTrackersPreserveMidSendTyping",
    "si.goat.mobile.Beta17ComposerBounceVideoTest.htmlVideoScannerHandlesSelfClosingSourceAndMalformedSlashesWithoutHanging",
    "si.goat.mobile.Beta17ComposerBounceVideoTest.splitMarkdownParagraphMediaParsesMarkdownVideoHtmlVideoAndStandaloneLinks",
    "si.goat.mobile.Beta17GateScriptNestedSubthreadsTest",
    "si.goat.mobile.Beta17SilentWireCardsDiagTest",
    "si.goat.mobile.Beta18OmittedOutputsTurnCardsTest.P0-C2 and P1-C2 standing instructions split, session cleared lines, and NO_REPLY suppression",
    "si.goat.mobile.Beta18PushAuthCreditsTest.p0c1_aPushOpensThePageOfEveryRouteWithoutUrl",
    "si.goat.mobile.Beta18PushAuthCreditsTest.p0c1_extractDeepLinkParsesUrlDeepLinkRequestIdMachineIdNodeIdAndRejectsBlockedSchemes",
    "si.goat.mobile.Beta18PushAuthCreditsTest.p0c1_onPushDataPostsNonThreadBotReplyNeedsYouDecisionHandoffPrAndArtifactWithExactPendingIntents",
    "si.goat.mobile.Beta18iOSParityBoardLiveQaNestedTest.nestedSubthreadsCrossMachineOmittedEnvFoldsDepth3AndSubtractsPinnedUnfolded",
    "si.goat.mobile.Beta19BoardHistoryUsagePtrTest.s2P0_3_boardSnapshotAvoidsObserveThreadOn296MembersAndClearsStoppedRuns",
    "si.goat.mobile.Beta19ComposerTriggersW5ATest.bareAtShowsCapabilitiesAndCategoriesWithoutFetchingAppsAndShowsUnavailableReason",
    "si.goat.mobile.Beta19ComposerTriggersW5ATest.sendInputAndCreateSideChatEmitContextRecordsAndGoatContextEnvelope",
    "si.goat.mobile.Beta19FfiWire5CloudAuthPushPairingTest.pushDeepLinkAndFcmServiceDelegateToRustNormalizePushPayloadMapAcrossAllRoutes",
    "si.goat.mobile.Beta19NewTaskBotMenusW5BTest.w5p09_capabilityExpansionPlacesPrBeforeGoatContextAndPrunesDeletedStagedRecords",
    "si.goat.mobile.Beta19SubagentVsSubthreadTest",
    "si.goat.mobile.Beta20AppLinksBgSyncWidgetFoldTest.u_p0_11_httpsAllowlistedAppLinksParseAndNavigateSafely",
    "si.goat.mobile.Beta20AppLinksBgSyncWidgetFoldTest.u_p0_11_httpsAppLinkParserFailsClosedOnUntrustedHostsTraversalAndBlockedRoutes",
    "si.goat.mobile.Beta20AppLinksBgSyncWidgetFoldTest.u_p0_9_agentActivityWidgetRanksPhasesRendersRemoteViewsAndSyncsLiveUpdateNotification",
    "si.goat.mobile.Beta20FfiWire3HostFramesTest.cGateR2Regressions_botChatParityGitScopeGroupsCursorBackfillAndHasMore",
    "si.goat.mobile.Beta20FfiWire3HostFramesTest.r19C_internalDeliveryAndBotChatD3CleanViewWorkInBothRustAndHeadlessModes",
    "si.goat.mobile.Beta20LiveQaWorkingTokensTest",
    "si.goat.mobile.Beta20SubagentRnParityTest",
    "si.goat.mobile.Beta21BotsWiringTest.a24_boardHandoffOpensFromHomeAndJoinsTheWorkerAfterConfirmation",
    "si.goat.mobile.Beta21BrowserBoardConnDiagTest.boardReadAndUpdatesCarryWhereUntrustedTextCameFrom",
    "si.goat.mobile.Beta21DiffReviewP0AndFilesTest.p1_22_aProjectWithoutAThreadOpensItsMarkdownLinksToo",
    "si.goat.mobile.Beta21DiffReviewP0AndFilesTest.p1_22_markdownReadsImagesAndOpensLinksRelativeToItsOwnFolder",
    "si.goat.mobile.Beta21InboxDecisionsSearchUndoTest",
    "si.goat.mobile.Beta21NewTaskScreensTest.p155_aSavedQueuedDraftKeepsItsModelAccountAndMentions",
    "si.goat.mobile.Beta21NotesParityTest.p248_accessibilityTextOnlyReplacesPlainText",
    "si.goat.mobile.Beta21NotesParityTest.p291_attachmentImageRendersInlineThroughASignedNoteFileUrl",
    "si.goat.mobile.Beta21NotesParityTest.p291_failedImageLoadsAgainAfterAReconnect",
    "si.goat.mobile.Beta21NotesParityTest.p291_imagesSplitFromProseAndKeepVideoAndCodeAsTheyWere",
    "si.goat.mobile.Beta21PushAndTextAppearanceTest.a5_aBadEventDoesNotStopTheOthers",
    "si.goat.mobile.Beta21PushAndTextAppearanceTest.a5_computersThatSendPhoneAlertsAlertThroughThoseOnly",
    "si.goat.mobile.Beta21PushAndTextAppearanceTest.a5_eventsSeenInTheAppAreNotAnnouncedLater",
    "si.goat.mobile.Beta21PushAndTextAppearanceTest.a5_everyEventOfAnAttentionFrameBecomesItsOwnAlert",
    "si.goat.mobile.Beta21PushAndTextAppearanceTest.a5_replayedHistoryStaysQuietAfterARestart",
    "si.goat.mobile.Beta21PushAndTextAppearanceTest.p0_3_ingressPostsAPushOnceAndDismissesIt",
    "si.goat.mobile.Beta21PushAndTextAppearanceTest.p0_3_theSocketRepeatOfAPushThatArrivedIsDropped",
    "si.goat.mobile.Beta21ThreadListAndDecisionsTest",
    "si.goat.mobile.Beta22DevToolsNewTaskBoardTest.thePlanEditorReadsThePlanFromTheBoardsMachineAndSavesFromItsForm",
    "si.goat.mobile.Beta22LiveVoiceParityTest",
    "si.goat.mobile.Beta22ThreadListGroupsPacerTest",
    "si.goat.mobile.Beta22ThreadListStatusAndErrorsTest",
    "si.goat.mobile.Beta22ThreadSteerSyncBranchesTest.a04_g309_linksCarryTheTurnAndThePrompt",
    "si.goat.mobile.Beta22ToolsMediaTextSizeTablesTest.breakTagsInTableCellsBreakTheLineAndCodeKeepsThem",
    "si.goat.mobile.Beta22ToolsMediaTextSizeTablesTest.breakTagsOutsideTablesStayAsWritten",
    "si.goat.mobile.Beta23BotsVoiceTest.ux02_aSilentTurnFallsBackToThePurpose",
    "si.goat.mobile.Beta23BotsVoiceTest.ux02_silentSessionResultDoesNotHideTheAnswer",
    "si.goat.mobile.Beta23BotsVoiceTest.ux03_shortRepliesAndRepliesWithAChartOrPictureNeverFold",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.itemsReadAsMarkdownForTheUserBubble",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.jvmParserNestsBlocksAtTheirOwnSourceOffsets",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.jvmParserStaysBoundedOnDeepAndLongNesting",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.rm03_nestedListsAreListsAndNoMarkerLeaksIntoText",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.rm09_quotesHoldBlocksAndAlertsHaveAKind",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.rm17_referenceLinksResolveAndTheirDefinitionsLeaveTheText",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.rm17_referencesResolveInListsTablesAndFoldsAndLeaveOtherBracketsAlone",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.rm17_resolvingIsLinear",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.rm17_textAroundAnImageKeepsTheFirstParse",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.rm20_koreanProseBetweenPricesStaysText",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.rm24_anOrderedListCanStartAtZero",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest.rm26_aTableCopiesAsMarkdownAndCsv",
    "si.goat.mobile.Beta23MarkdownRenderTest",
    "si.goat.mobile.Beta23NewTaskPushTerminalChromeTest.aLinkThatFoundNoMachineOpensOnceOneConnects",
    "si.goat.mobile.Beta23NewTaskPushTerminalChromeTest.aTappedPushOpensTheThreadOfThePairedMachine",
    "si.goat.mobile.Beta23NewTaskPushTerminalChromeTest.aThreadOpenedBeforeItsMachineIsKnownMovesToItOnceTheMachineSaysHello",
    "si.goat.mobile.Beta23ThreadBubblesErrorsL10nTest.rm16_aBlockIsCutAtTheStartOfItsLine",
    "si.goat.mobile.Beta23ThreadBubblesErrorsL10nTest.rm16_aMessageReadsAsMarkdownAndKeepsItsTokens",
    "si.goat.mobile.Beta23ThreadBubblesErrorsL10nTest.rm16_aNumberedListWithTokensKeepsItsNumbers",
    "si.goat.mobile.Beta23ThreadBubblesErrorsL10nTest.rm16_aQuoteKeepsItsListAndTable",
    "si.goat.mobile.Beta23ThreadBubblesErrorsL10nTest.rm16_plainMarkdownAndMentionsReadRight",
    "si.goat.mobile.Beta23ThreadBubblesErrorsL10nTest.rm16_shellTextAndPricesStayAsTyped",
    "si.goat.mobile.Beta23ThreadBubblesErrorsL10nTest.rm16_textBetweenTwoRulesStays",
    "si.goat.mobile.Beta23ThreadBubblesErrorsL10nTest.ux13_childCardsNeverPreviewNoReply",
    "si.goat.mobile.Beta23ThreadBubblesErrorsL10nTest.ux13_theCardUnderAReplySaysStartedInstead",
    "si.goat.mobile.Beta23ThreadsTopCollapseParityTest",
    "si.goat.mobile.Beta24FeedPlansTest.aFollowUpWaitsInTheComposerWhileTheThreadAsksSomething",
    "si.goat.mobile.Beta24ThreadListInboxTest",
    "si.goat.mobile.Beta25A4SurfacesTest.aFailedSaveSaysWhyAndCanBeRepeated",
    "si.goat.mobile.Beta25A4SurfacesTest.aRepeatedSaveFindsWhatTheFirstOneWrote",
    "si.goat.mobile.Beta25A4SurfacesTest.aSavedVisualIsAPageOfItsOwn",
    "si.goat.mobile.Beta25A4SurfacesTest.aVisualIsSavedOnceAndThenOpens",
    "si.goat.mobile.Beta25ActiveTurnReentryTest.aMessageOpensNoLinkThatPairsOrApproves",
    "si.goat.mobile.Beta25ActiveTurnReentryTest.aMessageOpensNoWebLinkThatPairsHereEither",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.aChatVisualKeepsItsLimitAndIsNeverCut",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.aFragmentScrollsAsAPageWithGoatsStyles",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.aLongSourceOpensInPartsAndAShortOneAsBefore",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.aLostConnectionKeepsThePageOpenThatIsTooLongForTheCache",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.aPageFillsTheScreenBetweenTheBars",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.aPageGetsNoneOfGoatsStyles",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.aPageOfExactlyOneMebibyteIsShown",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.aPageOver256KibKeepsItsLastScript",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.anSvgRunsNoScriptAndIsLoadedAgainForANewTheme",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.eachStateHasItsBody",
    "si.goat.mobile.Beta25ArtifactHtml1MiBTest.nothingOfThePageComesBeforeThePolicyAndTheLockdown",
    "si.goat.mobile.Beta25BotsConnectorsInboxTest.a04_aPullRequestInABotsReplyOpensInTheApp",
    "si.goat.mobile.Beta25BotsConnectorsInboxTest.a19_aTaskSummaryReadsAsMarkdown",
    "si.goat.mobile.Beta25BotsConnectorsInboxTest.a19_anInboxQuestionReadsAsMarkdownAndItsLinksOpenInTheApp",
    "si.goat.mobile.Beta25IntegrationWiringTest.a7_anMcpAppCannotOpenPairing",
    "si.goat.mobile.Beta25IntegrationWiringTest.aWaitingMessageKeepsItsMentionAndItsKeysWhenItIsEdited",
    "si.goat.mobile.Beta25NewTaskTest.ct35_pastedAppAndThreadLinksAreSentAsRecords",
    "si.goat.mobile.Beta25ThreadDetailTest.aMentionInsertedForATitleWithBackticksOrBracketsComesBackWhole",
    "si.goat.mobile.Beta25ThreadDetailTest.onlyTheRepositoryOfAPullRequestLinkMayHoldASlash",
    "si.goat.mobile.Beta26FileDraftsTest.aCommentOnALineCarriesNoKey",
    "si.goat.mobile.Beta26FileDraftsTest.aFileWithKeysIsNeverWrittenToThePhone",
    "si.goat.mobile.Beta26SmallParityTest",
    "si.goat.mobile.Beta27BotRecipientSendTest",
    "si.goat.mobile.Beta27BotTargetTest.aPickAtTheStartIsTheRecipientAndAnywhereElseAReference",
    "si.goat.mobile.Beta27BotTargetTest.aThreadMessageThatNamesABotCarriesTheBot",
    "si.goat.mobile.Beta27CrossThreadUiTest.theBotChatKeepsOtherBotsAndNobodyElse",
    "si.goat.mobile.Beta27CrossThreadUiTest.theSharedCoreGetsTheSendingBotFromTheRosterAndTheLog",
    "si.goat.mobile.Beta27PerfUiTest.onlyTheBlockThatGrowsIsDrawnAgain",
    "si.goat.mobile.Beta29ScrollComposerStabilityTest.onlyFilesForThePersonShowInTheThread",
    "si.goat.mobile.Beta33InlineSelectionTest.aMarkIsSelectedWithoutItsSyntax",
    "si.goat.mobile.Beta33InlineSelectionTest.aTapOpensALinkAndALongPressSelectsIt",
    "si.goat.mobile.Beta33InlineSelectionTest.thePromptLinkLeavesTheNamesOfSecretsOut",
    "si.goat.mobile.Beta33IntegrationTest.aReportHasOnlyTheFieldsTheServerTakes",
    "si.goat.mobile.Beta33IntegrationTest.aReportThatWasNotSentKeepsItsWordsAndARetryIsTheSameReport",
    "si.goat.mobile.Beta33PairingAndPlayBlockersTest.anAlertWithAnUnusableRequestIdHasNoReply",
    "si.goat.mobile.Beta33ThreadHistoryGapTest.aProviderEchoKeepsTheUploaderAcrossPages",
    "si.goat.mobile.BotThreadRoutingLiveTest.aMessageThatWasSearchedForIsLookedUpInTheBotsChat",
    "si.goat.mobile.BotThreadRoutingLiveTest.aNotificationForATabOpensTheBotOnThatTab",
    "si.goat.mobile.BotThreadRoutingLiveTest.aNotificationThatStartsTheAppFollowsToTheBotsChat",
    "si.goat.mobile.BotThreadRoutingLiveTest.onlyTheScreenThatOpenedTakesTheRequest",
    "si.goat.mobile.BotThreadRoutingTest.aLinkedThreadThePersonLeftOrCoveredStays",
    "si.goat.mobile.ComposerMentionTargetsTest.aLinkWithoutAComputerNeverTakesTheComputerOfAPickedThread",
    "si.goat.mobile.ComposerMentionTargetsTest.aMessageToAnotherBotCarriesItsRecipientAndItsThreads",
    "si.goat.mobile.ComposerMentionTargetsTest.aWindowIsSentWithItsAppAndItsId",
    "si.goat.mobile.ComposerMentionTargetsTest.anOpenTabOfTheAgentIsOfferedAndSentWithItsAddress",
    "si.goat.mobile.ComposerMentionTargetsTest.onlyTheLinkOfATabSendsItAndTwoTabsStayApart",
    "si.goat.mobile.IosAndroidParitySweepUnitTest.secretScannerRedactDetectedRemovesApiKeysAndPreservesSurroundingText",
    "si.goat.mobile.LinkTapHardeningTest.aGitHubLinkNoScreenTakesOpensTheBrowser",
    "si.goat.mobile.LinkTapHardeningTest.aLinkAtTheStartOpensFromItsIconAndFromEveryLineOfIt",
    "si.goat.mobile.LinkTapHardeningTest.aLinkNoBrowserTakesSaysSo",
    "si.goat.mobile.LinkTapHardeningTest.aLinkWithFormulasAroundAndInItOpensFromItsWords",
    "si.goat.mobile.LinkTapHardeningTest.chipsOpenOnATapAndAreSelectedByALongPress",
    "si.goat.mobile.LinkTapHardeningTest.theReportedMessageOpensSelectsAndCopies",
    "si.goat.mobile.LiveTF2AndroidParityTest.p1AndP2_artifactJsonRpcErrorCodesTranslateAndFormattedThreadLinkLabelStripsBold",
    "si.goat.mobile.LiveTF3AndroidMediaLiveFoldTest",
    "si.goat.mobile.LiveTF4AndroidTermPreviewAuthPushTest.fcmPushRegistrationPresenceActiveThreadsAndNotificationDismissedAreWired",
    "si.goat.mobile.LiveTF4AndroidTermPreviewAuthPushTest.phoneAlertPosterUsesUniquePendingIntentRequestCodesPerNotification",
    "si.goat.mobile.LiveTF4AndroidTermPreviewAuthPushTest.richMarkdownInlineRespectsInlineCodeBackticksInsideEmphasisAndLinks",
    "si.goat.mobile.M3IntAndroidCutoverDialTest.cancelActivePenPairingSendsHostCancelBeforePairClose",
    "si.goat.mobile.M3IntAndroidCutoverDialTest.nativeRePairingClearsTheMissingKeyMarkSoAFailedFirstDialRetries",
    "si.goat.mobile.M3IntAndroidCutoverDialTest.newPairingKeepsTheRestoredMachinesKeyReference",
    "si.goat.mobile.M3IntAndroidCutoverDialTest.presentButBlankOrNonStringPhoneKeyRefFailsClosedAndSurvivesARewrite",
    "si.goat.mobile.M3IntAndroidE2EFixesTest.finding4_identityCachedWithoutSecretStoreAndDuplicateInviteDoesNotRedial4401",
    "si.goat.mobile.M3IntAndroidE2EFixesTest.finding4a_pingFrameTriggersImmediatePongKeepalive",
    "si.goat.mobile.M3IntAndroidE2EFixesTest.finding4b_cardChangedHostFramesPopulateAll17Threads",
    "si.goat.mobile.M3IntAndroidE2EFixesTest.finding4c_inboxHostFramePopulatesItemsAndDispatchesResolveRequest",
    "si.goat.mobile.M3IntAndroidE2EFixesTest.finding4d_threadEventBatchUnwrapsItemCompletedAndAppliesRequestResolved",
    "si.goat.mobile.M3IntAndroidE2EFixesTest.finding4e_nonRevokedDisconnectTriggersAutoReconnect",
    "si.goat.mobile.M3IntAndroidE2EFixesTest.round2_duplicateApprovalCollapsesToHostRequestIdResolvesAndClearsInbox",
    "si.goat.mobile.M3IntAndroidE2EFixesTest.round2_projectsFrameResolvesUuidProjectAndNullNeedsYouStaysIdle",
    "si.goat.mobile.M3IntAndroidRealHubTest.path1_penQrV2DecodeAndRealHubPairingOpensManagedSocket",
    "si.goat.mobile.M3IntAndroidRound4FixesTest.cutoverGatedInspectPenInviteSuspendsWhileRunningAndReturnsAddressOnceSettled",
    "si.goat.mobile.M3IntAndroidRound4FixesTest.livePairingHostInspectsStreamsSixDigitCodeAndCompletesIdentityOnPhoneHello",
    "si.goat.mobile.M3IntAndroidRound4FixesTest.mainActivityNormalizesNativeDevSchemeIntoGoatRoutePair",
    "si.goat.mobile.M3IntAndroidRound5FixesTest",
    "si.goat.mobile.M3IntAndroidRound5Session2FixesTest.n11_201_and_n11_207_googleSignInSurfacesErrorAndVerifyPenRouteRejectsWrongMachine",
    "si.goat.mobile.M3IntAndroidRound5Session2FixesTest.n11_202_composerSelectionSyncsChangeThreadAndAttachmentsWireIntoSendInput",
    "si.goat.mobile.M3IntAndroidRound5Session2FixesTest.n11_203_n11_206_n15_302_deepLinkGuardsBiometricFragmentActivityAndEmptyLibrarySections",
    "si.goat.mobile.M3IntAndroidRound5Session2FixesTest.n11_205_loadUsageSummaryPopulatesLiveWidgetSnapshotAndPreservesOfflineCache",
    "si.goat.mobile.M3IntAndroidRound5Session2FixesTest.p2_plainLineStripsHtmlTagsAndTruncatedMarkdownLinksOnCardPreviews",
    "si.goat.mobile.M3IntAndroidRound5Session2FixesTest.r1_failedReconnectIncrementsAttemptsStrictlyOncePerFailure",
    "si.goat.mobile.M3IntAndroidRound5Session2FixesTest.r2_epoch2ReconnectClearsStreamingFlagOnDisconnectRunFinishedReadPageAndIdleCard",
    "si.goat.mobile.MarkAllReadRenderTest",
    "si.goat.mobile.OfflineHostWorkingSpinnerRegressionTest",
    "si.goat.mobile.PhoneAlertDeliveryTest",
    "si.goat.mobile.PhoneAlertPresentationTest",
    "si.goat.mobile.SealedPushTest.aClearFindsAlertsUnderEitherNameOfTheComputer",
    "si.goat.mobile.SealedPushTest.aLateClearLeavesTheAlertsSentAfterIt",
    "si.goat.mobile.SealedPushTest.anAlertShowsOpensItsThreadAndIsClearedRemotely",
    "si.goat.mobile.WaveArchAndroidMig1118Test.wave2UsageQueueAdapter_normalizesProvidersComputesCountdownAndSanitizesWidget",
    "si.goat.mobile.WaveParityAndroid2Test.cgate_p1_5_receiverClearsSpinnerOnRejectionSyncsZeroBadgeAndDoesNotMutateBadgeOnBotReply",
    "si.goat.mobile.WaveParityAndroid2Test.par14_receiverDispatchesApproveDenyAndDirectReplyWithoutLaunchingUiAndSyncsBadge",
    "si.goat.mobile.WaveWireAndroid4Test.cgate_p1_2_and_p1_4_blockquoteContinuationsTaskItemsSetextHeadingsAndNestedCodeBlocks",
    "si.goat.mobile.WaveWireAndroid4Test.cgate_p1_3_and_p1_5_appDeepLinksMultiRunThreadChipsAndSoftBreakContiguity",
    "si.goat.mobile.WaveWireAndroid4Test.rs7_inlineMarkdownUsesRustRunsForCjkEmphasisLinksMathAndBlocksDangerousSchemes",
    "si.goat.mobile.WaveWireAndroid5Test.cgateR2_par04_boardResyncEpochChangeClearsOldEventsReceiptsAndHighWater",
    "si.goat.mobile.WaveWireAndroid5Test.cgate_par04_boardDiscoveryRecoversAfterTransientParseErrorOrThrow",
    "si.goat.mobile.WaveWireAndroid5Test.cgate_par04_strictMachineScopeEqualityAndResyncEpoch",
    "si.goat.mobile.WaveWireAndroid5Test.par04_liveWave11FServicesBoardWiresSubscribeUnsubscribeActionAndBoardUpdates",
    "si.goat.mobile.WaveWireAndroid5Test.rs8_and_rs9_streamKindNoReplySuppressionCaughtUpAndLatestReadUserRowId",
    "si.goat.mobile.core.persistence.SavedFirstScreenTest",
    "si.goat.mobile.core.rpc.ExternalJobsWireTest",
    "si.goat.mobile.core.rpc.ThreadPagesTest",
    "si.goat.mobile.core.rpc.ThreadsAwaitedTest",
    "si.goat.mobile.core.transport.MachinePinPairingTest",
    "si.goat.mobile.core.transport.MarkAllReadPriorityTest",
    "si.goat.mobile.crash.LargeCopyEverywhereTest.theCopyButtonOfACodeBlockWritesOnce",
    "si.goat.mobile.crash.RepeatedListEntriesTest.outcomesOfABoardPlan",
    "si.goat.mobile.crash.WebPageRendererLossTest.aLiveVisual",
    "si.goat.mobile.features.bots.chat.Beta17BotChatCleanViewTest",
    "si.goat.mobile.features.bots.chat.BotCleanChatTest",
    "si.goat.mobile.features.liveview.Beta26LiveViewTest.aClientNobodyUsesIsCollectedWithItsServices",
    "si.goat.mobile.features.liveview.Beta26LiveViewTest.theLastWindowEndsBoardWorkAndTheNextStillKnowsTabsAndStop",
    "si.goat.mobile.features.mcpapp.McpAppRouteAndLinkTest",
    "si.goat.mobile.features.richcontent.A12RnVisualParityTest.markdownAttachment_rendersPreviewSourceCapsuleSwitchAndFormattedMarkdown",
    "si.goat.mobile.features.richcontent.WaveArchAndroidMig06Test.resolveRichFenceRouteAndOpenFenceCodeDelegateToRustWave2",
    "si.goat.mobile.features.richcontent.chart.ChartJsonTest",
    "si.goat.mobile.features.richcontent.chart.NativeChartCardLogicTest.streamingSkeletonHoldsLastValidSpecAndFallsBackOnInvalidFinalJson",
    "si.goat.mobile.features.richcontent.code.CodeBlockMarkdownTest.fenceHighlightable_waitsForOpenFenceAndRespectsCharacterCap",
    "si.goat.mobile.features.richcontent.code.CodeBlockMarkdownTest.openFenceCode_requiresMatchingMarkerCharAndMinimumLengthAndEmptyTail",
    "si.goat.mobile.features.richcontent.code.CodeBlockMarkdownTest.openFenceCode_tracksUnclosedAndClosedFences",
    "si.goat.mobile.features.richcontent.code.CodeBlockMarkdownTest.streamingFenceCode_highlightsUnclosedFenceOnceMessageFinishes",
    "si.goat.mobile.features.richcontent.genui.GenUiBoundsAndEgressTest",
    "si.goat.mobile.features.richcontent.genui.GenUiConformanceTest.acceptsNullOptionalFieldsMatchingRustSerdeAndJsonSchema",
    "si.goat.mobile.features.richcontent.genui.GenUiConformanceTest.marksIncompleteStreamingJsonCleanlyWithoutThrowing",
    "si.goat.mobile.features.richcontent.genui.GenUiConformanceTest.parsesAll22NodeTypes5StateBindingsAnd8TypedIntents",
    "si.goat.mobile.features.richcontent.genui.GenUiContractRoundtripTest.omitsEmptyCollectionsAndAbsentOptionalFieldsLikeSerdeSkipSerializingIf",
    "si.goat.mobile.features.richcontent.genui.GenUiContractRoundtripTest.roundtripsAll22Nodes5BindingsAnd8IntentsCard",
    "si.goat.mobile.features.richcontent.genui.GenUiContractRoundtripTest.roundtripsGoldenGenUiCardSpecFixture",
    "si.goat.mobile.features.richcontent.genui.GenUiTrustBoundaryTest.enforcesExactUtf8ByteCapAt65536And65537WithMultibyteText",
    "si.goat.mobile.features.richcontent.genui.GenUiTrustBoundaryTest.enforcesNodeCountAt256AndRejects257",
    "si.goat.mobile.features.richcontent.genui.GenUiTrustBoundaryTest.enforcesNodeNestingDepthAt8AndRejects9AndJsonReaderDepthAt128AndRejects129",
    "si.goat.mobile.features.richcontent.genui.GenUiTrustBoundaryTest.rejectsAllForbiddenKeysInIdentifiersAndMapKeysButIgnoresThemInUnknownFields",
    "si.goat.mobile.features.richcontent.genui.GenUiTrustBoundaryTest.rejectsMalformedJsonTrailingContentNulBytesDuplicateStructFieldsNonFiniteAndLoneSurrogates",
    "si.goat.mobile.features.richcontent.genui.card.GenUiCardInteractionsRobolectricTest",
    "si.goat.mobile.features.richcontent.genui.card.GenUiCardLogicAndBudgetTest.boundsCountingThroughHostileFoldNestingWithoutThrowingAndKeepsCap",
    "si.goat.mobile.features.richcontent.genui.card.GenUiCardLogicAndBudgetTest.depthEightFoldStillCountsSpendWhileDepthNineStopsCountingAfterIt",
    "si.goat.mobile.features.richcontent.genui.card.GenUiCardSurfaceRobolectricTest",
    "si.goat.mobile.features.richcontent.livehtml.Beta17HtmlRenderLiveFlashTest.patchControllerStreamsViaJsWithoutReloadAndSuppressesDuplicatePatches",
    "si.goat.mobile.features.richcontent.livehtml.LiveVisualProtocolAndDocumentTest.navigationStaysOnAboutBlankAndOnlyATappedWebLinkLeaves",
    "si.goat.mobile.features.richcontent.livehtml.LiveVisualProtocolAndDocumentTest.theLimitsOfTheAppAreThoseOfTheCore",
    "si.goat.mobile.features.richcontent.livehtml.LiveVisualProtocolAndDocumentTest.theShellAndItsScriptsComeFromTheCore",
    "si.goat.mobile.features.richcontent.livehtml.WidgetWebViewLruPoolAndControllerTest.controllerThrottlesStreamingPatchesFlushesFinalImmediatelyAndInjectsTheChartRuntime",
    "si.goat.mobile.features.richcontent.markdown.ArtifactLinkTest.aChipWithoutWordsNeverShowsTheArtifactId",
    "si.goat.mobile.features.richcontent.markdown.ArtifactLinkTest.aMalformedLinkOpensNothingAndStaysWords",
    "si.goat.mobile.features.richcontent.markdown.ArtifactLinkTest.aThreadLabelWithTheChipMarkStaysAThreadChip",
    "si.goat.mobile.features.richcontent.markdown.ArtifactLinkTest.theChipShowsTheLinksWordsUntilThePhoneKnowsTheArtifact",
    "si.goat.mobile.features.richcontent.markdown.Beta17InlineLinkFileIconsTest.inlineCodeFilePathInsideExternalLinkDoesNotEmitNestedFileChip",
    "si.goat.mobile.features.richcontent.markdown.CodexThreadLinkTest.aBareLinkIsFoundInText",
    "si.goat.mobile.features.richcontent.markdown.CodexThreadLinkTest.onlyALinkToASessionNamesAThread",
    "si.goat.mobile.features.richcontent.markdown.DisplayMathScanTest",
    "si.goat.mobile.features.richcontent.markdown.FenceOpenerVectorsTest",
    "si.goat.mobile.features.richcontent.markdown.InlineMathSettingTest",
    "si.goat.mobile.features.richcontent.markdown.InlineMathTest.dollarsThatAreNotFormulasStayText",
    "si.goat.mobile.features.richcontent.markdown.InlineMathTest.formulasBecomePlaceholdersWithTheirTex",
    "si.goat.mobile.features.richcontent.markdown.InlineMathTest.withMathOffEveryDollarStaysText",
    "si.goat.mobile.features.richcontent.markdown.MarkdownAppLinkTest",
    "si.goat.mobile.features.richcontent.markdown.MarkdownDetailsAndTemplateTest.artifactTemplateInsideDetailsStaysInsideFoldChildren",
    "si.goat.mobile.features.richcontent.markdown.MarkdownDetailsAndTemplateTest.ignoresClosingTagInsideCodeFenceInFoldAndClosesAtEndOfParagraph",
    "si.goat.mobile.features.richcontent.markdown.MarkdownDetailsAndTemplateTest.ignoresDetailsInCodeInlineTagsAndComments",
    "si.goat.mobile.features.richcontent.markdown.MarkdownDetailsAndTemplateTest.keepsNestedFoldsInBodyHonoursOpenAttributeAndDecodesSummaryEntities",
    "si.goat.mobile.features.richcontent.markdown.MarkdownDetailsAndTemplateTest.parsesSingleLineAndMultiLineDisplayMathAndLeavesUnclosedAsParagraph",
    "si.goat.mobile.features.richcontent.markdown.MarkdownDetailsAndTemplateTest.preservesSourceOffsetsAfterLeadingBom",
    "si.goat.mobile.features.richcontent.markdown.MarkdownDetailsAndTemplateTest.splitsTopLevelDetailsFoldWithExactOffsets",
    "si.goat.mobile.features.richcontent.markdown.MarkdownDetailsAndTemplateTest.unclosedStreamingDetailsFoldsToEndOfMarkdown",
    "si.goat.mobile.features.richcontent.markdown.MarkdownFileLinksTest.inlineMarkdownGatesFileLinksOnAllowFileLinksFlag",
    "si.goat.mobile.features.richcontent.markdown.MarkdownThreadLinkTest.markdownAndBareThreadLinksAreLinksWhenTheThreadCanOpen",
    "si.goat.mobile.features.richcontent.markdown.MarkdownThreadLinkTest.threadLinksStayPlainWhenTheThreadCannotOpen",
    "si.goat.mobile.features.richcontent.markdown.RichMarkdownBlocksTest",
    "si.goat.mobile.features.richcontent.markdown.RichMarkdownGenUiBudgetRobolectricTest",
    "si.goat.mobile.features.richcontent.markdown.RichMarkdownInlineTest",
    "si.goat.mobile.features.richcontent.markdown.RichMarkdownParityRobolectricTest",
    "si.goat.mobile.features.richcontent.marks.InlineMarkTest",
    "si.goat.mobile.features.richcontent.media.AttachmentRouteParamsTest",
    "si.goat.mobile.features.richcontent.media.MediaPreviewModelsTest.parseMarkdownImages_basicAndTitles",
    "si.goat.mobile.features.richcontent.media.MediaPreviewModelsTest.parseMarkdownImages_nestedBracketsEscapesEmptyAltAndIgnoresInlineCode",
    "si.goat.mobile.features.secrets.ComposerSecretScannerTest",
    "si.goat.mobile.features.secrets.PendingComposerSecretsStoreTest.aLateTimerDoesNotKeepAValueReadable",
    "si.goat.mobile.features.secrets.PendingComposerSecretsStoreTest.aPasteNeverReachesARequestItDoesNotFit",
    "si.goat.mobile.features.secrets.PendingComposerSecretsStoreTest.aPastedKeyFillsTheOpenRequestAndIsNotSent",
    "si.goat.mobile.features.secrets.PendingComposerSecretsStoreTest.chipsLeaveNothingOfTheKeyInTheMessage",
    "si.goat.mobile.features.secrets.PendingComposerSecretsStoreTest.namesStayUniqueAndNeverContainTheKey",
    "si.goat.mobile.features.secrets.PendingComposerSecretsStoreTest.twoMinutesAwayClearsEverything",
    "si.goat.mobile.features.secrets.SecretAnswerFlowTest.theVaultSaveComesFirstAndHappensOnce",
    "si.goat.mobile.features.secrets.SecretAnswerFlowTest.vaultNamesComeFromTheLabelButNeverFromTheKey",
    "si.goat.mobile.features.secrets.SecretVaultModelsTest.referencesLeaveTheEditableText",
    "si.goat.mobile.features.secrets.SecretWiringTest.aCancelledSendThatIsAlreadySavedTakesItsKeysAlong",
    "si.goat.mobile.features.secrets.SecretWiringTest.aClearedKeyIsReportedOnce",
    "si.goat.mobile.features.secrets.SecretWiringTest.aKeyIsFoundHoweverTheKeyboardPutsItIn",
    "si.goat.mobile.features.secrets.SecretWiringTest.aKeyPastedIntoAnEditedMessageBecomesOneOfItsNames",
    "si.goat.mobile.features.secrets.SecretWiringTest.aMessageCarriesOnlyTheNameAndKeepsTheKeyUntilItIsAccepted",
    "si.goat.mobile.features.secrets.SecretWiringTest.aMessageThatComesBackTurnsItsMarkerIntoAChip",
    "si.goat.mobile.features.secrets.SecretWiringTest.aOnePasswordChipIsSentAsItsReference",
    "si.goat.mobile.features.secrets.SecretWiringTest.aPasteKeepsItsOtherWordsWhenTheKeyFillsARequest",
    "si.goat.mobile.features.secrets.SecretWiringTest.aPastedKeyNeverReachesTheMessage",
    "si.goat.mobile.features.secrets.SecretWiringTest.aSentKeyLeavesTheComposerAndCanStillAnswer",
    "si.goat.mobile.features.secrets.SecretWiringTest.commandsAreSentWordForWord",
    "si.goat.mobile.features.secrets.SecretWiringTest.ordinaryTextThatNamesAFileStaysAsItIs",
    "si.goat.mobile.features.secrets.SecretWiringTest.theNextMessageDoesNotNameTheKeysOfOneThatIsStillUploading",
    "si.goat.mobile.features.threads.launched.JobSheetTest",
    "si.goat.mobile.features.threads.launched.JobThreadsAndPastJobsTest",
    "si.goat.mobile.features.threads.list.SharedProjectSectionsTest",
    "si.goat.mobile.features.threads.list.ThreadsPriorityReadsTest",
    "si.goat.mobile.features.threads.list.ThreadsProjectViewTest",
    "si.goat.mobile.features.threads.list.ThreadsShelfTest",
    "si.goat.mobile.features.threads.list.ThreadsTerminalCloseTest",
    "si.goat.mobile.features.usage.MainActivityWidgetPublishDebugTest.mainActivityPublishesWidgetSnapshotOnLaunchWithoutOpeningUsageScreen",
    "si.goat.mobile.features.usage.SubscriptionUsageWidgetCoordinatorAndThemeTest.appScopePublisherPublishesConnectedPreviewAndUnpairedSnapshotsWithoutUsageScreen",
    "si.goat.mobile.features.usage.SubscriptionUsageWidgetTest.buildSnapshotFiltersToCodexAndClaudeAndRedactsEmails",
    "si.goat.mobile.features.usage.SubscriptionUsageWidgetTest.deepLinkSanitizerFailsClosedForUntrustedSchemesRoutesQueriesAndTraversal",
    "si.goat.mobile.features.usage.SubscriptionUsageWidgetTest.robolectricRemoteViewsRendersLiveDangerUnpairedStaleAndColdStartIntent",
    "si.goat.mobile.features.usage.UsageChartMathTest.projectUsageSeriesExcludesIncompatibleAndNoDiagnosticsEnvs",
    "si.goat.mobile.features.usage.UsageTabsAndRangesTest",
    "si.goat.mobile.navigation.GoatDeepLinkTest",
    "si.goat.mobile.parity4.Wave11FParity4N5203Test",
    "si.goat.mobile.parity4.Wave11FParity4N5205Test.deepLinkParsesDeviceKeyAndDefaultsToNull",
    "si.goat.mobile.ui.HomeTabsParityTest",
    "si.goat.mobile.ui.Wave7CCoreTabsQualityTest",
    "si.goat.mobile.ui.adaptive.shortcuts.LauncherShortcutsTest.openLauncherShortcutRoutesAllowlistedHrefsAndRejectsOthers",
    "si.goat.mobile.ui.features.thread.ThreadFenceTest",
    "si.goat.mobile.ui.features.thread.ThreadPerfE120HzTest",
    "si.goat.mobile.ui.features.thread.ThreadViewModelAndParserTest.markdownParserHandlesHeadingsBulletsParagraphsAndFencedCodeBlocks",
    "si.goat.mobile.ui.features.threads.ThreadsListPinnedTopTest",
    "si.goat.mobile.ui.features.threads.ThreadsListV2ViewModelTest",
    "si.goat.mobile.ui.features.threads.ThreadsPerfDOptimizationTest",
    "si.goat.mobile.ui.features.threads.ThreadsRowActionsViewModelTest",
    "si.goat.mobile.ui.features.threads.ThreadsSearchAndFilterPersistenceTest",
    "si.goat.mobile.ui.features.threads.ThreadsTerminalRosterAndEmptyStateTest",
    "si.goat.mobile.ui.workspace.PerfCReactivityQuiesceTest",
)
val hasCliTestFilter = gradle.startParameter.taskRequests.any { req ->
    req.args.any { it == "--tests" || it.startsWith("--tests=") }
}
val isolatedComposeUnitTestVariants = listOf("PreviewDebug", "DevDebug", "DevCutoverDebug", "ProductionDebug")

tasks.withType<Test>().configureEach {
    // 5,600+ Robolectric tests share this JVM. Each of the 31 values of instrumentedPackages loads the app's classes once more, and they
    // stay. With 2 GB the JVM did nothing but collect garbage near the end, and tests that wait in real time failed.
    maxHeapSize = "3g"
    if (name == "testPreviewDebugUnitTest") {
        contactSheetTestPatterns.forEach { filter.excludeTestsMatching(it) }
    }
    if (!hasCliTestFilter && name in isolatedComposeUnitTestVariants.map { "test${it}UnitTest" }) {
        isolatedComposeRobolectricPatterns.forEach { filter.excludeTestsMatching(it) }
    }
    // With --tests the test runs and says that it needs the library.
    if (!hasRustLibrary && !hasCliTestFilter) rustListTestPatterns.forEach { filter.excludeTestsMatching(it) }
    // The JVM loads the library by a path in JAVA_TOOL_OPTIONS (build-host-test-ffi.sh), which Gradle does not see. Without this a change
    // that is only in Rust would take the results of the last run from the build cache.
    if (hasRustLibrary) {
        inputs.files(fileTree(File(checkNotNull(configuredBindingsDir), "../lib"))).withPropertyName("rustLibrary").withPathSensitivity(PathSensitivity.NAME_ONLY)
    }
}
afterEvaluate {
    val previewDebugUnitTest = tasks.named<Test>("testPreviewDebugUnitTest")
    tasks.register<Test>("contactSheetPreviewDebug") {
        group = "verification"
        description = "Runs the headless contact sheet walk (preview debug) with one JVM per test class."
        testClassesDirs = previewDebugUnitTest.get().testClassesDirs
        classpath = previewDebugUnitTest.get().classpath
        contactSheetTestPatterns.forEach { filter.includeTestsMatching(it) }
        forkEvery = 1
        outputs.upToDateWhen { false }
    }

    // The other half of rustListTestPatterns. One JVM per class, because the library keeps its open vaults for the whole process.
    tasks.register<Test>("testPreviewDebugRustListUnitTest") {
        group = "verification"
        description = "Runs the unit tests that make the Threads list (preview debug). Needs the Rust library."
        val base = previewDebugUnitTest.get()
        dependsOn(base.taskDependencies.getDependencies(base).filterNot { it.name.endsWith("ComposeUnitTest") })
        testClassesDirs = base.testClassesDirs
        classpath = base.classpath
        systemProperties(base.systemProperties)
        jvmArgs(base.jvmArgs.orEmpty())
        maxHeapSize = "2g"
        maxParallelForks = 2
        forkEvery = 1
        rustListTestPatterns.forEach { filter.includeTestsMatching(it) }
        val ran = Collections.synchronizedSet(HashSet<String>())
        addTestListener(object : TestListener {
            override fun beforeSuite(suite: TestDescriptor) = Unit
            override fun afterSuite(suite: TestDescriptor, result: TestResult) = Unit
            override fun beforeTest(test: TestDescriptor) = Unit
            override fun afterTest(test: TestDescriptor, result: TestResult) {
                ran += test.className.orEmpty()
                ran += test.className + "." + test.name
            }
        })
        val hasLibrary = hasRustLibrary
        doFirst {
            if (!hasLibrary) throw GradleException("These tests need the Rust library. Run native/goat-pen-rs/scripts/build-host-test-ffi.sh and source target/goat-pen-rs/host-jvm/gradle.env.")
        }
        doLast {
            val gone = rustListTestPatterns.filterNot { it in ran }
            if (gone.isNotEmpty()) throw GradleException("rustListTestPatterns names tests that did not run: " + gone.joinToString())
        }
    }

    isolatedComposeUnitTestVariants.forEach { variant ->
        val baseTaskName = "test${variant}UnitTest"
        val baseTask = tasks.findByName(baseTaskName) as? Test ?: return@forEach
        val baseDeps = baseTask.taskDependencies.getDependencies(baseTask).toSet()
        val isolatedTaskName = "test${variant}ComposeUnitTest"
        val isolatedTask = tasks.register<Test>(isolatedTaskName) {
            group = "verification"
            description = "Runs Robolectric Compose tests for $variant with one fresh JVM per test class."
            dependsOn(baseDeps)
            testClassesDirs = baseTask.testClassesDirs
            classpath = baseTask.classpath
            systemProperties(baseTask.systemProperties)
            // AGP opens the java.base packages Robolectric needs here, for example to close a file from a content provider.
            jvmArgs(baseTask.jvmArgs.orEmpty())
            maxHeapSize = "1g"
            maxParallelForks = 2
            forkEvery = 1
            filter.isFailOnNoMatchingTests = false
            isolatedComposeRobolectricPatterns.forEach { filter.includeTestsMatching(it) }
        }
        if (!hasCliTestFilter) {
            baseTask.dependsOn(isolatedTask)
        }
    }
}

// Guard M5 production cutover releases against accidentally shipping default versionCode=1.
tasks.matching { it.name == "assembleProductionRelease" || it.name == "bundleProductionRelease" }
    .configureEach {
        doFirst {
            require(explicitVersionCode != null && explicitVersionCode > 1) {
                "Production release builds require an explicit monotonic goatMobileVersionCode / " +
                    "GOAT_MOBILE_BUILD_NUMBER > 1 exceeding the highest shipped RN versionCode."
            }
        }
    }

// The debug-only demo launch (src/debug/java/si/goat/mobile/DemoLaunch.kt) must leave no trace in
// release: neither the launch extra nor the preview fixtures it boots on may reach a minified APK or bundle.
val demoOnlyReleaseStrings = listOf(
    "si.goat.mobile.DEMO",
    "@android-builder",
    "Android Compose build & verification bot",
)

/** Fails when the code in an .apk (classes.dex) or .aab (base/dex/classes.dex) under [dir] names the demo launch. */
fun requireNoDemoLaunch(dir: File, extension: String) {
    val archives = dir.listFiles { file -> file.extension == extension }.orEmpty()
    require(archives.isNotEmpty()) { "No .$extension in $dir" }
    archives.forEach { archive ->
        ZipFile(archive).use { zip ->
            val dexEntries = zip.entries().asSequence()
                .filter { Regex("(.+/dex/)?classes\\d*\\.dex").matches(it.name) }
                .toList()
            require(dexEntries.isNotEmpty()) { "${archive.name} has no classes.dex" }
            dexEntries.forEach { entry ->
                val dexText = String(zip.getInputStream(entry).readBytes(), Charsets.ISO_8859_1)
                demoOnlyReleaseStrings.forEach { needle ->
                    require(!dexText.contains(needle)) {
                        "${archive.name}/${entry.name} contains the demo-only string '$needle'"
                    }
                }
            }
        }
    }
}

tasks.register("verifyPreviewReleaseExcludesDemoLaunch") {
    group = "verification"
    description = "Fails when the preview release APK carries the debug demo launch or its fixtures."
    dependsOn("assemblePreviewRelease")
    val apkDir = layout.buildDirectory.dir("outputs/apk/preview/release")
    doLast { requireNoDemoLaunch(apkDir.get().asFile, "apk") }
}

tasks.register("verifyProductionReleaseExcludesDemoLaunch") {
    group = "verification"
    description = "Fails when the Google Play bundle carries the debug demo launch or its fixtures."
    dependsOn("bundleProductionRelease")
    val bundleDir = layout.buildDirectory.dir("outputs/bundle/productionRelease")
    doLast { requireNoDemoLaunch(bundleDir.get().asFile, "aab") }
}
tasks.register("verifyProductionApkExcludesDemoLaunch") {
    group = "verification"
    description = "Fails when the production release APK carries the debug demo launch or its fixtures."
    dependsOn("assembleProductionRelease")
    val apkDir = layout.buildDirectory.dir("outputs/apk/production/release")
    doLast { requireNoDemoLaunch(apkDir.get().asFile, "apk") }
}
// Nobody has to remember it: building the bundle or the APK runs the check, and one that fails it fails the build.
tasks.matching { it.name == "bundleProductionRelease" }.configureEach { finalizedBy("verifyProductionReleaseExcludesDemoLaunch") }
tasks.matching { it.name == "assembleProductionRelease" }.configureEach { finalizedBy("verifyProductionApkExcludesDemoLaunch") }

// Hosted CI only (GitHub Actions sets CI=true). The hosted Native Android job builds the three flavors from scratch
// in one run, and all Kotlin compile tasks share one Kotlin daemon: with three large compilations at once that
// daemon ran out of its 4 GB heap (runs 50444216277 and 50450296545). On CI the Kotlin compile tasks therefore take
// one shared slot at a time and their daemon gets 6 GB: Gradle 4 GB + Kotlin 6 GB stays well inside the 16 GB
// runner and leaves room for the test JVMs. Shared build hosts use the same sizes from gradle.properties, without the slot.
abstract class KotlinCompileSlot : org.gradle.api.services.BuildService<org.gradle.api.services.BuildServiceParameters.None>
if (System.getenv("CI") == "true") {
    val kotlinCompileSlot = gradle.sharedServices.registerIfAbsent("kotlinCompileSlot", KotlinCompileSlot::class.java) {
        maxParallelUsages.set(1)
    }
    tasks.withType<org.jetbrains.kotlin.gradle.tasks.KotlinCompile>().configureEach {
        usesService(kotlinCompileSlot)
        kotlinDaemonJvmArguments.set(listOf("-Xmx6g", "-XX:MaxMetaspaceSize=1g", "-Dfile.encoding=UTF-8"))
    }
}
