package si.goat.mobile.features.settings.notifications

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsNotificationPermission
import si.goat.mobile.features.settings.SettingsNotificationPrefs
import si.goat.mobile.features.settings.pages.SettingsPageSection
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.pages.notifications

/**
 * Notifications settings helpers, quiet window presets, and preview mutation handler.
 * RN truth:
 * - apps/mobile/src/features/settings/SettingsNotificationsRouteScreen.tsx:7-20
 * - apps/mobile/src/features/settings/GoatBotLocalNotificationsSettings.tsx:19-112
 * - apps/mobile/src/features/settings/HostNotificationSettingsSection.tsx:24-232
 */
enum class SettingsReturnKeyBehavior(val label: String, val description: String) {
    SEND_MESSAGE("Send message", "Return sends the message. Shift-Return inserts a new line."),
    INSERT_NEW_LINE("Insert new line", "Return inserts a new line. Command-Return sends the message."),
}

data class SettingsKeyboardPrefs(
    val returnKey: SettingsReturnKeyBehavior = SettingsReturnKeyBehavior.SEND_MESSAGE,
    val promptSuggestions: Boolean = true,
)

data class SettingsQuietWindowPreset(
    val start: String,
    val end: String,
) {
    val label: String get() = "$start – $end"
}

object SettingsNotificationsModel {
    const val ALLOW_LABEL = "Allow notifications"
    const val ALLOW_SUBTITLE = "GOAT has not asked for notification permission on this device yet."
    const val OPEN_SYSTEM_LABEL = "Open system notification settings"
    const val OPEN_SYSTEM_SUBTITLE =
        "Notifications are off in system settings. Enable them there and return here to refresh automatically."
    const val SEND_TEST_LABEL = "Send test notification"
    const val TEST_SENT_SUBTITLE = "Test notification sent."
    const val TEST_FAILED_MESSAGE = "Could not send a test notification."
    const val PERMISSION_FAILED_MESSAGE = "Could not request notification permission."
    const val PERMISSION_DENIED_MESSAGE = "Allow notifications for GOAT in system settings."
    const val QUIET_WINDOW_LABEL = "Quiet window"

    /** RN HostNotificationSettingsSection.tsx:24-29. */
    val QUIET_WINDOW_PRESETS: List<SettingsQuietWindowPreset> = listOf(
        SettingsQuietWindowPreset("22:00", "08:00"),
        SettingsQuietWindowPreset("23:00", "07:00"),
        SettingsQuietWindowPreset("21:00", "07:00"),
        SettingsQuietWindowPreset("00:00", "08:00"),
    )

    fun selectedQuietPresetIndex(start: String, end: String): Int {
        val index = QUIET_WINDOW_PRESETS.indexOfFirst { it.start == start && it.end == end }
        return if (index >= 0) index else 0
    }

    /** RN GoatBotLocalNotificationsSettings.tsx:28. */
    fun botAlertsEnabled(prefs: SettingsNotificationPrefs): Boolean =
        prefs.botAlertsOnDevice && prefs.permission == SettingsNotificationPermission.ENABLED

    /** RN HostNotificationSettingsSection.tsx:68-70, 98-100: host block hides when disconnected. */
    fun isHostConnected(snapshot: SettingsSuiteSnapshot): Boolean =
        snapshot.environments.any { it.connected }
}

internal fun applyNotificationsPreviewMutation(
    snapshot: SettingsSuiteSnapshot,
    mutation: SettingsMutation,
): M4CResult<SettingsSuiteSnapshot>? {
    if (mutation is SettingsMutation.Toggle && mutation.id == SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS) {
        if (!snapshot.notifications.canWriteNotifications) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Notifications cannot be changed on this computer."),
            )
        }
        val next = snapshot.notifications.copy(hidePreviews = mutation.value)
        snapshot.environments.firstOrNull { it.connected }?.id?.let { envId ->
            SettingsPreviewSuppression.record(envId, mutation.value)
        }
        return M4CResult.Success(snapshot.copy(notifications = next))
    }
    if (mutation is SettingsMutation.Choose && mutation.id == SettingsControlIds.NOTIFICATIONS_QUIET_PRESET) {
        val preset = SettingsNotificationsModel.QUIET_WINDOW_PRESETS.getOrNull(mutation.index)
            ?: return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Choice ${mutation.id} is outside the available options."),
            )
        val next = snapshot.notifications.copy(quietStart = preset.start, quietEnd = preset.end)
        return M4CResult.Success(snapshot.copy(notifications = next))
    }
    return null
}

/**
 * Reactive host-synced `hidePreviews` notification privacy mirror (`PR #6886`,
 * `HostNotificationSettings.hidePreviews`, canonical placeholder matching Rust
 * `REDACTED_NOTIFICATION_PREVIEW` in `crates/goat2-contracts/src/notifications.rs`).
 * Updated from live `subscribe_settings` frames and confirmed `update_settings` RPC responses.
 */
object SettingsPreviewSuppression {
    const val GENERIC_PREVIEW_PLACEHOLDER = "New update from GOAT"

    private val _hidePreviewsByEnv = MutableStateFlow<Map<String, Boolean>>(emptyMap())
    val hidePreviewsByEnv: StateFlow<Map<String, Boolean>> = _hidePreviewsByEnv.asStateFlow()

    fun record(environmentId: String, hidePreviews: Boolean) {
        val env = environmentId.trim()
        if (env.isEmpty()) return
        _hidePreviewsByEnv.update { current ->
            if (current[env] == hidePreviews) current else current + (env to hidePreviews)
        }
    }

    fun clearEnvironment(environmentId: String) {
        val env = environmentId.trim()
        if (env.isEmpty()) return
        _hidePreviewsByEnv.update { it - env }
    }

    fun shouldHidePreviews(environmentId: String?): Boolean {
        val env = environmentId?.trim().orEmpty()
        if (env.isEmpty()) return false
        return _hidePreviewsByEnv.value[env] == true
    }

    fun suppressPreviewText(
        environmentId: String?,
        rawPreview: String,
        genericPlaceholder: String = GENERIC_PREVIEW_PLACEHOLDER,
    ): String = if (shouldHidePreviews(environmentId)) genericPlaceholder else rawPreview

    internal fun resetForTesting() {
        _hidePreviewsByEnv.value = emptyMap()
    }
}

/**
 * "Alerts from agents" (R12-01, RN GoatBotLocalNotificationsSettings.tsx AgentAlertScopeSection): two choices with
 * their descriptions, shown once the computer reported its setting and while a computer is connected, disabled while
 * it cannot be written or a save runs. The option being saved shows until the computer answers.
 */
internal fun agentAlertScopeSection(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPageSection? {
    if (!SettingsNotificationsModel.isHostConnected(snapshot)) return null
    val prefs = snapshot.notifications
    val shown = ui.agentScopePending ?: prefs.agentScope ?: return null
    val copy = ui.notificationsCopy
    return SettingsPageSection(
        title = copy.alertsFromAgents,
        controls = listOf(
            SettingsControl.Choice(
                id = SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE,
                label = "",
                options = listOf(copy.agentScopeAll, copy.agentScopeOwned),
                selectedIndex = SettingsAgentAlertScope.entries.indexOf(shown),
                optionDescriptions = listOf(copy.agentScopeAllDetail, copy.agentScopeOwnedDetail),
                enabled = prefs.canWriteNotifications && !ui.agentScopeSaving,
            ),
        ),
        error = ui.agentScopeError?.let(copy::errorText),
    )
}
