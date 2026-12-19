package si.goat.mobile.features.settingssuite

sealed interface SettingsActionEffect {
    data object Mutate : SettingsActionEffect
    data class Confirm(val confirmation: SettingsConfirmation) : SettingsActionEffect
    data class Navigate(val route: SettingsRoute) : SettingsActionEffect
    data class External(val key: String) : SettingsActionEffect
}

sealed interface SettingsControl {
    val id: String

    data class Toggle(
        override val id: String,
        val label: String,
        val subtitle: String? = null,
        val checked: Boolean,
        val enabled: Boolean = true,
    ) : SettingsControl

    data class Choice(
        override val id: String,
        val label: String,
        val options: List<String>,
        val selectedIndex: Int,
        val subtitle: String? = null,
    ) : SettingsControl

    data class Action(
        override val id: String,
        val label: String,
        val subtitle: String? = null,
        val destructive: Boolean = false,
        val enabled: Boolean = true,
        val effect: SettingsActionEffect = SettingsActionEffect.Mutate,
    ) : SettingsControl

    data class Info(override val id: String, val label: String, val value: String) : SettingsControl

    data class Navigate(
        override val id: String,
        val label: String,
        val route: SettingsRoute,
        val value: String? = null,
    ) : SettingsControl

    data class Stepper(
        override val id: String,
        val label: String,
        val value: Int,
        val range: IntRange,
    ) : SettingsControl
}

data class SettingsPageSection(
    val title: String?,
    val footer: String? = null,
    val controls: List<SettingsControl>,
)

data class SettingsPage(
    val route: SettingsRoute,
    val title: String,
    val sections: List<SettingsPageSection>,
    val emptyTitle: String? = null,
    val emptyDetail: String? = null,
)

data class SettingsPageUi(
    val revealAccountId: Boolean = false,
    val showAnsweredDecisions: Boolean = false,
    val archivedQuery: String = "",
    val archivedNewestFirst: Boolean = true,
    val licenseQuery: String = "",
)

sealed interface SettingsMutation {
    data class Toggle(val id: String, val value: Boolean) : SettingsMutation
    data class Choose(val id: String, val index: Int) : SettingsMutation
    data class Act(val id: String) : SettingsMutation
    data class Step(val id: String, val value: Int) : SettingsMutation
    data class RunConfirmed(val confirmation: SettingsConfirmation) : SettingsMutation
}

object SettingsControlIds {
    const val THREAD_USE_LAST_PROJECT = "thread.useLastProject"
    const val THREAD_SHOW_GOAT_BOT = "thread.showGoatBotThreads"
    const val THREAD_RESUME_LIMITS = "thread.resumeAfterUsageLimits"
    const val THREAD_SNOOZE = "thread.snoozeUntilLimitsReset"
    const val THREAD_AUTO_SETTLE_MERGED = "thread.autoSettleMerged"
    const val THREAD_AUTO_SETTLE_INACTIVE = "thread.autoSettleInactive"
    const val THREAD_INACTIVE_DAYS = "thread.inactiveDays"
    const val THREAD_WORKING_SECTION = "thread.workingSection"
    const val THREAD_TOOL_CALLS = "thread.toolCalls"
    const val FOLLOW_UP_BEHAVIOR = "followUp.behavior"
    const val GROUPING_MODE = "grouping.mode"
    const val APPEARANCE_SCHEME = "appearance.colorScheme"
    const val APPEARANCE_PALETTE = "appearance.palette"
    const val APPEARANCE_MATERIAL_YOU = "appearance.materialYou"
    const val APPEARANCE_SYNC_COMPUTER = "appearance.syncComputerTheme"
    const val APPEARANCE_TEXT_SIZE = "appearance.textSize"
    const val APPEARANCE_RENDER_MATH = "appearance.renderMath"
    const val APPEARANCE_TERMINAL_CUSTOM = "appearance.terminalCustomFont"
    const val APPEARANCE_TERMINAL_SIZE = "appearance.terminalFont"
    const val APPEARANCE_CODE_CUSTOM = "appearance.codeCustomFont"
    const val APPEARANCE_CODE_SIZE = "appearance.codeFont"
    const val APPEARANCE_WORD_BREAK = "appearance.codeWordBreak"
    const val LANGUAGE_LOCALE = "language.locale"
    const val ABOUT_DIAGNOSTICS = "about.diagnostics"
    const val ABOUT_CHECK_UPDATES = "about.checkUpdates"
    const val PAIR_MACHINE = "pair.machine"
    const val NOTIFICATIONS_BOT_ALERTS = "notifications.botAlerts"
    const val NOTIFICATIONS_QUIET = "notifications.quietHours"
    const val NOTIFICATIONS_NEEDS_YOU = "notifications.needsYouBypasses"
    const val NOTIFICATIONS_ONLY_AWAY = "notifications.onlyWhenAway"
    const val NOTIFICATIONS_FINISHED = "notifications.finishedTurns"
    const val NOTIFICATIONS_GRACE = "notifications.desktopGrace"
    const val GOAT_BOT_SHOW_THREADS = "goatBot.showThreads"
    const val GOAT_BOT_SEPARATE_MEMORY = "goatBot.separateMemory"
    const val GOAT_BOT_AUTO_WORKER = "goatBot.autoWorker"
    const val GOAT_BOT_ASK = "goatBot.askBeforeSwitching"
    const val SERVER_WORKSPACE = "server.defaultWorkspace"
    const val SERVER_PERMISSIONS = "server.defaultPermissions"
    const val SERVER_PULL = "server.automaticallyPull"
    const val SERVER_CREDITS = "server.removeAgentCredits"
    const val SERVER_STREAMING = "server.responseStreaming"
    const val SERVER_AWAKE = "server.keepAwake"
    const val SERVER_UPDATES = "server.automaticUpdates"
    const val SERVER_USAGE = "server.shareUsageData"
    const val ACCOUNT_REFRESH = "account.refresh"
    const val ACCOUNT_SIGN_OUT = "account.signOut"
    const val ACCOUNT_UNBIND = "account.unbind"
    const val ACCOUNT_DELETE = "account.delete"
    const val STORAGE_CLEAR_ALL = "storage.clearAll"
    const val DECISIONS_SHOW_ANSWERED = "decisions.showAnswered"
}

object SettingsPages {
    fun build(route: SettingsRoute, snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage = when (route) {
        SettingsRoute.ACCOUNT_DELETE -> deletion(snapshot)
        SettingsRoute.ACCOUNT -> account(snapshot, ui)
        SettingsRoute.PAIRED_HOSTS -> machines(snapshot)
        SettingsRoute.HUB_DEVICES -> hubDevices(snapshot)
        SettingsRoute.NOTIFICATIONS -> notifications(snapshot)
        SettingsRoute.APPEARANCE -> appearance(snapshot)
        SettingsRoute.LANGUAGE -> language(snapshot)
        SettingsRoute.NAVIGATION_TABS -> navigation(snapshot)
        SettingsRoute.MICROPHONE -> microphone()
        SettingsRoute.GOAT_BOT -> goatBot(snapshot)
        SettingsRoute.CHANNELS -> channels(snapshot)
        SettingsRoute.CONNECTORS -> connectors(snapshot)
        SettingsRoute.DECISION_INBOX -> decisions(snapshot, ui)
        SettingsRoute.SCHEDULED_TASKS -> scheduled(snapshot)
        SettingsRoute.PROJECT_OVERVIEW -> overview(snapshot)
        SettingsRoute.PROJECT_GROUPING -> grouping(snapshot)
        SettingsRoute.THREAD_BEHAVIOR -> threads(snapshot)
        SettingsRoute.FOLLOW_UPS -> followUps(snapshot)
        SettingsRoute.ARCHIVED_THREADS -> archived(snapshot, ui)
        SettingsRoute.MEMORY -> memory(snapshot)
        SettingsRoute.PROVIDER_ACCOUNTS -> providers(snapshot)
        SettingsRoute.NEW_THREADS -> newThreads(snapshot)
        SettingsRoute.SOURCE_CONTROL -> sourceControl(snapshot)
        SettingsRoute.AGENT_BEHAVIOR -> agentBehavior(snapshot)
        SettingsRoute.MAINTENANCE -> maintenance(snapshot)
        SettingsRoute.ABOUT -> about(snapshot)
        SettingsRoute.CLIENT_STORAGE -> storage(snapshot)
        SettingsRoute.OPEN_SOURCE_LICENSES -> licenses(snapshot, ui)
        SettingsRoute.LEGAL -> legal()
    }
}

internal fun page(
    route: SettingsRoute,
    sections: List<SettingsPageSection>,
    emptyTitle: String? = null,
    emptyDetail: String? = null,
) = SettingsPage(route, route.title, sections, emptyTitle, emptyDetail)

internal fun section(
vararg controls: SettingsControl,
title: String? = null,
footer: String? = null
) =
    SettingsPageSection(title, footer, controls.toList())

internal fun toggle(id: String, label: String, checked: Boolean, subtitle: String? = null) =
    SettingsControl.Toggle(id, label, subtitle, checked)

internal fun choice(id: String, label: String, options: List<String>, selected: Int) =
    SettingsControl.Choice(id, label, options, selected)

internal fun info(id: String, label: String, value: String) = SettingsControl.Info(id, label, value)

internal fun <T> selected(items: List<T>, value: T): Int = items.indexOf(value).let { if (it < 0) 0 else it }

private fun deletion(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val pending = snapshot.account.deletionPending
    val runs = snapshot.account.activeRunsCount
    // RN SettingsAccountDeleteRouteScreen.tsx:222-276: warning, deleted, kept and active-run blocks.
    // Info labels are the bullet lines; the delete form draws them as a list.
    val blocks = buildList {
        add(
            section(
                title = "Before you delete",
                footer = if (pending) {
                    "Your previous cloud account deletion did not finish. Confirm below to retry completing it."
                } else {
                    "Deleting your GOAT Cloud account is permanent and cannot be undone."
                },
            ),
        )
        add(
            section(
                info("account.delete.deleted.identity", "GOAT Cloud account and linked sign-in identity", ""),
                info("account.delete.deleted.entitlement", "Early Access and managed E2EE relay entitlement", ""),
                info("account.delete.deleted.push", "Remote push tokens and mesh account binding", ""),
                info(
                    "account.delete.deleted.offline",
                    "Offline computers may keep local sessions until they reconnect or you sign out locally.",
                    "",
                ),
                title = "Permanently deleted",
            ),
        )
        add(
            section(
                info("account.delete.kept.projects", "Local projects and git repositories", ""),
                info(
                    "account.delete.kept.history",
                    "Local thread history in ~/.goat2 (unless you delete local files separately)",
                    "",
                ),
                title = "Stays on your computer",
            ),
        )
        if (runs > 0) {
            add(
                section(
                    title = "$runs active agent run(s) on this computer",
                    footer = "Active runs will keep working locally, but cloud relay and remote sync will disconnect immediately.",
                ),
            )
        }
    }
    return SettingsPage(SettingsRoute.ACCOUNT_DELETE, SettingsAccountDeletion.title(pending), blocks)
}

private fun account(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage {
    val account = snapshot.account
    if (!account.signedIn && !account.deletionPending) {
        return page(
            SettingsRoute.ACCOUNT,
            listOf(
                section(
info("account.signedOut", "Not signed in", "Sign in on your GOAT desktop app to connect your cloud account and relay."),
footer = "Cloud relay remains disconnected on this machine until you sign in again."
),
            ),
        )
    }
    val signOut = SettingsConfirmation.SignOut(account.displayName.ifBlank { account.email }, account.machineName)
    val unbind = SettingsConfirmation.UnbindMesh(account.machineName)
    return page(
        SettingsRoute.ACCOUNT,
        listOf(
            section(
info("account.name", "Name", account.displayName),
info("account.email", "Email", account.email),
info("account.provider", "Provider", account.providerLabel),
info("account.plan", "Plan", account.plan.label),
info("account.id", "Account ID", account.maskedAccountId(ui.revealAccountId)),
info("account.mesh", "Mesh binding", if (account.meshBound) "Bound to account" else "Not bound")
),
            section(
SettingsControl.Action(SettingsControlIds.ACCOUNT_SIGN_OUT, "Sign out", effect = SettingsActionEffect.Confirm(signOut), destructive = true),
SettingsControl.Action(SettingsControlIds.ACCOUNT_REFRESH, "Refresh status"),
title = "Session",
footer = "Signs out this machine only. Local projects and threads stay."
),
            section(
*deviceControls(snapshot),
title = "Paired devices",
footer = "1-tap revocation immediately removes a device and rotates account keys."
),
            section(
SettingsControl.Action(SettingsControlIds.ACCOUNT_UNBIND, "Unbind mesh from account", effect = SettingsActionEffect.Confirm(unbind), destructive = true),
SettingsControl.Navigate(SettingsControlIds.ACCOUNT_DELETE, "Delete account", SettingsRoute.ACCOUNT_DELETE, "Permanently delete your GOAT Cloud account, relay access, and bindings."),
title = "Danger zone"
),
        ),
    )
}

private fun deviceControls(snapshot: SettingsSuiteSnapshot): Array<SettingsControl> {
    if (snapshot.devices.isEmpty()) {
        return arrayOf(info("account.devices.empty", "Paired devices", "No other paired phones or mesh computers listed."))
    }
    return snapshot.devices.map { device ->
        SettingsControl.Action(
            id = "account.revoke." + device.id,
            label = if (device.revoked) "Revoked" else "Revoke",
            subtitle = device.displayName + " · " + device.subtitle(),
            destructive = true,
            enabled = !device.revoked,
            effect = SettingsActionEffect.Confirm(SettingsConfirmation.RevokeDevice(device.id, device.displayName)),
        )
    }.toTypedArray()
}

private fun machines(snapshot: SettingsSuiteSnapshot): SettingsPage {
    if (snapshot.machines.isEmpty()) {
        return page(
            SettingsRoute.PAIRED_HOSTS,
            listOf(section(
SettingsControl.Action(SettingsControlIds.PAIR_MACHINE, "Pair a machine", effect = SettingsActionEffect.External("pair.machine"))
)),
            emptyTitle = "No machine paired",
        )
    }
    val online = snapshot.machines.count { it.online }
    val hub = snapshot.machines.firstOrNull { it.isHub }
    return page(
        SettingsRoute.PAIRED_HOSTS,
        listOf(
            section(
info("machines.hub", "Hub", hub?.label ?: "No Hub selected"),
info("machines.fleet", "Fleet", "$online/" + snapshot.machines.size + " online"),
SettingsControl.Action(SettingsControlIds.PAIR_MACHINE, "Pair another machine", effect = SettingsActionEffect.External("pair.machine")),
title = "Hub",
footer = "Always-on primary machine that coordinates your fleet, mobile sync, and bots."
),
        ),
    )
}

private fun hubDevices(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val rows = snapshot.hubDevices.map { device ->
        info("hub." + device.id, device.label, if (device.connected) "Connected" else "Not connected")
    }
    return page(
        SettingsRoute.HUB_DEVICES,
        listOf(section(
*rows.toTypedArray()
)),
        emptyTitle = if (rows.isEmpty()) "No devices added yet." else null,
    )
}

private fun notifications(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val prefs = snapshot.notifications
    val quiet = if (prefs.quietHoursEnabled) prefs.quietStart + " – " + prefs.quietEnd else "Mute non-urgent alerts during your scheduled quiet window."
    return page(
        SettingsRoute.NOTIFICATIONS,
        listOf(
            section(
toggle(SettingsControlIds.NOTIFICATIONS_BOT_ALERTS, "Bot alerts on this device", prefs.botAlertsOnDevice, "Show alerts from paired computers while GOAT is running."),
title = "GOAT Bot"
),
            section(
toggle(SettingsControlIds.NOTIFICATIONS_QUIET, "Quiet hours", prefs.quietHoursEnabled, quiet),
toggle(SettingsControlIds.NOTIFICATIONS_NEEDS_YOU, "Needs you bypasses quiet hours", prefs.needsYouBypassesQuietHours, "Still alert for approvals, questions, and sign-in codes."),
toggle(SettingsControlIds.NOTIFICATIONS_ONLY_AWAY, "Only notify phone when away", prefs.onlyWhenAway, "Avoid buzzing your phone while you are actively using GOAT on desktop."),
title = "Delivery & quiet hours"
),
            section(
choice(SettingsControlIds.NOTIFICATIONS_FINISHED, "Finished turns", SettingsFinishedTurnAlerts.entries.map { it.label }, selected(SettingsFinishedTurnAlerts.entries, prefs.finishedTurns)),
title = "Finished turns"
),
            section(
choice(SettingsControlIds.NOTIFICATIONS_GRACE, "Desktop grace before phone alert", SettingsDesktopGrace.entries.map { it.label }, selected(SettingsDesktopGrace.entries, prefs.desktopGrace)),
title = "Desktop grace before phone alert"
),
        ),
    )
}

private fun appearance(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val prefs = snapshot.appearance
    val controls = buildList {
        add(choice(SettingsControlIds.APPEARANCE_SCHEME, "Color scheme", SettingsColorScheme.entries.map { it.label }, selected(SettingsColorScheme.entries, prefs.colorScheme)))
        add(choice(SettingsControlIds.APPEARANCE_PALETTE, "Theme", SettingsThemePalette.entries.map { it.label }, selected(SettingsThemePalette.entries, prefs.palette)))
        if (snapshot.dynamicColorAvailable) add(toggle(SettingsControlIds.APPEARANCE_MATERIAL_YOU, "Material You", prefs.useMaterialYou))
        add(toggle(SettingsControlIds.APPEARANCE_SYNC_COMPUTER, "Sync computer theme", prefs.syncComputerTheme, "Use custom colors and layout set on your connected computer."))
        add(SettingsControl.Stepper(SettingsControlIds.APPEARANCE_TEXT_SIZE, "Text size", prefs.textSizePt, 11..22))
        add(toggle(SettingsControlIds.APPEARANCE_RENDER_MATH, "Render math", prefs.renderMath))
        add(toggle(SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM, "Custom font size", prefs.terminalCustomFont))
        if (prefs.terminalCustomFont) add(SettingsControl.Stepper(SettingsControlIds.APPEARANCE_TERMINAL_SIZE, "Font size", prefs.terminalFontPt.toInt(), 8..24))
        add(toggle(SettingsControlIds.APPEARANCE_CODE_CUSTOM, "Custom font size", prefs.codeCustomFont))
        if (prefs.codeCustomFont) add(SettingsControl.Stepper(SettingsControlIds.APPEARANCE_CODE_SIZE, "Font size", prefs.codeFontPt, 8..18))
        add(toggle(SettingsControlIds.APPEARANCE_WORD_BREAK, "Word break", prefs.codeWordBreak))
    }
    return page(SettingsRoute.APPEARANCE, listOf(section(
*controls.toTypedArray()
)))
}

private fun language(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.LANGUAGE,
    listOf(section(
choice(SettingsControlIds.LANGUAGE_LOCALE, "Language", SettingsLocale.entries.map { it.nativeName }, selected(SettingsLocale.entries, snapshot.locale))
)),
)

private fun navigation(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.NAVIGATION_TABS,
    listOf(section(
*snapshot.hubInputs.registeredTabs.mapIndexed { index, tab -> info("nav.$index", tab, "") }.toTypedArray(),
title = "Tab order"
)),
)

private fun microphone() = page(
    SettingsRoute.MICROPHONE,
    listOf(
        section(
info("microphone.available", "Not available on this device", ""),
title = "Voice input",
footer = "GOAT's voice recording is not available on this device. You can still manage voice models on a connected environment."
),
    ),
)

private fun goatBot(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val prefs = snapshot.goatBot
    return page(
        SettingsRoute.GOAT_BOT,
        listOf(
            section(
info("goatBot.home", "Home computer", prefs.homeComputer ?: "Not chosen yet")
),
            section(
toggle(SettingsControlIds.GOAT_BOT_SHOW_THREADS, "Show GOAT Bot threads", prefs.showGoatBotThreads),
toggle(SettingsControlIds.GOAT_BOT_SEPARATE_MEMORY, "Keep memory separate", prefs.keepMemorySeparate, "Changing memory needs the computer connected."),
toggle(SettingsControlIds.GOAT_BOT_AUTO_WORKER, "Automatically choose a worker computer", prefs.autoWorker),
toggle(SettingsControlIds.GOAT_BOT_ASK, "Ask before switching", prefs.askBeforeSwitching, "If its model can't run, GOAT asks you before using another one."),
info("goatBot.model", "GOAT Bot model", prefs.model.ifBlank { "Not chosen yet" })
),
        ),
    )
}

private fun channels(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val rows = SettingsChannelPlatform.entries.map { platform ->
        val channel = snapshot.channels.firstOrNull { it.platform == platform }
        info("channel." + platform.name, platform.name.lowercase().replaceFirstChar { it.titlecase() }, if (channel?.connected == true) channel.workspaceLabel.ifBlank { "Connected" } else "Not connected")
    }
    return page(SettingsRoute.CHANNELS, listOf(section(
*rows.toTypedArray(),
footer = "Channels run on the computer GOAT Bot works from."
)))
}

private fun connectors(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val rows = buildList {
        snapshot.connectorApprovals.forEach { approval ->
            add(SettingsControl.Action("connector.approve." + approval.id, "Approve", subtitle = approval.name))
            add(SettingsControl.Action("connector.deny." + approval.id, "Deny", subtitle = approval.name, destructive = true))
        }
        snapshot.connectors.forEach { connector ->
            add(info("connector." + connector.id, connector.name, connector.status.label + " · " + connector.access.label))
        }
    }
    return page(SettingsRoute.CONNECTORS, listOf(section(
*rows.toTypedArray(),
title = "Installed connectors"
)))
}

private fun decisions(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage {
    val visible = snapshot.decisions.filter { ui.showAnsweredDecisions || it.state == SettingsDecisionState.OPEN }
    val rows = visible.map { item -> info("decision." + item.id, item.title, item.state.name.lowercase().replaceFirstChar { it.titlecase() }) }
    val empty = if (ui.showAnsweredDecisions) "No decisions yet." else "No open decisions."
    return page(
        SettingsRoute.DECISION_INBOX,
        listOf(section(
toggle(SettingsControlIds.DECISIONS_SHOW_ANSWERED, "Show answered", ui.showAnsweredDecisions),
*rows.toTypedArray()
)),
        emptyTitle = if (visible.isEmpty()) empty else null,
    )
}

private fun scheduled(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val rows = snapshot.scheduledTasks.map { task -> info("task." + task.id, task.title, task.scheduleLabel) }
    return page(
        SettingsRoute.SCHEDULED_TASKS,
        listOf(section(
*rows.toTypedArray()
)),
        emptyTitle = if (rows.isEmpty()) "Connect an environment to view and create scheduled tasks." else null,
    )
}

private fun overview(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val label = snapshot.hubInputs.selectedProjectLabel ?: "Unavailable project"
    return page(
        SettingsRoute.PROJECT_OVERVIEW,
        listOf(
            section(
info("project.label", "Project", label),
SettingsControl.Action(
                    id = "project.remove",
                    label = "Remove project",
                    destructive = true,
                    effect = SettingsActionEffect.Confirm(SettingsConfirmation.RemoveProject(label)),
                )
),
        ),
    )
}

private fun grouping(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.PROJECT_GROUPING,
    listOf(section(
choice(SettingsControlIds.GROUPING_MODE, "Project grouping", SettingsProjectGrouping.entries.map { it.label }, selected(SettingsProjectGrouping.entries, snapshot.grouping))
)),
)
