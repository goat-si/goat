package si.goat.mobile.features.settings.notifications

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.R
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.pages.notifications

/**
 * This device's lock-screen preview choice, the app's [AppPreferences.notificationPrivacy]. Whatever posts local alerts
 * reads that same preference and words a [NotificationPrivacyMode.SAFE_GENERIC] alert as RN formatPrivateLocalTitleBody
 * does (phoneAlerts.ts): title "GOAT" and the notifications_generic_* text of its kind, never a thread, bot or message.
 */
interface SettingsLockScreenPreviewStore {
    val current: NotificationPrivacyMode
    /** Changes made elsewhere, so the switch follows them (RN useAtomValue(mobilePreferencesAtom)); null when none come. */
    val updates: Flow<NotificationPrivacyMode>? get() = null
    suspend fun setPreview(mode: NotificationPrivacyMode): CoreActionResult
}

class InMemoryLockScreenPreviewStore(
    initial: NotificationPrivacyMode = NotificationPrivacyMode.SAFE_GENERIC,
) : SettingsLockScreenPreviewStore {
    override var current: NotificationPrivacyMode = initial
        private set

    override suspend fun setPreview(mode: NotificationPrivacyMode): CoreActionResult {
        current = mode
        return CoreActionResult.Accepted
    }
}

/** The lock-screen preview choice of a core client (persisted by its AppPreferencesStore). */
fun GoatCoreClient.settingsLockScreenStore(): SettingsLockScreenPreviewStore {
    val client = this
    return object : SettingsLockScreenPreviewStore {
        override val current: NotificationPrivacyMode get() = client.preferences.value.notificationPrivacy
        override val updates: Flow<NotificationPrivacyMode> =
            client.preferences.map { it.notificationPrivacy }.distinctUntilChanged()
        override suspend fun setPreview(mode: NotificationPrivacyMode) = client.setNotificationPrivacy(mode)
    }
}

/**
 * Which agents may alert at all, a setting of the paired computer (RN HostNotificationSettings.agentScope). The
 * computer applies it to pushes, this phone's alerts, the badge and desktop banners.
 */
enum class SettingsAgentAlertScope(
    val wire: String,
    val label: String,
    val description: String,
) {
    ALL_AGENTS("all_agents", "All agents", "Your threads, your bots and agents others share with you."),
    OWNED_AGENTS_ONLY("owned_agents_only", "Only my agents", "Only your own threads and your own bots.");

    companion object {
        // W2A's parity vocabulary aliases the existing Wave12F5 value without adding a third choice.
        val ONLY_MY_AGENTS: SettingsAgentAlertScope get() = OWNED_AGENTS_ONLY
    }
}

/** Why the last "Alerts from agents" save did not stick (RN GoatBotLocalNotificationsSettings.tsx AgentAlertScopeSection). */
sealed interface SettingsAgentScopeError {
    /** The computer acknowledged the save but kept its old value: it predates the setting. */
    data object UpdateComputer : SettingsAgentScopeError
    /** The computer did not answer the save or its read-back. */
    data object NotSaved : SettingsAgentScopeError
    data class Message(val text: String) : SettingsAgentScopeError
}

/**
 * The R12-01 strings of Settings > Notifications from RN's catalogs. The Android strings.xml catalogs carry them under
 * the keys the iOS catalog shares (apps/mobile-ios/Resources/Localizable.xcstrings); these defaults are the English.
 */
data class SettingsNotificationsCopy(
    val hideLockScreenContent: String = "Hide message content on lock screen",
    val hideLockScreenContentDetail: String =
        "Alerts on this device show only GOAT and the kind of update. Turn off to show thread names and message previews.",
    val alertsFromAgents: String = "Alerts from agents",
    val agentScopeAll: String = "All agents",
    val agentScopeAllDetail: String = "Your threads, your bots and agents others share with you.",
    val agentScopeOwned: String = "Only my agents",
    val agentScopeOwnedDetail: String = "Only your own threads and your own bots.",
    val agentScopeUpdateComputer: String = "Update this computer to choose which agents alert you.",
    val hostSettingNotSaved: String = "The computer did not save the setting.",
) {
    fun errorText(error: SettingsAgentScopeError): String = when (error) {
        SettingsAgentScopeError.UpdateComputer -> agentScopeUpdateComputer
        SettingsAgentScopeError.NotSaved -> hostSettingNotSaved
        is SettingsAgentScopeError.Message -> error.text
    }

    companion object {
        val ENGLISH = SettingsNotificationsCopy()
    }
}

@Composable
internal fun rememberSettingsNotificationsCopy(): SettingsNotificationsCopy = SettingsNotificationsCopy(
    hideLockScreenContent = stringResource(R.string.notifications_lock_screen_hide_title),
    hideLockScreenContentDetail = stringResource(R.string.notifications_lock_screen_hide_detail),
    alertsFromAgents = stringResource(R.string.notifications_agent_alerts_title),
    agentScopeAll = stringResource(R.string.notifications_agent_scope_all),
    agentScopeAllDetail = stringResource(R.string.notifications_agent_scope_all_detail),
    agentScopeOwned = stringResource(R.string.notifications_agent_scope_owned),
    agentScopeOwnedDetail = stringResource(R.string.notifications_agent_scope_owned_detail),
    agentScopeUpdateComputer = stringResource(R.string.notifications_agent_scope_update_host),
    hostSettingNotSaved = stringResource(R.string.settings_host_setting_not_saved),
)

/**
 * The two R12-01 controls of Settings > Notifications. The lock-screen switch writes this device's preference and
 * never asks the computer. "Alerts from agents" saves through [SettingsSuiteService.setAgentAlertScope], one save at
 * a time, showing the chosen option while it saves and the computer's read-back after.
 */
internal class SettingsNotificationPrivacyController(
    private val state: MutableStateFlow<SettingsSuiteUiState>,
    private val service: SettingsSuiteService,
    private val store: SettingsLockScreenPreviewStore,
    private val scope: CoroutineScope,
    private val writeMutex: Mutex,
    private val onSnapshotStored: () -> Unit,
) {
    /** Handles [mutation] when it is one of these controls; false leaves it to the caller. */
    fun handle(mutation: SettingsMutation): Boolean = when {
        mutation.deliveryControlId() != null -> {
            // A new delivery save clears the last one's error, as RN does when it saves (setError(null)).
            state.update { it.copy(hostDeliveryError = null) }
            false
        }
        mutation is SettingsMutation.Toggle && mutation.id == SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN -> {
            setLockScreenPreview(if (mutation.value) NotificationPrivacyMode.SAFE_GENERIC else NotificationPrivacyMode.FULL)
            true
        }
        mutation is SettingsMutation.Choose && mutation.id == SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE -> {
            SettingsAgentAlertScope.entries.getOrNull(mutation.index)?.let(::saveAgentScope)
            true
        }
        else -> false
    }

    /**
     * The state after [mutation] was refused with [message]. A delivery control's error goes inside Delivery & quiet
     * hours, the not-saved text standing in when the computer gave none (RN HostNotificationSettingsSection.tsx:137,
     * 156-160); any other error stays the page banner.
     */
    fun failed(current: SettingsSuiteUiState, mutation: SettingsMutation, message: String): SettingsSuiteUiState =
        if (mutation.deliveryControlId() == null) {
            current.copy(actionErrorMessage = message)
        } else {
            current.copy(
                hostDeliveryError = if (message.isBlank()) SettingsAgentScopeError.NotSaved else SettingsAgentScopeError.Message(message),
            )
        }

    private fun SettingsMutation.deliveryControlId(): String? = when (this) {
        is SettingsMutation.Toggle -> id
        is SettingsMutation.Choose -> id
        else -> null
    }?.takeIf { it in DELIVERY_CONTROL_IDS }

    private companion object {
        val DELIVERY_CONTROL_IDS = setOf(
            SettingsControlIds.NOTIFICATIONS_QUIET,
            SettingsControlIds.NOTIFICATIONS_QUIET_PRESET,
            SettingsControlIds.NOTIFICATIONS_NEEDS_YOU,
            SettingsControlIds.NOTIFICATIONS_ONLY_AWAY,
            SettingsControlIds.NOTIFICATIONS_FINISHED,
            SettingsControlIds.NOTIFICATIONS_GRACE,
        )
    }

    /** The app preference write; the page then shows what the preference holds, with the reason when it was refused. */
    private fun setLockScreenPreview(mode: NotificationPrivacyMode) {
        state.update { current ->
            val nextLoadState = (current.loadState as? SettingsSuiteLoadState.Loaded)?.let { loaded ->
                SettingsSuiteLoadState.Loaded(
                    loaded.snapshot.copy(
                        notifications = loaded.snapshot.notifications.copy(lockScreenHideContent = mode != NotificationPrivacyMode.FULL),
                    ),
                )
            } ?: current.loadState
            current.copy(lockScreenPreview = mode, loadState = nextLoadState)
        }
        scope.launch {
            val error = when (val result = store.setPreview(mode)) {
                CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
                is CoreActionResult.Unavailable -> result.reason
                is CoreActionResult.Rejected -> result.message
            }
            state.update { current ->
                val nextLoadState = (current.loadState as? SettingsSuiteLoadState.Loaded)?.let { loaded ->
                    SettingsSuiteLoadState.Loaded(
                        loaded.snapshot.copy(
                            notifications = loaded.snapshot.notifications.copy(lockScreenHideContent = mode != NotificationPrivacyMode.FULL),
                        ),
                    )
                } ?: current.loadState
                current.copy(
                    lockScreenPreview = store.current,
                    loadState = nextLoadState,
                    actionErrorMessage = error ?: current.actionErrorMessage,
                )
            }
        }
    }

    private fun saveAgentScope(next: SettingsAgentAlertScope) {
        val current = state.value
        val notifications = (current.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot?.notifications ?: return
        val shown = current.agentScopePending ?: notifications.agentScope ?: return
        if (!notifications.canWriteNotifications || current.agentScopeSaving || next == shown) return
        state.update {
            it.copy(agentScopeSaving = true, agentScopePending = next, agentScopeError = null, activeMutations = it.activeMutations + 1)
        }
        scope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.setAgentAlertScope(next)) {
                        is M4CResult.Success -> {
                            val saved = result.value.notifications.agentScope
                            if (saved != null) onSnapshotStored()
                            state.update {
                                when {
                                    saved == next -> it.copy(loadState = SettingsSuiteLoadState.Loaded(result.value))
                                    saved != null -> it.copy(
                                        loadState = SettingsSuiteLoadState.Loaded(result.value),
                                        agentScopeError = SettingsAgentScopeError.UpdateComputer,
                                    )
                                    else -> it.copy(agentScopeError = SettingsAgentScopeError.NotSaved)
                                }
                            }
                        }
                        is M4CResult.Failure -> state.update {
                            val message = result.error.message
                            it.copy(
                                agentScopeError = if (message.isBlank()) {
                                    SettingsAgentScopeError.NotSaved
                                } else {
                                    SettingsAgentScopeError.Message(message)
                                },
                            )
                        }
                    }
                }
            } finally {
                state.update { it.copy(agentScopeSaving = false, agentScopePending = null, activeMutations = it.activeMutations - 1) }
            }
        }
    }
}
