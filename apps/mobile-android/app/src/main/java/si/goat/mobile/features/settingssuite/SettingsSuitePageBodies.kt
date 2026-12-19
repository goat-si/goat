package si.goat.mobile.features.settingssuite

internal fun threads(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val prefs = snapshot.threadBehavior
    return page(
        SettingsRoute.THREAD_BEHAVIOR,
        listOf(
            section(
toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, "Use last project", prefs.useLastProject),
title = "New threads"
),
            section(
toggle(SettingsControlIds.THREAD_SHOW_GOAT_BOT, "Show GOAT Bot threads", prefs.showGoatBotThreads, "List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device."),
title = "Thread list"
),
            section(
toggle(SettingsControlIds.THREAD_RESUME_LIMITS, "Resume after usage limits", prefs.resumeAfterUsageLimits, "Automatically resume threads when their usage limits reset. You can cancel auto-resume in each thread."),
toggle(SettingsControlIds.THREAD_SNOOZE, "Snooze until limits reset", prefs.snoozeUntilLimitsReset, "Snooze threads until their usage limits reset. Enable auto-resume to continue the agent after the reset."),
title = "Usage limits"
),
            section(
toggle(SettingsControlIds.THREAD_AUTO_SETTLE_MERGED, "Auto-settle merged threads", prefs.autoSettleMerged),
toggle(SettingsControlIds.THREAD_AUTO_SETTLE_INACTIVE, "Auto-settle inactive threads", prefs.autoSettleInactive),
SettingsControl.Stepper(SettingsControlIds.THREAD_INACTIVE_DAYS, "Inactive days", prefs.inactiveDays, 1..90),
title = "Auto-settle"
),
            section(
toggle(SettingsControlIds.THREAD_WORKING_SECTION, "Working section", prefs.workingSection),
title = "Beta"
),
            section(
choice(SettingsControlIds.THREAD_TOOL_CALLS, "Tool calls in chat", SettingsToolCallVisibility.entries.map { it.label }, selected(SettingsToolCallVisibility.entries, prefs.toolCalls)),
title = "Beta: Tool calls in chat",
footer = "Hide the commands, edits, and searches agents run, so a thread reads like a conversation. Hide successful keeps calls that fail. Zen also hides the agent's in-between messages and shows only final answers. Approvals, questions, and errors always show."
),
        ),
    )
}

internal fun followUps(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.FOLLOW_UPS,
    listOf(
        section(
choice(SettingsControlIds.FOLLOW_UP_BEHAVIOR, "Follow-ups", SettingsFollowUpBehavior.entries.map { it.label }, selected(SettingsFollowUpBehavior.entries, snapshot.followUp)),
title = "While the agent is running",
footer = "Long-press the send button to use the other option for a single message. With a hardware keyboard, hold Control while sending."
),
    ),
)

internal fun archived(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage {
    val query = SettingsSearch.fold(ui.archivedQuery)
    val sorted = snapshot.archived.sortedBy { if (ui.archivedNewestFirst) -it.archivedAtMillis else it.archivedAtMillis }
    val rows = sorted.filter { query.isEmpty() || SettingsSearch.fold(it.title).contains(query) }
        .map { thread -> info("archived." + thread.id, thread.title, thread.machine) }
    return page(SettingsRoute.ARCHIVED_THREADS, listOf(section(
*rows.toTypedArray()
)))
}

internal fun memory(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val rows = snapshot.memory.map { item ->
        SettingsControl.Action(
            id = "memory.forget." + item.id,
            label = "Forget",
            subtitle = item.text,
            destructive = true,
            enabled = !item.forgetPending,
            effect = SettingsActionEffect.Confirm(SettingsConfirmation.ForgetMemory(item.id)),
        )
    }
    return page(SettingsRoute.MEMORY, listOf(section(
*rows.toTypedArray()
)))
}

internal fun providers(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val connectedV1 = snapshot.environments.any { it.kind == SettingsEnvironmentKind.V1 && it.connected }
    val rows = snapshot.providers.map { provider -> info("provider." + provider.id, provider.providerName, if (provider.signedIn) provider.accountLabel else "Not signed in") }
    return page(
        SettingsRoute.PROVIDER_ACCOUNTS,
        listOf(section(
*rows.toTypedArray()
)),
        emptyTitle = when {
            !connectedV1 -> "No connected environment"
            rows.isEmpty() -> "Other providers can be configured in web or desktop Settings."
            else -> null
        },
        emptyDetail = if (!connectedV1) "Select a connected environment." else null,
    )
}

internal fun newThreads(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.NEW_THREADS,
    listOf(
        section(
choice(SettingsControlIds.SERVER_WORKSPACE, "Default workspace", SettingsDefaultWorkspace.entries.map { it.label }, selected(SettingsDefaultWorkspace.entries, snapshot.server.defaultWorkspace)),
title = "Default workspace"
),
        section(
choice(SettingsControlIds.SERVER_PERMISSIONS, "Default permissions", SettingsDefaultPermissions.entries.map { it.label }, selected(SettingsDefaultPermissions.entries, snapshot.server.defaultPermissions)),
title = "Default permissions"
),
    ),
)

internal fun sourceControl(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.SOURCE_CONTROL,
    listOf(
        section(
toggle(SettingsControlIds.SERVER_CREDITS, "Remove agent credits when merging", snapshot.server.removeAgentCredits, "Remove recognized agent credits from merge and squash messages on hosts that support it, keeping human co-authors. Includes auto-merge. Excludes merge queues, stack merges, and existing commits."),
title = "Pull requests"
),
        section(
toggle(SettingsControlIds.SERVER_PULL, "Automatically pull", snapshot.server.automaticallyPull, "Keep the default branch current when there are no local changes."),
title = "Default branch"
),
    ),
)

internal fun agentBehavior(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.AGENT_BEHAVIOR,
    listOf(
        section(
choice(SettingsControlIds.SERVER_STREAMING, "Response streaming", SettingsResponseStreaming.entries.map { it.label }, selected(SettingsResponseStreaming.entries, snapshot.server.responseStreaming)),
title = "Response streaming"
),
    ),
)

internal fun maintenance(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.MAINTENANCE,
    listOf(
        section(
toggle(SettingsControlIds.SERVER_AWAKE, "Keep awake while agents work", snapshot.server.keepAwake, "Prevent idle sleep during active runs on the selected servers. Closing a laptop lid can still put it to sleep."),
title = "Power"
),
        section(
toggle(SettingsControlIds.SERVER_UPDATES, "Automatic server updates", snapshot.server.automaticServerUpdates, "When this server runs as a background service, install new releases from its channel while no threads are running. A failed update rolls back."),
title = "Updates"
),
        section(
toggle(SettingsControlIds.SERVER_USAGE, "Share usage data", snapshot.server.shareUsageData, "Send GOAT which providers, models and features you use, turn results, durations and token counts. Never prompts, responses, code or credentials."),
title = "Privacy"
),
    ),
)

internal fun about(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.ABOUT,
    listOf(
        section(
info("about.version", "Version", snapshot.about.versionLabel),
info("about.update", "Updates", snapshot.about.updateStatus),
SettingsControl.Navigate("about.storage", "Storage on this device", SettingsRoute.CLIENT_STORAGE),
SettingsControl.Action(SettingsControlIds.ABOUT_DIAGNOSTICS, "Diagnostics", effect = SettingsActionEffect.External("about.diagnostics")),
SettingsControl.Navigate("about.licenses", "Open source licenses", SettingsRoute.OPEN_SOURCE_LICENSES),
SettingsControl.Navigate("about.legal", "Legal", SettingsRoute.LEGAL),
SettingsControl.Action(SettingsControlIds.ABOUT_CHECK_UPDATES, "Check for app updates"),
title = "App"
),
    ),
)

internal fun storage(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val rows = snapshot.caches.map { cache ->
        val label = cache.label.ifBlank { "Saved machine" }
        SettingsControl.Action(
            id = "storage.clear." + cache.id,
            label = label,
            subtitle = "Clear ${formatBytes(cache.bytes)} of cached data",
            destructive = true,
            enabled = cache.bytes > 0,
            effect = SettingsActionEffect.Confirm(SettingsConfirmation.ClearEnvironmentCache(cache.id, cache.label)),
        )
    }
    val total = snapshot.caches.sumOf { it.bytes }
    return page(
        SettingsRoute.CLIENT_STORAGE,
        listOf(
            section(*rows.toTypedArray(), title = "Environment caches"),
            section(
                SettingsControl.Action(
                    SettingsControlIds.STORAGE_CLEAR_ALL,
                    if (total > 0) "Clear ${formatBytes(total)}" else "Clear caches",
                    destructive = true,
                    enabled = total > 0,
                    effect = SettingsActionEffect.Confirm(SettingsConfirmation.ClearAllCaches),
                ),
                title = "Actions",
            ),
        ),
    )
}

internal fun licenses(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage {
    val query = SettingsSearch.fold(ui.licenseQuery)
    val rows = snapshot.licenses.filter { license ->
        query.isEmpty() || SettingsSearch.fold(license.packageName).contains(query) || SettingsSearch.fold(license.license).contains(query)
    }.map { license -> info("license." + license.packageName, license.packageName, license.license) }
    val empty = if (snapshot.licenses.isEmpty()) "License notices are unavailable in this build." else "No licenses match that search."
    return page(SettingsRoute.OPEN_SOURCE_LICENSES, listOf(section(
*rows.toTypedArray()
)), emptyTitle = if (rows.isEmpty()) empty else null)
}

internal fun legal() = page(
    SettingsRoute.LEGAL,
    listOf(
        section(
SettingsControl.Action("legal.home", "Legal", effect = SettingsActionEffect.External("url:https://goat-si.github.io/goat/legal")),
SettingsControl.Action("legal.privacy", "Privacy policy", effect = SettingsActionEffect.External("url:https://goat-si.github.io/goat/privacy-policy")),
SettingsControl.Action("legal.terms", "Terms of service", effect = SettingsActionEffect.External("url:https://goat-si.github.io/goat/terms-of-service")),
SettingsControl.Action("legal.security", "Security policy", effect = SettingsActionEffect.External("url:https://goat-si.github.io/goat/security-policy"))
),
    ),
)
