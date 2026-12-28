package si.goat.mobile.features.settings.pages

import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.features.settings.memory.MemoryInterruptedUndoNotice
import si.goat.mobile.features.settings.memory.MemoryPendingUndo
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Config
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryFilter
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryRun
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Tab
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.notifications.SettingsAgentScopeError
import si.goat.mobile.features.settings.SettingsChannelPlatform
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.notifications.SettingsNotificationsCopy
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.account.account
import si.goat.mobile.features.settings.bot.channels
import si.goat.mobile.features.settings.bot.connectors
import si.goat.mobile.features.settings.account.deletion
import si.goat.mobile.features.settings.bot.goatBot
import si.goat.mobile.features.settings.account.hubDevices
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.features.settings.memory.memory
import si.goat.mobile.features.settings.bot.scheduled
sealed interface SettingsActionEffect {
    data object Mutate : SettingsActionEffect
    data class Confirm(val confirmation: SettingsConfirmation) : SettingsActionEffect
    data class Navigate(val route: SettingsRoute) : SettingsActionEffect
    data class External(val key: String) : SettingsActionEffect
    data object OpenSystemNotificationSettings : SettingsActionEffect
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
        val optionDescriptions: List<String?> = emptyList(),
        val enabled: Boolean = true,
    ) : SettingsControl

    data class Action(
        override val id: String,
        val label: String,
        val subtitle: String? = null,
        val destructive: Boolean = false,
        val enabled: Boolean = true,
        val effect: SettingsActionEffect = SettingsActionEffect.Mutate,
        /** The label is a name someone gave (a thread, a computer), so it is never translated. */
        val labelIsName: Boolean = false,
    ) : SettingsControl

    data class Info(
        override val id: String,
        val label: String,
        val value: String,
        val subtitle: String? = null,
        val labelIsName: Boolean = false,
        /** The first part of [subtitle] when an agent or a person wrote it, so it is never translated. */
        val quoted: String? = null,
    ) : SettingsControl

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
        val enabled: Boolean = true,
    ) : SettingsControl

    data class TextInput(
        override val id: String,
        val label: String,
        val placeholder: String,
        val value: String = "",
        val actionLabel: String,
        val enabled: Boolean = true,
    ) : SettingsControl
}

data class SettingsPageSection(
    val title: String?,
    val footer: String? = null,
    val controls: List<SettingsControl>,
    /** A save that did not stick, shown above the section's rows as an alert. */
    val error: String? = null,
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
    val scope: SettingsScope = SettingsScope(),
    val testNotificationSent: Boolean = false,
    val selectedVoiceEnvironmentId: String? = null,
    val voiceLinkPath: String = "",
    val voiceErrorMessage: String? = null,
    val voiceBusy: Boolean = false,
    val memoryEnvironmentId: String? = null,
    val memoryUndo: MemoryPendingUndo? = null,
    val interruptedMemoryUndo: MemoryInterruptedUndoNotice? = null,
    val memoryV2Tab: SettingsMemoryV2Tab = SettingsMemoryV2Tab.OVERVIEW,
    val memoryV2HistoryFilter: SettingsMemoryV2HistoryFilter = SettingsMemoryV2HistoryFilter.ALL,
    val memoryV2HistoryRuns: List<SettingsMemoryV2HistoryRun> = emptyList(),
    val memoryV2Config: SettingsMemoryV2Config = SettingsMemoryV2Config(),
    val channelPlatformFilter: SettingsChannelPlatform? = null,
    val archivedEnvironmentId: String? = null,
    val lockScreenPreview: NotificationPrivacyMode = NotificationPrivacyMode.FULL,
    /** The "Alerts from agents" option being saved, shown until the computer answers. */
    val agentScopePending: SettingsAgentAlertScope? = null,
    val agentScopeSaving: Boolean = false,
    val agentScopeError: SettingsAgentScopeError? = null,
    val hostDeliveryError: SettingsAgentScopeError? = null,
    val notificationsCopy: SettingsNotificationsCopy = SettingsNotificationsCopy.ENGLISH,
    /** A write to the computer is in flight (SettingsSuiteUiState.isMutating). */
    val mutating: Boolean = false,
)

sealed interface SettingsMutation {
    data class Toggle(val id: String, val value: Boolean) : SettingsMutation
    data class Choose(val id: String, val index: Int) : SettingsMutation
    data class Act(val id: String) : SettingsMutation
    data class Step(val id: String, val value: Int) : SettingsMutation
    data class RunConfirmed(val confirmation: SettingsConfirmation) : SettingsMutation
    data class SubmitText(val id: String, val text: String) : SettingsMutation
    data class UpdateBotProfile(val name: String, val purpose: String, val instructions: String? = null) : SettingsMutation
    data class SelectBotModel(val model: String, val provider: String) : SettingsMutation
    data class AddBackupModel(val id: String, val model: String, val provider: String) : SettingsMutation
    data class RemoveBackupModel(val id: String) : SettingsMutation
    data class SetConnectorAccess(
        val connectorId: String,
        val access: SettingsConnectorAccess,
        val botId: String? = null,
    ) : SettingsMutation
    data class CompleteConnectorOAuth(val state: String, val code: String) : SettingsMutation
    data class SaveConnectorSecret(val connectorId: String, val slotName: String, val value: String) : SettingsMutation
    data class RenameProject(val projectKey: String, val name: String) : SettingsMutation
    data class SetProjectPinned(val projectKey: String, val pinned: Boolean) : SettingsMutation
    data class SetProjectArchived(val projectKey: String, val archived: Boolean) : SettingsMutation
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
    const val APPEARANCE_LIGHT_THEME = "appearance.lightTheme"
    const val APPEARANCE_DARK_THEME = "appearance.darkTheme"
    const val APPEARANCE_BOTH_THEMES = "appearance.bothThemes"
    const val APPEARANCE_TERMINAL_SIZE_HALF = "appearance.terminalFontHalf"
    const val APPEARANCE_HIGH_CONTRAST = "appearance.highContrast"
    const val APPEARANCE_DIFF_COLORS = "appearance.diffColors"
    const val APPEARANCE_AGENT_RESET = "appearance.agentReset"
    const val KEYBOARD_RETURN_KEY = "keyboard.returnKey"
    const val KEYBOARD_PROMPT_SUGGESTIONS = "keyboard.promptSuggestions"
    const val LANGUAGE_LOCALE = "language.locale"
    const val ABOUT_DIAGNOSTICS = "about.diagnostics"
    const val PAIR_MACHINE = "pair.machine"
    const val NOTIFICATIONS_BOT_ALERTS = "notifications.botAlerts"
    const val NOTIFICATIONS_LOCK_SCREEN_HIDE = "notifications.lockScreenHide"
    const val NOTIFICATIONS_AGENT_SCOPE = "notifications.agentScope"
    const val NOTIFICATIONS_QUIET = "notifications.quietHours"
    const val NOTIFICATIONS_NEEDS_YOU = "notifications.needsYouBypasses"
    const val NOTIFICATIONS_ONLY_AWAY = "notifications.onlyWhenAway"
    const val NOTIFICATIONS_HIDE_PREVIEWS = "notifications.hidePreviews"
    const val NOTIFICATIONS_FINISHED = "notifications.finishedTurns"
    const val NOTIFICATIONS_GRACE = "notifications.desktopGrace"
    const val NOTIFICATIONS_ALLOW = "notifications.allow"
    const val NOTIFICATIONS_OPEN_SYSTEM = "notifications.openSystem"
    const val NOTIFICATIONS_SEND_TEST = "notifications.sendTest"
    const val NOTIFICATIONS_QUIET_PRESET = "notifications.quietPreset"
    const val NOTIFICATIONS_HIDE_LOCK_SCREEN = "notifications.lockScreenHide"
    const val GOAT_BOT_SHOW_THREADS = "goatBot.showThreads"
    const val GOAT_BOT_SEPARATE_MEMORY = "goatBot.separateMemory"
    const val GOAT_BOT_AUTO_WORKER = "goatBot.autoWorker"
    const val GOAT_BOT_ASK = "goatBot.askBeforeSwitching"
    const val SERVER_WORKSPACE = "server.defaultWorkspace"
    const val SERVER_SUBMODULES = "server.worktreeSubmodules"
    const val SERVER_PERMISSIONS = "server.defaultPermissions"
    const val SERVER_PULL = "server.automaticallyPull"
    const val SERVER_CREDITS = "server.removeAgentCredits"
    const val SERVER_START_FROM_ORIGIN = "server.newWorktreesStartFromOrigin"
    const val SERVER_FINAL_CONFIRM = "server.finalConfirm"
    const val SERVER_STREAMING = "server.responseStreaming"
    const val SERVER_BROWSER_ACCESS = "server.enableAgentBrowserAccess"
    const val SERVER_CUA_ENABLE = "server.enableCua"
    const val SERVER_CUA_STRICT_INPUT_GUARDS = "server.cuaStrictInputGuards"
    const val SERVER_TOOL_LISTING = "server.agentToolListing"
    const val SERVER_BUILTIN_SKILL_PREFIX = "server.skill.builtin."
    const val SERVER_AWAKE = "server.keepAwake"
    const val SERVER_UPDATES = "server.automaticUpdates"
    const val SERVER_USAGE = "server.shareUsageData"
    const val ACCOUNT_REFRESH = "account.refresh"
    const val ACCOUNT_SIGN_OUT = "account.signOut"
    const val ACCOUNT_UNBIND = "account.unbind"
    const val ACCOUNT_DELETE = "account.delete"
    const val ACCOUNT_DELETE_WEBSITE = "account.delete.website"
    const val STORAGE_CLEAR_ALL = "storage.clearAll"
    const val DECISIONS_SHOW_ANSWERED = "decisions.showAnswered"
    const val DECISIONS_REFRESH = "decisions.refresh"
    const val GOAT_BOT_FAST_REPLIES = "goatBot.fastReplies"
    const val GOAT_BOT_ALERTS = "goatBot.alerts"
    const val GOAT_BOT_MODEL_PICKER = "goatBot.modelPicker"
    const val GOAT_BOT_HOME_PREFIX = "goatBot.home."
    const val GOAT_BOT_BACKUP_ADD_PREFIX = "goatBot.backup.add."
    const val GOAT_BOT_BACKUP_REMOVE_PREFIX = "goatBot.backup.remove."
    const val GOAT_BOT_RESET_SESSION_PREFIX = "goatBot.resetSession."
    const val GOAT_BOT_RESTORE_BOT_PREFIX = "goatBot.restoreBot."
    const val GOAT_BOT_MEMORY_ISOLATE_PREFIX = "goatBot.memoryIsolate."
    const val CHANNEL_REFRESH = "channel.refresh"
    const val CHANNEL_CONNECT_PREFIX = "channel.connect."
    const val CHANNEL_DISCONNECT_PREFIX = "channel.disconnect."
    const val CONNECTOR_REFRESH = "connector.refresh"
    const val CONNECTOR_ACCESS_PREFIX = "connector.access."
    const val CONNECTOR_TOGGLE_PREFIX = "connector.toggle."
    const val CONNECTOR_RECONSENT_PREFIX = "connector.reconsent."
    const val CONNECTOR_OAUTH_LOGIN_PREFIX = "connector.oauth.login."
    const val CONNECTOR_BOT_SELECT_PREFIX = "connector.bot."
    const val CONNECTOR_ALWAYS_TARGET_PREFIX = "connector.alwaysTarget."
    const val CONNECTOR_ALWAYS_BOT_PREFIX = "connector.alwaysBot."
    const val CONNECTOR_SIGN_OUT_PREFIX = "connector.signOut."
    const val CONNECTOR_GRANT_REVOKE_PREFIX = "connector.grantRevoke."
    const val ARCHIVED_REFRESH = "archived.refresh"
    const val ARCHIVED_UNARCHIVE_PREFIX = "archived.unarchive."
    const val PROVIDERS_REFRESH_PREFIX = "providers.refresh."
    const val PROJECT_PIN = "project.pin"
    const val PROJECT_ARCHIVE_TOGGLE = "project.archiveToggle"
}

object SettingsPages {
    fun build(route: SettingsRoute, snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage = when (route) {
        SettingsRoute.ACCOUNT_DELETE -> deletion(snapshot)
        SettingsRoute.ACCOUNT -> account(snapshot, ui)
        SettingsRoute.PAIRED_HOSTS -> machines(snapshot)
        SettingsRoute.HUB_DEVICES -> hubDevices(snapshot)
        SettingsRoute.NOTIFICATIONS -> notifications(snapshot, ui)
        SettingsRoute.APPEARANCE -> appearance(snapshot)
        SettingsRoute.KEYBOARD -> keyboard(snapshot)
        SettingsRoute.LANGUAGE -> language(snapshot)
        SettingsRoute.NAVIGATION_TABS -> navigation(snapshot)
        SettingsRoute.MICROPHONE -> microphone(snapshot, ui)
        SettingsRoute.GOAT_BOT -> goatBot(snapshot)
        SettingsRoute.CHANNELS -> channels(snapshot, ui)
        SettingsRoute.CONNECTORS -> connectors(snapshot)
        SettingsRoute.AGENT_APPROVALS -> page(SettingsRoute.AGENT_APPROVALS, emptyList())
        SettingsRoute.DECISION_INBOX -> decisions(snapshot, ui)
        SettingsRoute.SCHEDULED_TASKS -> scheduled(snapshot, ui)
        SettingsRoute.PROJECT_OVERVIEW -> overview(snapshot, ui)
        SettingsRoute.PROJECT_GROUPING -> grouping(snapshot)
        SettingsRoute.THREAD_BEHAVIOR -> threads(snapshot, ui)
        SettingsRoute.FOLLOW_UPS -> followUps(snapshot)
        SettingsRoute.ARCHIVED_THREADS -> archived(snapshot, ui)
        SettingsRoute.MEMORY -> memory(snapshot, ui)
        SettingsRoute.PROVIDER_ACCOUNTS -> providers(snapshot, ui)
        SettingsRoute.NEW_THREADS -> newThreads(snapshot)
        SettingsRoute.SOURCE_CONTROL -> sourceControl(snapshot)
        SettingsRoute.AGENT_BEHAVIOR -> agentBehavior(snapshot)
        SettingsRoute.MAINTENANCE -> maintenance(snapshot)
        SettingsRoute.ABOUT -> about(snapshot)
        SettingsRoute.CLIENT_STORAGE -> storage(snapshot)
        SettingsRoute.OPEN_SOURCE_LICENSES -> licenses(snapshot, ui)
        SettingsRoute.LEGAL -> page(SettingsRoute.LEGAL, emptyList())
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

internal fun choice(
    id: String,
    label: String,
    options: List<String>,
    selected: Int,
    optionDescriptions: List<String?> = emptyList(),
) = SettingsControl.Choice(id, label, options, selected, optionDescriptions = optionDescriptions)

internal fun info(id: String, label: String, value: String, subtitle: String? = null) =
    SettingsControl.Info(id, label, value, subtitle)

internal fun <T> selected(items: List<T>, value: T): Int = items.indexOf(value).let { if (it < 0) 0 else it }
