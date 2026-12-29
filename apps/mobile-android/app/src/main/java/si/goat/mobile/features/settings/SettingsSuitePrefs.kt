package si.goat.mobile.features.settings

import si.goat.mobile.features.settings.bot.ChannelsHomeComputer
import java.util.Locale
import kotlin.math.pow
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.bot.SettingsChannelStatus
import si.goat.mobile.features.settings.bot.SettingsActionClass
import si.goat.mobile.features.settings.bot.SettingsApprovalScope
import si.goat.mobile.features.settings.bot.SettingsBotAlerts
import si.goat.mobile.features.settings.bot.SettingsConnectorApprovalKind
import si.goat.mobile.features.settings.bot.SettingsConnectorGrant
import si.goat.mobile.features.settings.notifications.SettingsKeyboardPrefs
import si.goat.mobile.features.settings.bot.SettingsModelChoice
import si.goat.mobile.features.settings.pages.SettingsVoiceEnvironmentState
import si.goat.mobile.features.settings.pages.about
import si.goat.mobile.features.settings.account.account
import si.goat.mobile.features.settings.pages.appearance
import si.goat.mobile.features.settings.pages.archived
import si.goat.mobile.features.settings.bot.channels
import si.goat.mobile.features.settings.bot.connectors
import si.goat.mobile.features.settings.pages.decisions
import si.goat.mobile.features.settings.bot.goatBot
import si.goat.mobile.features.settings.pages.grouping
import si.goat.mobile.features.settings.account.hubDevices
import si.goat.mobile.features.settings.pages.keyboard
import si.goat.mobile.features.settings.pages.licenses
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.features.settings.memory.memory
import si.goat.mobile.features.settings.pages.notifications
import si.goat.mobile.features.settings.pages.providers

enum class SettingsColorScheme(val label: String) { SYSTEM("System"), LIGHT("Light"), DARK("Dark") }

data class SettingsPaletteColors(val background: Long, val foreground: Long, val accent: Long) {
    fun inkOnCanvas(): Double = contrastRatio(foreground, background)
}

/** WCAG 2.x contrast of two sRGB colors. Ink is buildRecessedColors text, not accent. */
fun contrastRatio(first: Long, second: Long): Double {
    val lighter = maxOf(relativeLuminance(first), relativeLuminance(second))
    val darker = minOf(relativeLuminance(first), relativeLuminance(second))
    return (lighter + 0.05) / (darker + 0.05)
}

private fun relativeLuminance(color: Long): Double {
    fun channel(component: Int): Double {
        val value = component / 255.0
        return if (value <= 0.04045) value / 12.92 else ((value + 0.055) / 1.055).pow(2.4)
    }
    val red = ((color shr 16) and 0xFF).toInt()
    val green = ((color shr 8) and 0xFF).toInt()
    val blue = (color and 0xFF).toInt()
    return 0.2126 * channel(red) + 0.7152 * channel(green) + 0.0722 * channel(blue)
}

private fun palette(background: Long, accent: Long, dark: Boolean) = SettingsPaletteColors(
    background = background,
    foreground = if (dark) 0xF1F2F5 else 0x15171B,
    accent = accent,
)

enum class SettingsThemePalette(
    val id: String,
    val label: String,
    val light: SettingsPaletteColors,
    val dark: SettingsPaletteColors,
) {
    GOAT("goat-code", "GOAT", palette(0xFBFCFD, 0x115EA6, false), palette(0x16171A, 0x83C1FF, true)),
    GOAT_CHAT("goat-chat", "GOAT Chat", palette(0xFDFBFC, 0x9E315C, false), palette(0x19161A, 0xF3A1C5, true)),
    GROVE("grove", "Grove", palette(0xF9FCFA, 0x126847, false), palette(0x141916, 0x80D6A1, true)),
    OCEAN("ocean", "Ocean", palette(0xF9FBFE, 0x105E9C, false), palette(0x14181D, 0x84C5FF, true)),
    EMBER("ember", "Ember", palette(0xFDFBF9, 0x99421C, false), palette(0x1B1614, 0xF8B08A, true)),
    IRIS("iris", "Iris", palette(0xFBFAFE, 0x6242A6, false), palette(0x18161E, 0xC1AFFF, true)),
}

data class SettingsAppearancePrefs(
    val colorScheme: SettingsColorScheme = SettingsColorScheme.SYSTEM,
    val palette: SettingsThemePalette = SettingsThemePalette.GOAT,
    val useMaterialYou: Boolean = false,
    val syncComputerTheme: Boolean = true,
    val textSizePt: Int = 16,
    val renderMath: Boolean = true,
    val terminalCustomFont: Boolean = false,
    val terminalFontPt: Double = 10.5,
    val codeCustomFont: Boolean = false,
    val codeFontPt: Int = 12,
    val codeWordBreak: Boolean = false,
    val lightThemeId: String = SettingsThemePalette.GOAT.id,
    val darkThemeId: String = SettingsThemePalette.GOAT.id,
    val hostThemeCustomized: Boolean = false,
    val highContrast: Boolean = false,
    val diffColors: si.goat.mobile.designsystem.theme.GoatDiffColors = si.goat.mobile.designsystem.theme.GoatDiffColors.RED_GREEN,
)

enum class SettingsLocale(val code: String, val nativeName: String) {
    SYSTEM("system", "System default"),
    EN("en", "English"),
    ES("es", "Español"),
    ZH("zh", "中文（简体）"),
    PT_BR("pt-BR", "Português (Brasil)"),
    FR("fr", "Français"),
    DE("de", "Deutsch"),
    JA("ja", "日本語"),
    KO("ko", "한국어"),
    RU("ru", "Русский"),
    ;

    companion object {
        val SHIPPING: List<SettingsLocale> = entries.filter { it != SYSTEM }

        fun hubValue(locale: SettingsLocale): String =
            if (locale == SYSTEM) "System default" else locale.nativeName
    }
}

enum class SettingsProjectGrouping(val label: String, val description: String) {
    REPOSITORY("Group by repository", "Matching repositories appear as one project."),
    REPOSITORY_PATH("Group by repository path", "Keep monorepo paths separate."),
    SEPARATE("Keep separate", "Show every workspace as its own project."),
}

enum class SettingsFollowUpBehavior(val label: String, val description: String) {
    QUEUE("Queue", "Your message waits and runs after the current turn finishes."),
    STEER("Steer", "Your message reaches the agent right away, changing what it is working on."),
}

enum class SettingsToolCallVisibility(val label: String) {
    SHOW_ALL("Show all"),
    HIDE_SUCCESSFUL("Hide successful"),
    HIDE_ALL("Hide all"),
    ZEN("Zen"),
}

data class SettingsThreadBehaviorPrefs(
    val useLastProject: Boolean = true,
    val showGoatBotThreads: Boolean = false,
    val resumeAfterUsageLimits: Boolean = false,
    val snoozeUntilLimitsReset: Boolean = false,
    val autoSettleMerged: Boolean = false,
    val autoSettleInactive: Boolean = false,
    val inactiveDays: Int = 7,
    /** False when the computer does not say whether, or after how long, it settles inactive threads. */
    val autoSettleInactiveReported: Boolean = true,
    val workingSection: Boolean = true,
    val toolCalls: SettingsToolCallVisibility = SettingsToolCallVisibility.SHOW_ALL,
)

enum class SettingsNotificationPermission(val label: String) {
    NOT_ASKED("Allow notifications"),
    ENABLED("Enabled"),
    DISABLED("Notifications disabled"),
}

enum class SettingsFinishedTurnAlerts(val label: String) {
    OFF("Off"),
    WHEN_UNFOCUSED("When unfocused"),
    LONG_RUNS("Long runs only (1m+)"),
    ALWAYS("Always"),
}

enum class SettingsDesktopGrace(val label: String) {
    IMMEDIATE("Immediate"),
    SECONDS_15("15s"),
    SECONDS_30("30s"),
    SECONDS_60("60s"),
}

data class SettingsNotificationPrefs(
    val botAlertsOnDevice: Boolean = true,
    val lockScreenHideContent: Boolean = false,
    val permission: SettingsNotificationPermission = SettingsNotificationPermission.NOT_ASKED,
    val quietHoursEnabled: Boolean = false,
    val quietStart: String = "22:00",
    val quietEnd: String = "08:00",
    val needsYouBypassesQuietHours: Boolean = false,
    val onlyWhenAway: Boolean = false,
    val finishedTurns: SettingsFinishedTurnAlerts = SettingsFinishedTurnAlerts.OFF,
    val desktopGrace: SettingsDesktopGrace = SettingsDesktopGrace.IMMEDIATE,
    /**
     * "Alerts from agents" as the GOAT Bot home computer reports it (else the first connected one). Null while that
     * computer is not connected or its settings were not read, which hides the section (RN AgentAlertScopeSection).
     */
    val agentScope: SettingsAgentAlertScope? = null,
    /** Whether this phone may change the computer's notification settings (RN canWrite). */
    val canWriteNotifications: Boolean = false,
    /** Host push/desktop preview redaction (PR #6886, HostNotificationSettings.hidePreviews). */
    val hidePreviews: Boolean = false,
) {
    /** W2A parity alias backed by the single server-read [agentScope] field. */
    val agentAlertScope: SettingsAgentAlertScope
        get() = agentScope ?: SettingsAgentAlertScope.ALL_AGENTS
}

enum class SettingsDecisionState { OPEN, ANSWERED, EXPIRED, WITHDRAWN }

data class SettingsDecisionItem(
    val id: String,
    val title: String,
    val state: SettingsDecisionState,
    val roleLabel: String,
    val answer: String? = null,
    val expiresLabel: String? = null,
    val context: String? = null,
    val environmentId: String? = null,
    val hostLabel: String? = null,
    val humanRequired: Boolean = false,
    val answeredBy: String? = null,
)

enum class SettingsPullRequestRouting(val label: String, val description: String) {
    OFF("Off", "Keep source control requests on this environment."),
    READ("Read PRs", "Share PR data with other enabled environments."),
    READ_WRITE("Read and act", "Actions may use broader source control permissions than the original environment."),
}

data class SettingsMachine(
    val id: String,
    val label: String,
    val isHub: Boolean,
    val online: Boolean,
    val displayUrl: String? = null,
    val enabled: Boolean = true,
    val machineKind: String? = null,
    val serverUpdateRequired: Boolean = false,
    val connectionState: String? = null,
    val pullRequestRouting: SettingsPullRequestRouting = SettingsPullRequestRouting.OFF,
    val pullRequestRoutingEligible: Boolean = true,
)

data class SettingsHubFailoverState(
    val activeHubId: String? = null,
    val failedOver: Boolean = false,
    val failbackProbeId: String? = null,
)

data class SettingsHubDevice(val id: String, val label: String, val connected: Boolean)

data class SettingsBackupModel(
    val id: String,
    val model: String,
    val provider: String,
    val allowed: Boolean = false,
)

data class SettingsBotMember(
    val id: String,
    val name: String,
    val archived: Boolean = false,
    val purpose: String = "",
    val excludeSharedMemory: Boolean = false,
    val canManage: Boolean = true,
)

data class SettingsGoatBotPrefs(
    val homeComputer: String? = null,
    val showGoatBotThreads: Boolean = false,
    val keepMemorySeparate: Boolean = false,
    val autoWorker: Boolean = false,
    val model: String = "",
    val askBeforeSwitching: Boolean = true,
    val backupModels: List<SettingsBackupModel> = emptyList(),
    val backupLimit: Int = 3,
    val members: List<SettingsBotMember> = emptyList(),
    val mainBotId: String = "bot-main",
    val mainBotName: String = "GOAT Bot",
    val mainBotPurpose: String = "",
    val mainBotInstructions: String = "",
    val homeEnvironmentId: String? = null,
    /** The computer the bot itself works from, as the computers report it. Null in the preview. */
    val channelsHome: ChannelsHomeComputer? = null,
    val modelProvider: String = "",
    val modelChoices: List<SettingsModelChoice> = emptyList(),
    /** Null while the computer has not said. */
    val fastReplies: Boolean? = null,
    val alerts: SettingsBotAlerts? = null,
    val backupModelsSupported: Boolean = true,
    val canEditProfile: Boolean = true,
    val canManageMembers: Boolean = true,
    val canEditModel: Boolean = true,
    val writableEnvironmentIds: Set<String>? = null,
)

enum class SettingsChannelPlatform { SLACK, DISCORD, TELEGRAM }

data class SettingsChannel(
    val platform: SettingsChannelPlatform,
    val connected: Boolean,
    val workspaceLabel: String = "",
    val connectionId: String = platform.name.lowercase(),
    val status: SettingsChannelStatus = if (connected) SettingsChannelStatus.CONNECTED else SettingsChannelStatus.DISABLED,
    val modeLabel: String = "1-Click OAuth",
    val accessLabel: String = "Linked accounts only",
    val lastError: String? = null,
)

enum class SettingsConnectorStatus(val label: String) {
    PENDING_APPROVAL("Pending approval"),
    NEEDS_SIGN_IN("Needs sign-in"),
    NEEDS_RECONSENT("Needs re-consent"),
    CONNECTED("Connected"),
    ACTIVE("Active"),
    DISABLED("Disabled"),
    INSTALLING("Installing"),
    FAILED("Failed"),
    EXPIRED("Expired"),
    REFUSED("Refused"),
    UNREACHABLE("Unreachable"),
    DEGRADED("Degraded"),
    STOPPED("Stopped"),
    UNKNOWN("Unknown"),
}

enum class SettingsConnectorAccess(val label: String) { OFF("Off"), READ("Read"), READ_WRITE("Read & Write") }

data class SettingsConnector(
    val id: String,
    val name: String,
    val status: SettingsConnectorStatus,
    val access: SettingsConnectorAccess,
    val enabled: Boolean = status != SettingsConnectorStatus.DISABLED,
    val healthDetail: String? = null,
    val oauthSupported: Boolean = false,
    val signedIn: Boolean = false,
    /** False when the computer did not say what the selected bot may do, so no level is shown as chosen. */
    val accessKnown: Boolean = true,
    /** Its sign-in needs a clear yes first and, until GOAT has its own Google client, the person's own client. */
    val googleWorkspace: Boolean = false,
    /** Nobody can sign in to it yet, so the page offers no way to. */
    val unavailable: Boolean = false,
    /** Signing out deletes its data on the computer, and this app cannot say so first (ConnectAppsInput.googleDisconnectNeedsComputer). */
    val signOutOnComputer: Boolean = false,
) {
    /** The release gate for Google apps is shut on this computer: it can be turned off and signed out, never turned on or allowed more. */
    val isGoogleShut: Boolean get() = googleWorkspace && unavailable
}

data class SettingsConnectorApproval(
    val id: String,
    val name: String,
    val kind: SettingsConnectorApprovalKind = SettingsConnectorApprovalKind.INSTALL,
    val approvalHash: String = "",
    val connectorId: String = "",
    val originBotName: String? = null,
    val originRole: String? = null,
    val originThreadId: String? = null,
    val fromLabel: String = "",
    val to: List<String> = emptyList(),
    val cc: List<String> = emptyList(),
    val bcc: List<String> = emptyList(),
    val attachmentNames: List<String> = emptyList(),
    val subject: String = "",
    val bodyPreview: String = "",
    val serverUrl: String? = null,
    val command: String? = null,
    val allowedDomains: List<String> = emptyList(),
    val scopes: List<String> = emptyList(),
    val readToolCount: Int = 0,
    val writeToolCount: Int = 0,
    val externalSendToolCount: Int = 0,
    val accountId: String = "",
    val target: String? = null,
    val actionClass: SettingsActionClass? = null,
    /** Why the computer held the action, as its wire value. */
    val heldReason: String = "",
    val allowedScopes: Set<SettingsApprovalScope> = emptySet(),
    val expiresAtMs: Long? = null,
    /** False for a request to add a Google app that cannot be connected yet. It can still be refused. */
    val canApprove: Boolean = true,
)

data class SettingsScheduledTask(val id: String, val title: String, val scheduleLabel: String, val enabled: Boolean)

fun settingsWeekdayLabel(days: Set<Int>): String {
    if (days.containsAll(setOf(0, 1, 2, 3, 4, 5, 6))) return "Every day"
    if (days == setOf(1, 2, 3, 4, 5)) return "Weekdays"
    val names = listOf("Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat")
    return listOf(1, 2, 3, 4, 5, 6, 0).filter { it in days }.joinToString(", ") { names[it] }
}

data class SettingsMemoryItem(
    val id: String,
    val text: String,
    val scope: String,
    val forgetPending: Boolean = false,
    val environmentId: String? = null,
    val path: String = "",
    val imported: Boolean = false,
    val deviceId: String? = null,
)

data class SettingsArchivedThread(
    val id: String,
    val title: String,
    val machine: String,
    val archivedAtMillis: Long,
    val environmentId: String = "",
    val projectTitle: String = "",
    val branch: String? = null,
    val canOperate: Boolean = true,
    val isRemoteMachine: Boolean = false,
    /** The computer in between passes delete and unarchive on (host_status.remoteDeleteArchive). */
    val remoteDeleteArchive: Boolean = false,
) {
    val isOperable: Boolean get() = canOperate && (!isRemoteMachine || remoteDeleteArchive)
}

data class SettingsProviderAccount(
    val id: String,
    val providerName: String,
    val accountLabel: String,
    val signedIn: Boolean,
    val environmentId: String? = null,
)

enum class SettingsDefaultWorkspace(val label: String) {
    INHERIT("Inherit"),
    LOCAL("Local"),
    NEW_WORKTREE("New worktree"),
}

enum class SettingsDefaultPermissions(val label: String) {
    SUPERVISED("Supervised"),
    AUTO_ACCEPT_EDITS("Auto-accept edits"),
    AUTO("Auto"),
    FULL_ACCESS("Full access"),
}

enum class SettingsResponseStreaming(val label: String) {
    AFTER_THE_TURN("After the turn"),
    FINISHED_PARAGRAPHS("Finished paragraphs"),
}

data class SettingsServerControls(
    val defaultWorkspace: SettingsDefaultWorkspace = SettingsDefaultWorkspace.INHERIT,
    val worktreeSubmodules: si.goat.mobile.features.settings.pages.ServerWorktreeSubmodules = si.goat.mobile.features.settings.pages.ServerWorktreeSubmodules.INHERIT,
    val defaultPermissions: SettingsDefaultPermissions = SettingsDefaultPermissions.FULL_ACCESS,
    val automaticallyPull: Boolean = false,
    val removeAgentCredits: Boolean = false,
    val newWorktreesStartFromOrigin: Boolean = false,
    val finalConfirm: Boolean = false,
    val responseStreaming: SettingsResponseStreaming = SettingsResponseStreaming.AFTER_THE_TURN,
    val enableAgentBrowserAccess: Boolean = true,
    val blockedBrowserHosts: List<String> = emptyList(),
    val enableCua: Boolean = false,
    /** Strictly read-only on mobile (`PR #6859/#6753`); null until confirmed from host settings. */
    val cuaStrictInputGuards: Boolean? = null,
    /**
     * Where browser captures hide secrets: "all", "skip-localhost" or "off"; null until the host reports it. Read-only
     * here: the host takes this change only from its own app (phone_policy.rs).
     */
    val browserCaptureRedaction: String? = null,
    val cuaAllowedApps: List<String> = emptyList(),
    val disabledBuiltInSkills: List<String> = emptyList(),
    val disabledGlobalSkills: List<String> = emptyList(),
    val agentToolListing: si.goat.mobile.features.settings.pages.ServerAgentToolListing = si.goat.mobile.features.settings.pages.ServerAgentToolListing.CORE,
    val keepAwake: Boolean = false,
    val automaticServerUpdates: Boolean = false,
    val shareUsageData: Boolean = false,
)

data class SettingsEnvironmentCache(val id: String, val label: String, val bytes: Long)

fun formatBytes(bytes: Long): String {
    fun number(value: Double, digits: Int): String = String.format(Locale.US, "%." + digits + "f", value)
    if (bytes < 1024) return "$bytes B"
    if (bytes < 1024 * 1024) {
        val digits = if (bytes < 10 * 1024) 1 else 0
        return number(bytes / 1024.0, digits) + " KB"
    }
    val digits = if (bytes < 10L * 1024 * 1024) 1 else 0
    return number(bytes / (1024.0 * 1024.0), digits) + " MB"
}

object StorageBytes {
    fun format(bytes: Long): String = formatBytes(bytes)
}

/** About GOAT 2 data. RN's app-update rows are not ported (owner ruling), so there is no update status. */
data class SettingsAboutState(val versionLabel: String = "2.0.0")

data class SettingsLicense(val packageName: String, val license: String, val group: String)

enum class SettingsAccountPlan(val label: String) {
    ULTRA("Ultra"),
    PRO("Pro"),
    FREE("Free"),
    WAITLIST("Waitlist"),
}

data class SettingsDeletionStep(
    val step: String,
    val status: String,
    val detail: String? = null,
)

data class SettingsWebSession(
    val sessionId: String,
    val origin: String,
    val browserLabel: String? = null,
    val ipRegion: String? = null,
    val connected: Boolean = true,
    val remainingLabel: String = "Active",
)

enum class SettingsAccountBusyAction { LOGOUT, UNBIND }

data class SettingsAccountState(
    val signedIn: Boolean,
    val displayName: String,
    val email: String,
    val accountId: String,
    val providerLabel: String,
    val plan: SettingsAccountPlan,
    val meshBound: Boolean,
    val machineName: String,
    val deletionPending: Boolean,
    val activeRunsCount: Int,
    val deleted: Boolean = false,
    val deletionInFlight: Boolean = false,
    val statusLoading: Boolean = false,
    val statusLoaded: Boolean = true,
    val statusError: String? = null,
    val pendingDeletionEmail: String? = null,
    val pendingDeletionAccountId: String? = null,
    val deletionHold: Boolean = false,
    val deletedMeshStillBound: Boolean = false,
    val partialWarnings: List<SettingsDeletionStep> = emptyList(),
    val deletionSteps: List<SettingsDeletionStep> = emptyList(),
    val hasEarlyAccess: Boolean = true,
) {
    fun maskedAccountId(revealed: Boolean): String {
        if (revealed) return accountId
        return maskAccountId(accountId)
    }

    companion object {
        /** Masks an account ID matching RN goat2AccountClient.ts:123-127. */
        fun maskAccountId(raw: String): String {
            val trimmed = raw.trim()
            if (trimmed.length <= 10) return trimmed
            return trimmed.take(minOf(5, trimmed.length - 4)) + "\u2022\u2022\u2022\u2022" + trimmed.takeLast(4)
        }
    }
}

data class SettingsPairedDevice(
    val id: String,
    val name: String,
    val platformLabel: String,
    val isMeshComputer: Boolean,
    val isCurrent: Boolean,
    val revoked: Boolean = false,
    val connected: Boolean = false,
) {
    val displayName: String get() = name.trim().ifEmpty { "Unnamed device" }

    fun subtitle(): String {
        if (isMeshComputer) return "Mesh computer"
        val platform = when (platformLabel.trim().lowercase(Locale.ROOT)) {
            "ios" -> "iOS"
            "android" -> "Android"
            else -> platformLabel.trim().ifEmpty { "Mobile" }
        }
        val state = if (connected && !revoked) "Connected" else "Paired phone"
        return "$platform · $state"
    }
}

data class SettingsDeletionForm(
    val acknowledged: Boolean = false,
    val email: String = "",
    val phrase: String = "",
    val submitting: Boolean = false,
)

object SettingsAccountDeletion {
    const val REQUIRED_PHRASE = "DELETE ACCOUNT"
    const val CHECKBOX = "I understand that deleting my GOAT Cloud account is permanent and cannot be undone."
    const val PHRASE_LABEL = "Type DELETE ACCOUNT to confirm"

    fun emailLabel(email: String): String = "Type your account email ($email)"

    fun title(pending: Boolean): String = if (pending) "Complete account deletion" else "Delete account"

    fun buttonLabel(pending: Boolean, submitting: Boolean, checking: Boolean): String = when {
        checking -> "Checking deletion status…"
        submitting -> "Deleting account…"
        pending -> "Retry completing deletion"
        else -> "Permanently delete account"
    }

    fun primaryEnvironment(environments: List<SettingsEnvironment>): SettingsEnvironment? {
        val goat2 = environments.filter { it.kind == SettingsEnvironmentKind.GOAT2 }
        return goat2.firstOrNull { it.connected } ?: goat2.firstOrNull()
    }

    /** Deleting the account here goes through a computer. Without a connected one the website is the way that works now. */
    fun needsWebsite(environments: List<SettingsEnvironment>): Boolean = primaryEnvironment(environments)?.connected != true

    fun canSubmit(
        account: SettingsAccountState,
        form: SettingsDeletionForm,
        hasPrimaryEnvironment: Boolean,
        hasTarget: Boolean,
        inFlight: Boolean,
    ): Boolean {
        if (!hasPrimaryEnvironment || !hasTarget) return false
        if (!account.signedIn && !account.deletionPending) return false
        if (inFlight || form.submitting) return false
        if (!form.acknowledged) return false
        if (form.phrase != REQUIRED_PHRASE) return false
        val expected = account.email.trim()
        val requireEmail = !account.deletionPending && expected.isNotEmpty()
        if (requireEmail && !form.email.trim().equals(expected, ignoreCase = true)) return false
        return true
    }

    fun stepLabel(id: String): String = when (id) {
        "cloud_account", "delete_cloud_account", "remote_delete" -> "Cloud account"
        "relay", "relay_revoke", "revoke_relay" -> "Relay access"
        "push_tokens", "revoke_push_tokens" -> "Push tokens"
        "mesh_unbind", "unbind_mesh" -> "Mesh binding"
        "local_logout", "sign_out" -> "Local session"
        else -> id.replace(Regex("[_-]+"), " ")
    }

    fun stepStatus(raw: String): String = when (raw) {
        "ok", "done", "completed", "succeeded" -> "Done"
        "skipped" -> "Skipped"
        "pending", "in_progress" -> "In progress"
        "failed", "error" -> "Failed"
        else -> raw.replace(Regex("[_-]+"), " ")
    }

    /** Formats a deletion step's status and optional detail matching RN SettingsAccountDeleteRouteScreen.tsx:347. */
    fun stepDetailText(step: SettingsDeletionStep): String {
        val statusLabel = stepStatus(step.status)
        val detail = step.detail?.trim().orEmpty()
        return if (detail.isEmpty()) statusLabel else "$statusLabel \u00b7 $detail"
    }
}

enum class SettingsChecklistRecoveryAction {
    NONE,
    RESUME,
    ADVANCE,
    ESCAPE_HATCH,
}

data class SettingsChecklistPrefs(
    val dismissed: Boolean = false,
    val recoveryAction: SettingsChecklistRecoveryAction = SettingsChecklistRecoveryAction.NONE,
    val skippedStepIds: Set<String> = emptySet(),
)

data class SettingsSuiteSnapshot(
    val environments: List<SettingsEnvironment> = emptyList(),
    val hasCloudConfig: Boolean = false,
    val goatConnectEnabled: Boolean = false,
    val legacyPrimarySelection: Boolean = false,
    val projectGroups: List<SettingsProjectGroup> = emptyList(),
    val hubInputs: SettingsHubInputs = SettingsHubInputs(),
    val account: SettingsAccountState,
    val devices: List<SettingsPairedDevice> = emptyList(),
    val machines: List<SettingsMachine> = emptyList(),
    val hubDevices: List<SettingsHubDevice> = emptyList(),
    val appearance: SettingsAppearancePrefs = SettingsAppearancePrefs(),
    val dynamicColorAvailable: Boolean = false,
    val locale: SettingsLocale = SettingsLocale.SYSTEM,
    val keyboard: SettingsKeyboardPrefs = SettingsKeyboardPrefs(),
    val notifications: SettingsNotificationPrefs = SettingsNotificationPrefs(),
    val decisions: List<SettingsDecisionItem> = emptyList(),
    val grouping: SettingsProjectGrouping = SettingsProjectGrouping.REPOSITORY,
    val threadBehavior: SettingsThreadBehaviorPrefs = SettingsThreadBehaviorPrefs(),
    val followUp: SettingsFollowUpBehavior = SettingsFollowUpBehavior.STEER,
    val archived: List<SettingsArchivedThread> = emptyList(),
    val memory: List<SettingsMemoryItem> = emptyList(),
    val memoryConfigByEnvironment: Map<String, si.goat.mobile.features.settings.memory.SettingsMemoryV2Config> = emptyMap(),
    val memoryFactsByEnvironment: Map<String, si.goat.mobile.features.settings.memory.SettingsMemoryFacts> = emptyMap(),
    val goatBot: SettingsGoatBotPrefs = SettingsGoatBotPrefs(),
    val channels: List<SettingsChannel> = emptyList(),
    val connectors: List<SettingsConnector> = emptyList(),
    val connectorApprovals: List<SettingsConnectorApproval> = emptyList(),
    val connectorGrants: List<SettingsConnectorGrant> = emptyList(),
    /** The bot whose access the connectors show. */
    val connectorBotId: String? = null,
    /** False for a computer behind another one: connector requests would reach that other computer instead. */
    val connectorsReachable: Boolean = true,
    /** True when the last connectors snapshot read failed or could not reach the host (never claim empty when unknown). */
    val connectorsLoadFailed: Boolean = false,
    /** The exact host environment id whose connector grants are displayed in this snapshot. */
    val connectorsEnvironmentId: String? = null,
    val scheduledTasks: List<SettingsScheduledTask> = emptyList(),
    val providers: List<SettingsProviderAccount> = emptyList(),
    val server: SettingsServerControls = SettingsServerControls(),
    val caches: List<SettingsEnvironmentCache> = emptyList(),
    val about: SettingsAboutState = SettingsAboutState(),
    val licenses: List<SettingsLicense> = emptyList(),
    val webSessions: List<SettingsWebSession> = emptyList(),
    val webSessionsLoading: Boolean = false,
    val webSessionsError: String? = null,
    val webSessionsPendingRevokeNotice: Boolean = false,
    val microphoneAvailable: Boolean = true,
    val checklist: SettingsChecklistPrefs = SettingsChecklistPrefs(),
    val hubFailover: SettingsHubFailoverState = SettingsHubFailoverState(),
    val voiceModelsByEnvironment: Map<String, SettingsVoiceEnvironmentState> = emptyMap(),
)
