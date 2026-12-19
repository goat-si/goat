package si.goat.mobile.ui.features.pairing

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PairingInputMode

/**
 * Unidirectional state machine for pairing links/codes/QR, host route status, multi-machine
 * switcher, reconnect/offline/auth-expired recovery, and cutover migration retry.
 */
class PairingViewModel(
    private val coreClient: GoatCoreClient,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    private val onRetryCutover: () -> Unit,
    private val isPreviewDemoActive: Boolean = false,
    private val scope: CoroutineScope,
) {
    private data class LocalInputState(
        val inputMode: PairingInputMode = PairingInputMode.PAIRING_URL,
        val rawInput: String = "",
        val isSubmitting: Boolean = false,
        val showHostSwitcherSheet: Boolean = false,
        val feedbackMessage: String? = null,
        val feedbackIsError: Boolean = false,
    )

    private val local = MutableStateFlow(LocalInputState())

    val uiState: StateFlow<PairingUiState> = combine(
        coreClient.workspace,
        coreClient.pairingState,
        cutoverStateFlow,
        local,
    ) { workspace, pairing, cutover, localState ->
        PairingUiState(
            penChannel = coreClient.penChannel,
            inputMode = localState.inputMode,
            rawInput = localState.rawInput,
            isSubmitting = localState.isSubmitting,
            showHostSwitcherSheet = localState.showHostSwitcherSheet,
            feedbackMessage = localState.feedbackMessage,
            feedbackIsError = localState.feedbackIsError,
            connectionState = workspace.connectionState,
            pairingState = pairing,
            hosts = workspace.hosts,
            activeHost = workspace.hosts.firstOrNull { it.isActive },
            cutoverState = cutover,
            isPreviewDemoActive = isPreviewDemoActive,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = PairingUiState(
            penChannel = coreClient.penChannel,
            connectionState = coreClient.workspace.value.connectionState,
            pairingState = coreClient.pairingState.value,
            hosts = coreClient.workspace.value.hosts,
            activeHost = coreClient.workspace.value.hosts.firstOrNull { it.isActive },
            cutoverState = cutoverStateFlow.value,
            isPreviewDemoActive = isPreviewDemoActive,
        ),
    )

    fun selectInputMode(mode: PairingInputMode) {
        local.update { it.copy(inputMode = mode, feedbackMessage = null, feedbackIsError = false) }
    }

    fun updateRawInput(value: String) {
        local.update { it.copy(rawInput = value, feedbackMessage = null, feedbackIsError = false) }
    }

    fun openHostSwitcher() {
        local.update { it.copy(showHostSwitcherSheet = true) }
    }

    fun dismissHostSwitcher() {
        local.update { it.copy(showHostSwitcherSheet = false) }
    }

    fun dismissFeedback() {
        local.update { it.copy(feedbackMessage = null, feedbackIsError = false) }
    }

    fun submitPairingPayload(overridePayload: String? = null) {
        val payload = (overridePayload ?: local.value.rawInput).trim()
        if (payload.isEmpty()) {
            local.update {
                it.copy(
                    feedbackMessage = "Enter a GOAT 2 pairing URL, QR payload, or manual code.",
                    feedbackIsError = true,
                )
            }
            return
        }
        scope.launch {
            local.update { it.copy(isSubmitting = true, feedbackMessage = null) }
            when (val result = coreClient.submitPairingLink(payload)) {
                CoreActionResult.Accepted -> local.update {
                    it.copy(
                        rawInput = "",
                        isSubmitting = false,
                        feedbackMessage = "Host paired and connected.",
                        feedbackIsError = false,
                    )
                }
                is CoreActionResult.QueuedOffline -> local.update {
                    it.copy(isSubmitting = false, feedbackMessage = result.message, feedbackIsError = false)
                }
                is CoreActionResult.Unavailable -> local.update {
                    it.copy(isSubmitting = false, feedbackMessage = result.reason, feedbackIsError = true)
                }
                is CoreActionResult.Rejected -> local.update {
                    it.copy(isSubmitting = false, feedbackMessage = result.message, feedbackIsError = true)
                }
            }
        }
    }

    fun switchHost(hostId: String) {
        scope.launch {
            when (val result = coreClient.switchActiveHost(hostId)) {
                CoreActionResult.Accepted -> local.update {
                    it.copy(
                        showHostSwitcherSheet = false,
                        feedbackMessage = "Switched active host.",
                        feedbackIsError = false,
                    )
                }
                is CoreActionResult.Unavailable -> local.update {
                    it.copy(showHostSwitcherSheet = false, feedbackMessage = result.reason, feedbackIsError = true)
                }
                is CoreActionResult.Rejected -> local.update {
                    it.copy(showHostSwitcherSheet = false, feedbackMessage = result.message, feedbackIsError = true)
                }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun reconnectActiveHost() {
        scope.launch {
            when (val result = coreClient.reconnectActiveHost()) {
                CoreActionResult.Accepted -> local.update {
                    it.copy(feedbackMessage = "Reconnected to active host.", feedbackIsError = false)
                }
                is CoreActionResult.Unavailable -> local.update {
                    it.copy(feedbackMessage = result.reason, feedbackIsError = true)
                }
                is CoreActionResult.Rejected -> local.update {
                    it.copy(feedbackMessage = result.message, feedbackIsError = true)
                }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun retryCutoverMigration() {
        onRetryCutover()
    }
}
