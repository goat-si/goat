package si.goat.mobile.features.settings

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.settings.pages.HOST_ONLY_NOTE

/** The one status line with a name in it. The view model writes it and the banner translates it. */
internal const val MEMORY_FORGOTTEN_PREFIX = "Permanently forgot "

/**
 * Composable-layer localization helper mapping canonical Settings Suite English model strings
 * to Android [R.string] resources (`values/strings_settings_suite.xml` & `values-ko/strings_settings_suite.xml`).
 *
 * Pure Kotlin models keep their canonical English strings for non-Android JVM tests, while every
 * Compose screen renders localized strings in the active Android locale.
 */
@Composable
internal fun localizedSettingsText(canonical: String): String {
    SettingsTextCatalog.exact(canonical)?.let { return stringResource(it) }
    if (canonical.startsWith(MEMORY_FORGOTTEN_PREFIX) && canonical.endsWith(".")) {
        return stringResource(R.string.b22_memory_forgotten, canonical.removePrefix(MEMORY_FORGOTTEN_PREFIX).removeSuffix("."))
    }
    val filled = remember(canonical) { SettingsTextCatalog.template(canonical) } ?: return canonical
    return stringResource(filled.textRes, *filled.values.toTypedArray())
}

/** [localizedSettingsText] outside composition. */
internal fun settingsText(resources: Resources, canonical: String): String {
    SettingsTextCatalog.exact(canonical)?.let { return resources.getString(it) }
    val filled = SettingsTextCatalog.template(canonical) ?: return canonical
    return resources.getString(filled.textRes, *filled.values.toTypedArray())
}

/** [localizedSettingsText] for a row's second line, whose facts are joined with " · " or put on lines of their own. */
@Composable
internal fun localizedSettingsFacts(canonical: String): String {
    // As a state "Open" is an adjective; the button of the same name is a verb.
    if (canonical == "Open") return stringResource(R.string.b23_state_open)
    val whole = localizedSettingsText(canonical)
    if (whole != canonical || (" · " !in canonical && '\n' !in canonical)) return whole
    val lines = canonical.split('\n').map { line -> line.split(" · ").map { if (it == "Open") stringResource(R.string.b23_state_open) else localizedSettingsText(it) } }
    return lines.joinToString("\n") { it.joinToString(" · ") }
}

/** Finds the translation of an English Settings text, also of one that already has its names and numbers filled in. */
internal object SettingsTextCatalog {
    class Filled(@StringRes val textRes: Int, val values: List<String>)

    private class Template(@StringRes val textRes: Int, val opening: String, val shape: Regex, val slots: List<Int>, val fixedLetters: Int, val fixedLength: Int)

    private val slot = Regex("""%(\d+)[$]s""")
    private val parts = listOf(SETTINGS_TEXT_TO_RES, SETTINGS_TEXT_CATALOG_1, SETTINGS_TEXT_CATALOG_2, si.goat.mobile.features.settings.bot.SETTINGS_TEXT_CATALOG_CONNECTORS)
    private val templates: List<Template> by lazy {
        parts.flatMap { it.entries }.filter { slot.containsMatchIn(it.key) }.map { (text, res) ->
            val fixed = text.split(slot)
            Template(
                res, fixed.first(), Regex(fixed.joinToString("(.+?)") { Regex.escape(it) }, RegexOption.DOT_MATCHES_ALL),
                slot.findAll(text).map { it.groupValues[1].toInt() }.toList(),
                fixed.sumOf { part -> part.count(Char::isLetter) },
                fixed.sumOf { it.length },
            )
        // "Remove %1$s from %2$s" also has the shape of "Remove %1$s", so the text with more fixed words goes first.
        }.sortedWith(compareByDescending<Template> { it.fixedLetters }.thenByDescending { it.fixedLength })
    }

    @StringRes
    fun exact(text: String): Int? = parts.firstNotNullOfOrNull { it[text] }

    fun template(text: String): Filled? = templates.firstNotNullOfOrNull { template ->
        if (!text.startsWith(template.opening)) return@firstNotNullOfOrNull null
        val found = template.shape.matchEntire(text)?.groupValues?.drop(1) ?: return@firstNotNullOfOrNull null
        Filled(template.textRes, template.slots.zip(found).sortedBy { it.first }.distinctBy { it.first }.map { it.second })
    }
}

@Composable
internal fun localizedSettingsRouteTitle(route: SettingsRoute): String = when (route) {
    SettingsRoute.ACCOUNT -> stringResource(R.string.settings_suite_route_account)
    SettingsRoute.ACCOUNT_DELETE -> stringResource(R.string.settings_suite_route_account_delete)
    SettingsRoute.HUB_DEVICES -> stringResource(R.string.settings_suite_route_hub_devices)
    SettingsRoute.PAIRED_HOSTS -> stringResource(R.string.settings_suite_route_machines)
    SettingsRoute.NOTIFICATIONS -> stringResource(R.string.settings_suite_route_notifications)
    SettingsRoute.APPEARANCE -> stringResource(R.string.settings_suite_route_appearance)
    SettingsRoute.KEYBOARD -> stringResource(R.string.settings_suite_route_keyboard)
    SettingsRoute.LANGUAGE -> stringResource(R.string.settings_suite_route_language)
    SettingsRoute.NAVIGATION_TABS -> stringResource(R.string.settings_suite_route_navigation_tabs)
    SettingsRoute.MICROPHONE -> stringResource(R.string.settings_suite_route_microphone)
    SettingsRoute.GOAT_BOT -> stringResource(R.string.settings_suite_route_goat_bot)
    SettingsRoute.CHANNELS -> stringResource(R.string.settings_suite_route_channels)
    SettingsRoute.CONNECTORS -> stringResource(R.string.settings_suite_route_connectors)
    SettingsRoute.AGENT_APPROVALS -> stringResource(R.string.settings_suite_route_agent_approvals)
    SettingsRoute.DECISION_INBOX -> stringResource(R.string.settings_suite_route_decision_inbox)
    SettingsRoute.SCHEDULED_TASKS -> stringResource(R.string.settings_suite_route_scheduled_tasks)
    SettingsRoute.PROJECT_OVERVIEW -> stringResource(R.string.settings_suite_route_project_overview)
    SettingsRoute.PROJECT_GROUPING -> stringResource(R.string.settings_suite_route_project_grouping)
    SettingsRoute.THREAD_BEHAVIOR -> stringResource(R.string.settings_suite_route_thread_behavior)
    SettingsRoute.FOLLOW_UPS -> stringResource(R.string.settings_suite_route_follow_ups)
    SettingsRoute.ARCHIVED_THREADS -> stringResource(R.string.settings_suite_route_archived_threads)
    SettingsRoute.MEMORY -> stringResource(R.string.settings_suite_route_memory)
    SettingsRoute.PROVIDER_ACCOUNTS -> stringResource(R.string.settings_suite_route_provider_accounts)
    SettingsRoute.NEW_THREADS -> stringResource(R.string.settings_suite_route_new_threads)
    SettingsRoute.SOURCE_CONTROL -> stringResource(R.string.settings_suite_route_source_control)
    SettingsRoute.AGENT_BEHAVIOR -> stringResource(R.string.settings_suite_route_agent_behavior)
    SettingsRoute.MAINTENANCE -> stringResource(R.string.settings_suite_route_maintenance)
    SettingsRoute.ABOUT -> stringResource(R.string.settings_suite_route_about)
    SettingsRoute.CLIENT_STORAGE -> stringResource(R.string.settings_suite_route_client_storage)
    SettingsRoute.OPEN_SOURCE_LICENSES -> stringResource(R.string.settings_suite_route_open_source_licenses)
    SettingsRoute.LEGAL -> stringResource(R.string.settings_suite_route_legal)
}

@StringRes
internal fun settingsTextResId(canonical: String): Int? = SettingsTextCatalog.exact(canonical)

private val SETTINGS_TEXT_TO_RES: Map<String, Int> = mapOf(
    "Settings" to R.string.settings_suite_title,
    "Agent approvals" to R.string.settings_suite_route_agent_approvals,
    "Back" to R.string.settings_suite_back,
    "Close" to R.string.settings_suite_close,
    "Dismiss" to R.string.settings_suite_dismiss,
    "Cancel" to R.string.settings_suite_cancel,
    "Save" to R.string.settings_suite_save,
    "Retry" to R.string.settings_suite_retry,
    "Refresh" to R.string.settings_suite_refresh,
    "Delete" to R.string.settings_suite_delete,
    "Remove" to R.string.settings_suite_remove,
    "Edit" to R.string.settings_suite_edit,
    "Done" to R.string.settings_suite_done,
    "OK" to R.string.settings_suite_ok,
    "Hide" to R.string.settings_suite_hide,
    "Show" to R.string.settings_suite_show,
    "Open" to R.string.settings_suite_open,
    "All" to R.string.settings_suite_all,
    "Off" to R.string.settings_suite_off,
    "Connected" to R.string.settings_suite_connected,
    "Offline" to R.string.settings_suite_offline,
    "Loading settings" to R.string.settings_suite_loading_settings,
    "Could not load settings" to R.string.settings_suite_load_failed,
    "Search settings" to R.string.settings_suite_search_placeholder,
    "Close search" to R.string.settings_suite_close_search,
    "Collapsed" to R.string.settings_suite_collapsed,
    "Expanded" to R.string.settings_suite_expanded,
    // Sections
    "Connections" to R.string.settings_suite_section_connections,
    "Interface" to R.string.settings_suite_section_interface,
    "Automations" to R.string.settings_suite_section_automations,
    "Projects & threads" to R.string.settings_suite_section_projects_threads,
    "Server settings" to R.string.settings_suite_section_server,
    "App" to R.string.settings_suite_section_app,
    // Routes & Hub rows
    "Account" to R.string.settings_suite_route_account,
    "Delete account" to R.string.settings_suite_route_account_delete,
    "Linked computers" to R.string.settings_suite_route_hub_devices,
    "Paired hosts" to R.string.settings_suite_route_paired_hosts,
    "Machines" to R.string.settings_suite_route_machines,
    "Notifications" to R.string.settings_suite_route_notifications,
    "Appearance" to R.string.settings_suite_route_appearance,
    "Keyboard" to R.string.settings_suite_route_keyboard,
    "Language" to R.string.settings_suite_route_language,
    "Navigation tabs" to R.string.settings_suite_route_navigation_tabs,
    "Microphone" to R.string.settings_suite_route_microphone,
    "GOAT Bot" to R.string.settings_suite_route_goat_bot,
    "Channels" to R.string.settings_suite_route_channels,
    "Connectors" to R.string.settings_suite_route_connectors,
    "Decision inbox" to R.string.settings_suite_route_decision_inbox,
    "Scheduled tasks" to R.string.settings_suite_route_scheduled_tasks,
    "Scheduled Tasks" to R.string.settings_suite_route_scheduled_tasks,
    "Project overview" to R.string.settings_suite_route_project_overview,
    "Overview" to R.string.settings_suite_route_project_overview,
    "Project grouping" to R.string.settings_suite_route_project_grouping,
    "Thread behavior" to R.string.settings_suite_route_thread_behavior,
    "Follow-ups" to R.string.settings_suite_route_follow_ups,
    "Archived threads" to R.string.settings_suite_route_archived_threads,
    "Memory" to R.string.settings_suite_route_memory,
    "Provider accounts" to R.string.settings_suite_route_provider_accounts,
    "New threads" to R.string.settings_suite_route_new_threads,
    "Source control" to R.string.settings_suite_route_source_control,
    "Agent behavior" to R.string.settings_suite_route_agent_behavior,
    "Maintenance" to R.string.settings_suite_route_maintenance,
    "About GOAT2" to R.string.settings_suite_route_about,
    "Storage on this device" to R.string.settings_suite_route_client_storage,
    "Open source licenses" to R.string.settings_suite_route_open_source_licenses,
    "Legal" to R.string.settings_suite_route_legal,
    "Diagnostics" to R.string.settings_suite_route_diagnostics,
    // Scope & checklist
    "Settings scope" to R.string.settings_suite_scope_title,
    "All environments" to R.string.settings_suite_scope_all_envs,
    "All connected environments" to R.string.settings_suite_scope_all_connected_envs,
    "All projects" to R.string.settings_suite_scope_all_projects,
    "Setup checklist" to R.string.settings_suite_checklist_header,
    "Show checklist" to R.string.settings_suite_checklist_show,
    "Hide checklist" to R.string.settings_suite_checklist_hide,
    "Reset progress" to R.string.settings_suite_checklist_reset,
    "System default" to R.string.settings_suite_system_default,
    "None" to R.string.settings_suite_none,
    // Account
    "Sign out" to R.string.settings_suite_account_sign_out,
    "Signing out\u2026" to R.string.settings_suite_account_signing_out,
    "Signs out this machine only; local projects and threads stay." to R.string.settings_suite_account_sign_out_subtitle,
    "Refresh status" to R.string.settings_suite_account_refresh_status,
    "Session" to R.string.settings_suite_account_session,
    "Not signed in" to R.string.settings_suite_account_not_signed_in,
    "Sign in on your GOAT desktop app to connect your cloud account and relay." to R.string.settings_suite_account_not_signed_in_detail,
    "Danger zone" to R.string.settings_suite_account_danger_zone,
    "Unbind mesh from account" to R.string.settings_suite_account_unbind_mesh,
    "Unbinding mesh\u2026" to R.string.settings_suite_account_unbinding_mesh,
    "Permanently delete your GOAT Cloud account, relay access, and bindings." to R.string.settings_suite_account_delete_subtitle,
    "No paired machine connected" to R.string.settings_suite_account_no_machine_title,
    "Pair a GOAT 2 computer first to view your account or manage mesh binding. You can delete your account without one." to R.string.settings_suite_account_no_machine_detail,
    "Pair a machine" to R.string.settings_suite_account_pair_machine,
    "Checking account status\u2026" to R.string.settings_suite_account_checking,
    "Could not load account status." to R.string.settings_suite_account_load_error,
    "Active web sessions" to R.string.settings_suite_account_web_sessions,
    "Temporary read-only browser logins approved from this phone." to R.string.settings_suite_account_web_sessions_footer,
    "Revoke all" to R.string.settings_suite_account_revoke_all,
    "Revoke" to R.string.settings_suite_account_revoke,
    "Revoking\u2026" to R.string.settings_suite_account_revoking,
    "Paired devices" to R.string.settings_suite_account_paired_devices,
    "1-tap revocation immediately removes a device and rotates account keys." to R.string.settings_suite_account_paired_devices_footer,
    "No active temporary web sessions." to R.string.settings_suite_account_no_web_sessions,
    "No other paired phones or mesh computers listed." to R.string.settings_suite_account_no_devices,
    "Account ID" to R.string.settings_suite_account_id,
    "Provider" to R.string.settings_suite_account_provider,
    "Early access & relay" to R.string.settings_suite_account_early_access,
    "Mesh binding" to R.string.settings_suite_account_mesh_binding,
    "Bound to account" to R.string.settings_suite_account_bound,
    "Not bound" to R.string.settings_suite_account_not_bound,
    "Paired machine" to R.string.settings_suite_account_paired_machine,
    "Account deleted" to R.string.settings_suite_account_deleted,
    "Account deletion pending" to R.string.settings_suite_account_deletion_pending,
    "Retry completing deletion" to R.string.settings_suite_account_retry_deletion,
    // Appearance, Notifications, Keyboard, Threads, Automations
    "Color scheme" to R.string.settings_suite_color_scheme,
    "Themes" to R.string.settings_suite_themes,
    "Sync computer theme" to R.string.settings_suite_sync_computer_theme,
    "Text size" to R.string.settings_suite_text_size,
    "Render math" to R.string.settings_suite_render_math,
    "Custom font size" to R.string.settings_suite_custom_font_size,
    "Font size" to R.string.settings_suite_font_size,
    "Word break" to R.string.settings_suite_word_break,
    "Quiet hours" to R.string.settings_suite_quiet_hours,
    "Needs you bypasses quiet hours" to R.string.settings_suite_needs_you_bypasses,
    "Only notify my phone when I'm away" to R.string.settings_suite_only_when_away,
    "Delivery & quiet hours" to R.string.settings_suite_delivery_quiet_hours,
    "Finished turns" to R.string.settings_suite_finished_turns,
    "Wait before sending requests" to R.string.settings_suite_desktop_grace,
    "Allow notifications" to R.string.settings_suite_allow_notifications,
    "Send test notification" to R.string.settings_suite_send_test_notification,
    "Open system notification settings" to R.string.settings_suite_open_system_notifications,
    "Bot alerts on this device" to R.string.settings_suite_bot_alerts_device,
    "Return key" to R.string.settings_suite_return_key,
    "Prompt suggestions" to R.string.settings_suite_prompt_suggestions,
    "Use last project" to R.string.settings_suite_use_last_project,
    "Show GOAT Bot threads" to R.string.settings_suite_show_goat_bot_threads,
    "Resume after usage limits" to R.string.settings_suite_resume_usage_limits,
    "Snooze until limits reset" to R.string.settings_suite_snooze_usage_limits,
    "Auto-settle merged threads" to R.string.settings_suite_auto_settle_merged,
    "Auto-settle inactive threads" to R.string.settings_suite_auto_settle_inactive,
    "Inactive days" to R.string.settings_suite_inactive_days,
    "Working section" to R.string.settings_suite_working_section,
    "Tool calls in chat" to R.string.settings_suite_tool_calls_in_chat,
    "Profile" to R.string.settings_suite_profile,
    "Computers" to R.string.settings_suite_computers,
    "Messages" to R.string.settings_suite_messages,
    "Workers" to R.string.settings_suite_workers,
    "Model" to R.string.settings_suite_model,
    "Backup models" to R.string.settings_suite_backup_models,
    "Visibility" to R.string.settings_suite_visibility,
    "Session and memory" to R.string.settings_suite_session_and_memory,
    "Member bots" to R.string.settings_suite_member_bots,
    "Archived bots" to R.string.settings_suite_archived_bots,
    "Archive" to R.string.settings_suite_archive,
    "Restore" to R.string.settings_suite_restore,
    "Unarchive" to R.string.settings_suite_unarchive,
    "Search archived threads" to R.string.settings_suite_search_archived,
    "No archived threads" to R.string.settings_suite_no_archived,
    "Newest first" to R.string.settings_suite_newest_first,
    "Oldest first" to R.string.settings_suite_oldest_first,
    // Diagnostics, Storage, Environment, Machines, Scheduled Tasks
    "Crashes" to R.string.settings_suite_crashes,
    "Thread streams" to R.string.settings_suite_thread_streams,
    "Actions" to R.string.settings_suite_actions,
    "Reading crash log\u2026" to R.string.settings_suite_reading_crash_log,
    "Crash log unavailable" to R.string.settings_suite_crash_log_unavailable_title,
    "The app's crash log could not be read." to R.string.settings_suite_crash_log_unavailable_detail,
    "No crashes recorded" to R.string.settings_suite_no_crashes,
    "Nothing has closed the app in the last 7 days." to R.string.settings_suite_no_crashes_detail_recent,
    "The system crash history could not be read." to R.string.settings_suite_no_crashes_detail_unreadable,
    "Open a thread to see how its live updates arrive." to R.string.settings_suite_thread_streams_empty,
    "Paste the report into a GitHub issue. It contains the app version and the description the system recorded for each crash. A description can quote values from the app, so read it over before sharing. The stream report holds only ids, counts, reply lengths and times, never message text, and stays on this device until you paste it." to R.string.settings_suite_diagnostics_footer,
    "Copy crash report" to R.string.settings_suite_copy_crash_report,
    "Copy stream report" to R.string.settings_suite_copy_stream_report,
    HOST_ONLY_NOTE to R.string.b22_host_only_note,
    "Media and shared files" to R.string.b22_storage_shared,
    "This removes copies of images, videos, and shared files. Drafts and everything on your computers stay intact." to
        R.string.b22_storage_shared_detail,
    "Could not clear cached data." to R.string.b22_storage_clear_failed,
    "Permanently forget this memory file?" to R.string.b22_memory_forget_title,
    "Permanent Forget" to R.string.b22_memory_forget_confirm,
    "Removes the file, scrubs its history versions, clears it from search, and prevents it from returning." to
        R.string.b22_memory_forget_body,
    "Copied" to R.string.settings_suite_copied,
    "Clear caches" to R.string.settings_suite_clear_caches,
    "Version" to R.string.settings_suite_version,
    "Connection" to R.string.settings_suite_connection,
    "Reconnect" to R.string.settings_suite_reconnect,
    "Main computer role" to R.string.settings_suite_hub_role,
    "Set as main computer" to R.string.settings_suite_set_as_hub,
    "Current main computer" to R.string.settings_suite_current_hub,
    "Worktree cleanup" to R.string.settings_suite_worktree_cleanup,
    "Check for updates" to R.string.settings_suite_check_for_updates,
    "Providers" to R.string.settings_suite_providers,
    "Refresh providers" to R.string.settings_suite_refresh_providers,
    "New task" to R.string.settings_suite_new_task,
    "Run now" to R.string.settings_suite_run_now,
    "Pause" to R.string.settings_suite_pause,
    "Resume" to R.string.settings_suite_resume,
    "Schedule" to R.string.settings_suite_schedule,
    "Save changes" to R.string.settings_suite_save_changes,
    "Create task" to R.string.settings_suite_create_task,
    "Discard changes" to R.string.settings_suite_discard_changes,
    "Keep editing" to R.string.settings_suite_keep_editing,
    "No scheduled tasks yet." to R.string.settings_suite_no_scheduled_tasks,
    "Pair another machine" to R.string.settings_suite_pair_another_machine,
    "Change machine" to R.string.settings_suite_change_machine,
    "No machine paired" to R.string.settings_suite_no_machine_paired,
    "Pull request routing" to R.string.settings_suite_pull_request_routing,
    "Advanced" to R.string.settings_suite_advanced,
    "Project" to R.string.settings_suite_project,
    "Name" to R.string.settings_suite_name,
    "Organize" to R.string.settings_suite_organize,
    "Pin" to R.string.settings_suite_pin,
    "Checkouts" to R.string.settings_suite_checkouts,
    "Danger" to R.string.settings_suite_danger,
    "Remove checkout" to R.string.settings_suite_remove_checkout,
    "Remove project" to R.string.settings_suite_remove_project,
)
