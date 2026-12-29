package si.goat.mobile.features.settings

import si.goat.mobile.features.settings.memory.SettingsMemoryPresentation
import si.goat.mobile.features.settings.pages.SettingsProjectCheckout
import si.goat.mobile.features.settings.pages.archived
import si.goat.mobile.features.settings.pages.section

/**
 * RN Android settings hub. Section order is SettingsRouteScreen.tsx:238-243.
 * Visibility is resolveSettingsSurfaceVisibility (SettingsRouteScreen.logic.ts:58-88).
 */
enum class SettingsRoute(val title: String) {
    ACCOUNT("Account"),
    ACCOUNT_DELETE("Delete account"),
    HUB_DEVICES("Linked computers"),
    PAIRED_HOSTS("Machines"),
    NOTIFICATIONS("Notifications"),
    APPEARANCE("Appearance"),
    KEYBOARD("Keyboard"),
    LANGUAGE("Language"),
    NAVIGATION_TABS("Navigation tabs"),
    MICROPHONE("Microphone"),
    GOAT_BOT("GOAT Bot"),
    CHANNELS("Channels"),
    CONNECTORS("Connectors"),
    AGENT_APPROVALS("Agent approvals"),
    DECISION_INBOX("Decision inbox"),
    SCHEDULED_TASKS("Scheduled Tasks"),
    PROJECT_OVERVIEW("Project overview"),
    PROJECT_GROUPING("Project grouping"),
    THREAD_BEHAVIOR("Thread behavior"),
    FOLLOW_UPS("Follow-ups"),
    ARCHIVED_THREADS("Archived threads"),
    MEMORY("Memory"),
    PROVIDER_ACCOUNTS("Provider accounts"),
    NEW_THREADS("New threads"),
    SOURCE_CONTROL("Source control"),
    AGENT_BEHAVIOR("Agent behavior"),
    MAINTENANCE("Maintenance"),
    ABOUT("About GOAT2"),
    CLIENT_STORAGE("Storage on this device"),
    OPEN_SOURCE_LICENSES("Open source licenses"),
    LEGAL("Legal"),
}

enum class SettingsHubSection(val title: String?) {
    OVERFLOW(null),
    CONNECTIONS("Connections"),
    INTERFACE("Interface"),
    AUTOMATIONS("Automations"),
    PROJECTS_AND_THREADS("Projects & threads"),
    SERVER_SETTINGS("Server settings"),
    APP("App"),
}

enum class SettingsEnvironmentKind { GOAT2, V1 }

data class SettingsEnvironment(
    val id: String,
    val label: String,
    val kind: SettingsEnvironmentKind,
    val displayUrl: String? = null,
    val supportsHome: Boolean = false,
    val memoryReachable: Boolean = false,
    val connected: Boolean = true,
    val penTarget: String? = null,
    val platform: String? = null,
    val computerUseToolsAvailable: Boolean? = null,
    val mobileRoutineCrud: Boolean = false,
    val settingsWrite: Boolean = false,
    val canOperateRoutines: Boolean = false,
    val canToggleRoutines: Boolean = false,
    val canRunRoutines: Boolean = false,
    val computerUseRunning: Boolean? = null,
)

data class SettingsProjectGroup(
    val key: String,
    val label: String,
    val archived: Boolean = false,
    val pinned: Boolean = false,
    val canOrganize: Boolean = true,
    val canRemove: Boolean = true,
    val checkouts: List<SettingsProjectCheckout> = emptyList(),
)

/** Null selected ids mean every environment. settings-environment-filter.logic.ts:8-22. */
data class SettingsScope(
    val selectedEnvironmentIds: Set<String>? = null,
    val selectedProjectKey: String? = null,
)

object SettingsScopeFilter {
    const val MENU_TITLE = "Settings scope"
    const val A11Y = "Filter settings environments and projects"

    fun environmentsActionTitle(selectedCount: Int?, total: Int): String = when {
        selectedCount == null || (total > 0 && selectedCount == total) -> "All environments"
        selectedCount == 1 -> "1 environment"
        else -> "$selectedCount environments"
    }

    fun select(scope: SettingsScope, ids: Set<String>, allIds: Set<String>): SettingsScope {
        val known = ids.filter { it in allIds }.toSet()
        val stored = if (allIds.isNotEmpty() && known.containsAll(allIds)) null else known
        return scope.copy(selectedEnvironmentIds = stored)
    }

    fun projectTitle(selectedKey: String?, groups: List<SettingsProjectGroup>): String {
        if (selectedKey == null) return "All projects"
        val group = groups.firstOrNull { it.key == selectedKey } ?: return "Unavailable project"
        return if (group.archived) archivedGroupLabel(group.label) else group.label
    }

    fun archivedGroupLabel(label: String): String = label + " · Archived"
}

data class SettingsSurfaceVisibility(
    val hostMode: Boolean,
    val showGoat2AccountRow: Boolean,
    val showHubDevicesRow: Boolean,
    val showServerSettingsSection: Boolean,
    val showScheduledTasksRow: Boolean,
    val showGoatConnectComingSoonRow: Boolean,
    val showAccountRow: Boolean,
    val showNotificationsRow: Boolean,
    val serverTargetCount: Int,
    val goat2MemoryTargets: List<SettingsEnvironment>,
    val v1MemoryTargets: List<SettingsEnvironment>,
    val goatBotHomeSupported: Boolean,
)

object SettingsSurface {
    /**
     * Selected targets are connected environments inside the scope, matching
     * connectedSettingsTargets. serverTargetCount counts selected V1 hosts
     * (SettingsRouteScreen.tsx:301). goatBotHomeSupported looks at every connected computer, whatever the scope,
     * like RN's home.supported (useMobileGoatBotHomeSettings.ts:27,39), and also requires the selection-level
     * legacyPrimarySelection flag to be false (availability.ts:168).
     */
    fun resolve(
        environments: List<SettingsEnvironment>,
        scope: SettingsScope,
        hasCloudConfig: Boolean = false,
        goatConnectEnabled: Boolean = false,
        legacyPrimarySelection: Boolean = false,
    ): SettingsSurfaceVisibility {
        val selectedIds = scope.selectedEnvironmentIds
        val selectedTargets = environments.filter { environment ->
            environment.connected && (selectedIds == null || environment.id in selectedIds)
        }
        val hasGoat2 = environments.any { it.kind == SettingsEnvironmentKind.GOAT2 }
        val hasV1 = environments.any { it.kind == SettingsEnvironmentKind.V1 }
        val hostMode = if (selectedTargets.isNotEmpty()) {
            selectedTargets.any { it.kind == SettingsEnvironmentKind.GOAT2 } &&
                selectedTargets.none { it.kind == SettingsEnvironmentKind.V1 }
        } else if (hasGoat2) {
            !hasV1
        } else {
            !hasCloudConfig
        }
        val serverTargets = selectedTargets.filter { it.kind == SettingsEnvironmentKind.V1 }
        val goat2Targets = selectedTargets.filter { it.kind == SettingsEnvironmentKind.GOAT2 }
        return SettingsSurfaceVisibility(
            hostMode = hostMode,
            showGoat2AccountRow = hostMode || hasGoat2,
            showHubDevicesRow = !hostMode,
            showServerSettingsSection = !hostMode,
            showScheduledTasksRow = !hostMode,
            showGoatConnectComingSoonRow = !hasCloudConfig && !goatConnectEnabled && !hostMode,
            showAccountRow = hasCloudConfig && !hostMode,
            showNotificationsRow = true,
            serverTargetCount = serverTargets.size,
            goat2MemoryTargets = goat2Targets.filter { it.memoryReachable },
            v1MemoryTargets = serverTargets.filter { it.memoryReachable },
            goatBotHomeSupported = environments.any { it.connected && it.supportsHome } && !legacyPrimarySelection,
        )
    }
}

data class SettingsHubInputs(
    val pairedCount: Int = 0,
    val fleetCount: Int = 0,
    val registeredTabs: List<String> = listOf("Bots", "Threads", "Inbox", "Library"),
    val splitView: Boolean = false,
    val languageValue: String = "System default",
    val selectedProjectLabel: String? = null,
)

data class SettingsHubRow(
    val id: String,
    val label: String,
    val route: SettingsRoute?,
    val value: String? = null,
    val searchTerms: List<String> = emptyList(),
    val disabled: Boolean = false,
    val externalUrl: String? = null,
    val valuePosition: SettingsHubValuePosition = SettingsHubValuePosition.TRAILING,
)

/** Where a hub row draws its value: after the label, or under it (RN SettingsRow valuePosition). */
enum class SettingsHubValuePosition { TRAILING, BELOW }

data class SettingsHubSectionRows(
    val section: SettingsHubSection,
    val rows: List<SettingsHubRow>,
)

object SettingsHub {
    fun pairedHostsValue(paired: Int, fleet: Int): String = when {
        paired == 0 -> "None"
        fleet > paired -> "$paired · $fleet in fleet"
        else -> paired.toString()
    }

    fun memoryLabel(label: String): String {
        val device = label.trim().ifEmpty { "Unknown device" }
        return "Memory · $device"
    }

    fun build(
        visibility: SettingsSurfaceVisibility,
        hubInputs: SettingsHubInputs,
    ): List<SettingsHubSectionRows> {
        val overflowTabs = if (hubInputs.splitView) emptyList() else hubInputs.registeredTabs.drop(4)
        val connections = buildList {
            if (visibility.showGoat2AccountRow) add(link("SettingsAccount", "Account", SettingsRoute.ACCOUNT))
            if (visibility.showHubDevicesRow) add(link("SettingsHubNodes", "Linked computers", SettingsRoute.HUB_DEVICES))
            add(
                link(
                    "SettingsEnvironments",
                    "Paired hosts",
                    SettingsRoute.PAIRED_HOSTS,
                    value = pairedHostsValue(hubInputs.pairedCount, hubInputs.fleetCount),
                    searchTerms = listOf("Machines"),
                ),
            )
            add(link("SettingsNotifications", "Notifications", SettingsRoute.NOTIFICATIONS))
            if (visibility.showGoatConnectComingSoonRow) {
                add(
                    SettingsHubRow(
                        id = "goat-connect",
                        label = "Remote connection unavailable",
                        route = null,
                        value = "Connect with Tailscale for now.",
                        externalUrl = "https://tailscale.com/kb/1017/install",
                        valuePosition = SettingsHubValuePosition.BELOW, // SettingsRouteScreen.tsx:185-198
                    ),
                )
            }
        }
        val interfaceRows = buildList {
            add(link("SettingsAppearance", "Appearance", SettingsRoute.APPEARANCE))
            add(link("SettingsKeyboard", "Keyboard", SettingsRoute.KEYBOARD))
            add(link("SettingsLanguage", "Language", SettingsRoute.LANGUAGE, value = hubInputs.languageValue))
            if (hubInputs.registeredTabs.size > 4) {
                add(link("SettingsNavigation", "Navigation tabs", SettingsRoute.NAVIGATION_TABS))
            }
            add(link("SettingsMicrophone", "Microphone", SettingsRoute.MICROPHONE))
        }
        val automations = buildList {
            if (visibility.goatBotHomeSupported) {
                add(link("SettingsGoatBot", "GOAT Bot", SettingsRoute.GOAT_BOT))
                add(link("SettingsChannels", "Channels", SettingsRoute.CHANNELS))
                add(link("SettingsConnectors", "Connectors", SettingsRoute.CONNECTORS))
            }
            add(link("SettingsAgentApprovals", "Agent approvals", SettingsRoute.AGENT_APPROVALS))
            add(link("SettingsDecisionInbox", "Decision inbox", SettingsRoute.DECISION_INBOX))
            if (visibility.showScheduledTasksRow) {
                add(link("SettingsScheduledTasks", "Scheduled tasks", SettingsRoute.SCHEDULED_TASKS))
            }
        }
        val projects = buildList {
            hubInputs.selectedProjectLabel?.let { label ->
                add(link("SettingsProjectOverview", "Overview", SettingsRoute.PROJECT_OVERVIEW, value = label))
            }
            add(link("SettingsOrganization", "Project grouping", SettingsRoute.PROJECT_GROUPING))
            add(link("SettingsThreads", "Thread behavior", SettingsRoute.THREAD_BEHAVIOR))
            add(link("SettingsFollowUp", "Follow-ups", SettingsRoute.FOLLOW_UPS))
            add(link("SettingsArchive", "Archived threads", SettingsRoute.ARCHIVED_THREADS))
            visibility.goat2MemoryTargets.forEach { add(memoryRow(it)) }
        }
        val serverDisabled = visibility.serverTargetCount == 0
        val sections = buildList {
            add(SettingsHubSectionRows(SettingsHubSection.OVERFLOW, overflowTabs.map { tab ->
                SettingsHubRow(id = tab, label = tab, route = null)
            }))
            add(SettingsHubSectionRows(SettingsHubSection.CONNECTIONS, connections))
            add(SettingsHubSectionRows(SettingsHubSection.INTERFACE, interfaceRows))
            add(SettingsHubSectionRows(SettingsHubSection.AUTOMATIONS, automations))
            add(SettingsHubSectionRows(SettingsHubSection.PROJECTS_AND_THREADS, projects))
            if (visibility.showServerSettingsSection) {
                add(
                    SettingsHubSectionRows(
                        SettingsHubSection.SERVER_SETTINGS,
                        buildList {
                            visibility.v1MemoryTargets.forEach { add(memoryRow(it)) }
                            add(link("SettingsProviderAccounts", "Provider accounts", SettingsRoute.PROVIDER_ACCOUNTS, disabled = serverDisabled))
                            add(link("SettingsEnvironmentNewThreads", "New threads", SettingsRoute.NEW_THREADS, disabled = serverDisabled))
                            add(link("SettingsEnvironmentSourceControl", "Source control", SettingsRoute.SOURCE_CONTROL, disabled = serverDisabled))
                            add(link("SettingsEnvironmentAgentBehavior", "Agent behavior", SettingsRoute.AGENT_BEHAVIOR, disabled = serverDisabled))
                            add(link("SettingsEnvironmentMaintenance", "Maintenance", SettingsRoute.MAINTENANCE, disabled = serverDisabled))
                        },
                    ),
                )
            }
            add(
                SettingsHubSectionRows(
                    SettingsHubSection.APP,
                    listOf(link("SettingsAbout", "About GOAT2", SettingsRoute.ABOUT)),
                ),
            )
        }
        return sections.filter { it.rows.isNotEmpty() }
    }

    private fun memoryRow(environment: SettingsEnvironment) = SettingsHubRow(
        id = "memory-" + environment.id,
        label = memoryLabel(environment.label),
        route = SettingsRoute.MEMORY,
    )

    private fun link(
        id: String,
        label: String,
        route: SettingsRoute,
        value: String? = null,
        searchTerms: List<String> = emptyList(),
        disabled: Boolean = false,
    ) = SettingsHubRow(id, label, route, value, searchTerms, disabled)
}

enum class SettingsChecklistStep(val id: String, val title: String, val description: String) {
    PAIR_MACHINE("pair_machine", "Pair a computer", "Scan a QR code or paste a link from GOAT on your computer."),
    VERIFY_CONNECTION("verify_connection", "Verify live connection", "Confirm your paired computer is online and reachable."),
    NOTIFICATIONS("notifications", "Enable notifications", "Receive alerts when an agent finishes or needs your input."),
    ACCOUNT("account", "Sign in to GOAT Account", "Sync paired machines over relay and manage account settings."),
    PROVIDERS("providers", "Connect an AI provider", "Configure provider accounts on your connected host."),
    COMPUTER_USE("computer_use", "Set up Computer Use", "Configure desktop automation on your host computer."),
}

enum class SettingsChecklistStatus(val label: String) {
    DONE("Done"),
    ATTENTION("Needs attention"),
    SKIPPED("Skipped"),
    PENDING("Not set up"),
}

object SettingsChecklist {
    const val HEADER = "Setup checklist"
    const val SHOW = "Show checklist"
    const val HIDE = "Hide checklist"
    const val RESET = "Reset progress"

    fun visibleWhenQuery(query: String): Boolean = SettingsSearch.fold(query).isEmpty()

    fun progress(done: Int, total: Int): String =
        if (total > 0 && done == total) "All setup steps complete" else "$done of $total complete"

    fun status(completed: Boolean, skipped: Boolean, attention: Boolean = false): SettingsChecklistStatus = when {
        completed -> SettingsChecklistStatus.DONE
        attention -> SettingsChecklistStatus.ATTENTION
        skipped -> SettingsChecklistStatus.SKIPPED
        else -> SettingsChecklistStatus.PENDING
    }

    fun computerUseSignal(snapshot: SettingsSuiteSnapshot): SettingsEnvironment? =
        snapshot.environments.firstOrNull { it.connected }

    fun computerUseCompleted(environment: SettingsEnvironment?): Boolean =
        environment?.computerUseToolsAvailable == true ||
            (environment?.computerUseToolsAvailable == null && environment?.computerUseRunning == true)

    /** Computer Use stays out until a non-other platform is known. checklistModel.ts:10-16. */
    fun steps(visibility: SettingsSurfaceVisibility, computerUsePlatform: String?): List<SettingsChecklistStep> = buildList {
        add(SettingsChecklistStep.PAIR_MACHINE)
        add(SettingsChecklistStep.VERIFY_CONNECTION)
        if (visibility.showNotificationsRow) add(SettingsChecklistStep.NOTIFICATIONS)
        if (visibility.showAccountRow) add(SettingsChecklistStep.ACCOUNT)
        if (visibility.showServerSettingsSection) add(SettingsChecklistStep.PROVIDERS)
        val platform = computerUsePlatform?.trim()?.lowercase()
        if (!platform.isNullOrEmpty() && platform != "other") add(SettingsChecklistStep.COMPUTER_USE)
    }

    fun routeFor(step: SettingsChecklistStep): SettingsRoute? = when (step) {
        SettingsChecklistStep.PAIR_MACHINE -> null
        SettingsChecklistStep.VERIFY_CONNECTION,
        SettingsChecklistStep.ACCOUNT,
        SettingsChecklistStep.COMPUTER_USE,
        -> SettingsRoute.PAIRED_HOSTS
        SettingsChecklistStep.NOTIFICATIONS -> SettingsRoute.NOTIFICATIONS
        SettingsChecklistStep.PROVIDERS -> SettingsRoute.PROVIDER_ACCOUNTS
    }

    /** Starts expanded while incomplete and undismissed (RN checklist.ts:102, MobileSetupChecklistSection.tsx:218). */
    fun isCollapsed(dismissed: Boolean, done: Int, total: Int, reviewOpen: Boolean = false): Boolean {
        val allDone = total > 0 && done == total
        return (dismissed || allDone) && !reviewOpen
    }

    /** Interrupted setup recovery copy (RN MobileSetupChecklistSection.tsx:296-308). */
    fun recoveryMessage(action: SettingsChecklistRecoveryAction): String? = when (action) {
        SettingsChecklistRecoveryAction.NONE -> null
        SettingsChecklistRecoveryAction.ESCAPE_HATCH ->
            "Setup restarted several times on the same step. You can continue using Settings or reset saved progress."
        SettingsChecklistRecoveryAction.RESUME,
        SettingsChecklistRecoveryAction.ADVANCE,
        -> "Previous setup progress was interrupted. Finish remaining steps below or reset progress."
    }
}

sealed interface SettingsConfirmation {
    val title: String
    val message: String
    val confirmLabel: String
    val cancelLabel: String get() = "Cancel"
    val destructive: Boolean get() = true

    data class SignOut(val name: String, val machine: String) : SettingsConfirmation {
        override val title: String = "Sign out"
        override val confirmLabel: String = "Sign out"
        override val message: String =
            "Sign out of $name on $machine? Local projects and thread history stay on that computer, while cloud relay and account sync disconnect."
    }

    data class UnbindMesh(val machine: String) : SettingsConfirmation {
        override val title: String = "Unbind mesh from account"
        override val confirmLabel: String = "Unbind mesh"
        override val message: String =
            "Detach this mesh from your GOAT Cloud account and sign out $machine? Local files stay on each computer, but other machines will stop syncing with this account."
    }

    data class RevokeDevice(val deviceId: String, val name: String) : SettingsConfirmation {
        override val title: String = "Revoke $name"
        override val confirmLabel: String = "Revoke"
        override val message: String =
            "Immediately revoke $name's keys and disconnect its active sessions? You can pair it again later if needed."
    }

    data class ClearEnvironmentCache(val environmentId: String, val label: String) : SettingsConfirmation {
        override val title: String = "Clear cache for $label?"
        override val confirmLabel: String = "Clear Cache"
        override val message: String = if (environmentId == SettingsAppCaches.SHARED_ID) {
            "This removes copies of images, videos, and shared files. Drafts and everything on your computers stay intact."
        } else {
            "This removes offline threads, server metadata, and cached branches for this environment. The saved connection and credentials stay intact."
        }
    }

    data object ClearAllCaches : SettingsConfirmation {
        override val title: String = "Clear all client caches?"
        override val confirmLabel: String = "Clear All Caches"
        override val message: String =
            "This removes offline data for every environment. Connections, credentials, account data, and app preferences stay intact."
    }

    /**
     * Removes a memory file with an undo, or with [permanent] for good (RN MemoryV2Screen.tsx:1582-1598): the computer
     * then never brings the file back. [environmentId] names the computer that holds the file.
     */
    data class ForgetMemory(
        val memoryId: String,
        val imported: Boolean = false,
        val permanent: Boolean = false,
        val environmentId: String? = null,
    ) : SettingsConfirmation {
        override val title: String = if (permanent) "Permanently forget this memory file?" else "Forget this memory?"
        override val confirmLabel: String = if (permanent) "Permanent Forget" else "Confirm forget"
        override val message: String = if (permanent) {
            "Removes the file, scrubs its history versions, clears it from search, and prevents it from returning."
        } else {
            SettingsMemoryPresentation.forgetConfirmMessage(imported)
        }
    }

    data class AllowBackupModel(
        val bot: String,
        val model: String,
        val provider: String,
        val fromProvider: String,
        val modelLabel: String = model,
    ) : SettingsConfirmation {
        override val destructive: Boolean = false
        override val title: String = "Let $bot use ${modelLabel.ifBlank { model }} on $provider?"
        override val confirmLabel: String = "Allow $provider"
        override val message: String =
            "When $bot's model can't run, this conversation would go to $provider instead of $fromProvider, and $provider's data terms would apply to it. This host doesn't run a reply on another provider yet, so until it does GOAT asks you instead of switching."
    }

    data class ArchiveBot(val botId: String, val name: String) : SettingsConfirmation {
        override val title: String = "Archive $name?"
        override val confirmLabel: String = "Archive"
        override val message: String = "It stops answering. Its conversation is kept and you can restore it from Archived."
    }

    data class RemoveProject(val projectLabel: String) : SettingsConfirmation {
        override val title: String = "Remove project"
        override val confirmLabel: String = "Remove project"
        override val message: String =
            "Remove project " + '"' + projectLabel + '"' + " and delete its threads? This removes only the project entries, not the files on disk. This action cannot be undone."
    }

    /** Standby Hub promotion confirm matching RN OfflineHubRecoveryBanner.tsx:92-115. */
    data class PromoteHub(
        val machineId: String,
        val targetLabel: String,
        val currentHubLabel: String,
        val sleepProne: Boolean = false,
    ) : SettingsConfirmation {
        override val destructive: Boolean = false
        override val title: String = "Set $targetLabel as main computer?"
        override val confirmLabel: String = "Set as main computer"
        override val message: String = buildString {
            append("Make $targetLabel your main computer? $currentHubLabel stays saved on this phone and will reconnect automatically when it returns.")
            if (sleepProne) {
                append("\n\nLaptops sleep when closed. The main computer works best when it is always on, like a Mac Studio, Mac mini, or Linux server.")
            }
        }
    }

    /** RN goat2SessionActions.ts:72-95 (confirmResetMobileBotMemory). */
    data class ResetBotMemory(val botId: String, val name: String) : SettingsConfirmation {
        override val title: String = "Reset $name's memory?"
        override val confirmLabel: String = "Reset bot memory"
        override val message: String =
            "Wipes $name's MEMORY.md, bot-scoped episodic and semantic memory records, search index entries, and live injected memory.\n\nKeeps bot configuration, instructions, routines, shared global memory, other bots' memory, and your chat transcript."
    }

    /** RN SettingsProjectOverviewRouteScreen.tsx:258-262 (Remove checkout confirmation). */
    data class RemoveCheckout(
        val projectKey: String,
        val checkoutId: String,
        val environmentId: String,
        val path: String,
    ) : SettingsConfirmation {
        override val title: String = "Remove checkout"
        override val confirmLabel: String = "Remove checkout"
        override val message: String =
            "Remove checkout " + '"' + path + '"' + " and delete its threads? Files on disk are not touched."
    }

    /**
     * Archived thread deletion confirmation (RN useThreadListActions.ts:255-313).
     * [softDeleteReceipts] mirrors RN's `host_status.softDeleteReceipts`: `null` (unknown) promises no recovery.
     */
    data class DeleteArchivedThread(
        val threadId: String,
        val environmentId: String = "",
        val threadTitle: String,
        val softDeleteReceipts: Boolean? = null,
        val isRemoteMachine: Boolean = false,
        val machine: String = "",
    ) : SettingsConfirmation {
        override val title: String = "Delete thread?"
        override val confirmLabel: String = "Delete"
        override val message: String = when {
            isRemoteMachine -> {
                val host = machine.trim().ifEmpty { "its machine" }
                "\u201c$threadTitle\u201d is deleted on $host. Only $host can restore it, from its Recently deleted list if it keeps one."
            }
            softDeleteReceipts == false ->
                "\u201c$threadTitle\u201d and its conversation history are deleted permanently."
            softDeleteReceipts == true ->
                "\u201c$threadTitle\u201d moves to Recently deleted. You can restore it for 7 days from Settings \u203a Memory & Storage \u203a Archived threads on your computer."
            else ->
                "\u201c$threadTitle\u201d may be deleted permanently: the paired host has not said whether it keeps deleted threads for 7 days."
        }
    }
}
