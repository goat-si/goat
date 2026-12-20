package si.goat.mobile.features.pairing.flow

import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.pairing.NotificationStatus
import si.goat.mobile.features.pairing.pairing.PairingDiagnosis
import si.goat.mobile.features.pairing.pairing.PenIdentityState
import si.goat.mobile.features.pairing.pairing.PenMachine
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.navigation.GoatRouteParams

/** RN `ConnectionsNewRouteParams` (connectionsNewRouteHelpers.ts:15-27), read from the route's params. */
data class PairingRouteParams(
    val mode: String? = null,
    val pairingUrl: String? = null,
    val pen: String? = null,
    val autoConnect: String? = null,
    val routeFor: String? = null,
    val preferRoute: Boolean = false,
    val intent: String? = null,
    val replaceEnvironmentId: String? = null,
    val linkDelivery: String? = null,
) {
    /** RN `connectRouteIdentity`: the parts that make a new opening of the page. */
    val identity: List<String?> get() = listOf(mode, pairingUrl, pen, autoConnect, routeFor, intent, replaceEnvironmentId)

    companion object {
        fun from(params: GoatRouteParams) = PairingRouteParams(
            mode = params["mode"],
            pairingUrl = params["pairingUrl"],
            pen = params["pen"],
            autoConnect = params["autoConnect"],
            routeFor = params["routeFor"],
            preferRoute = params["preferRoute"] == "true" || params["preferRoute"] == "1",
            intent = params["intent"],
            replaceEnvironmentId = params["replaceEnvironmentId"],
            linkDelivery = params["linkDelivery"],
        )
    }
}

/** RN `PenPairingDeepLink` (penPairingLink.ts). */
sealed interface PenPairingDeepLink {
    data class Valid(val payload: String) : PenPairingDeepLink
    data object Invalid : PenPairingDeepLink
}

/** RN `resolvePenPairingDeepLink`: null when the route has no `pen` param. */
fun resolvePenPairingDeepLink(penParam: String?, channel: PenChannel?): PenPairingDeepLink? {
    if (penParam == null) return null
    val trimmed = penParam.trim()
    if (trimmed.isEmpty()) return PenPairingDeepLink.Invalid
    if (PairingInput.isPenPairingQrPayload(trimmed)) return PenPairingDeepLink.Valid(trimmed)
    val scheme = if (channel == PenChannel.DEV) "goat2-dev" else "goat2"
    val rebuilt = "$scheme://pair?pen=$trimmed"
    return if (PairingInput.isPenPairingQrPayload(rebuilt)) PenPairingDeepLink.Valid(rebuilt) else PenPairingDeepLink.Invalid
}

/** RN `penPairingInviteKey`: one invite's identity whatever form it arrived in. */
fun penPairingInviteKey(input: String): String {
    val trimmed = input.trim()
    return Regex("^[a-z0-9-]+://pair\\?pen=([A-Za-z0-9_-]+)$").find(trimmed)?.groupValues?.get(1) ?: trimmed
}

/** RN `pairingViewAfterAttempt`: after an inconclusive resume, show the saved attempt's actions again. */
fun pairingViewAfterAttempt(view: PenPairingView, resumedNodeId: String?): PenPairingView =
    if (resumedNodeId != null && view == PenPairingView.NotConfirmed) PenPairingView.PendingUnresolved(resumedNodeId) else view

enum class ManualField { HUB, PEN }

/** The incoming `goat2://pair?pen=` card (IncomingPenLinkCard): the invite's machine once inspected. */
data class IncomingPenLinkState(val link: PenPairingDeepLink, val inspecting: Boolean, val machine: String?)

/** RN `Dialog.alert` / `Dialog.confirm` calls of the page. */
sealed interface PairingDialog {
    /** confirmHubRemoval.ts: "Remove {hub}?". */
    data class RemoveOldHub(val hubLabel: String, val notice: String) : PairingDialog

    /** "Client not supported" (ConnectionsNewRouteScreen.tsx:697-704). */
    data class ClientNotSupported(val message: String) : PairingDialog

    /** "Camera access needed" (handleScanPress). */
    data object CameraAccessNeeded : PairingDialog

    /** "Cancel pairing?" while a Pen pairing runs (usePairingLifecycleGuards.ts). */
    data class CancelPairing(val inCodeOrChecking: Boolean) : PairingDialog
}

/** One-shot work the screen does for the view model. */
sealed interface PairingEffect {
    data class Haptic(val success: Boolean) : PairingEffect
    data object RequestCameraPermission : PairingEffect
    data object OpenAppSettings : PairingEffect
    data object RequestNotificationPermission : PairingEffect
    /** Clears a used pairing link from the clipboard (consumedPairingClipboard.ts, Android only). */
    data class ClearClipboardIfText(val text: String) : PairingEffect
    /** Scrolls the page to the pairing card at the top (`revealPairingCardAtTop`). */
    data object RevealTop : PairingEffect
    /** Scrolls the Advanced fields into view (`scrollManualInputIntoView`). */
    data object RevealManual : PairingEffect
    /** RN `leaveSettingsPage` / `StackActions.replace("Home")`: the pairing is done. */
    data object Leave : PairingEffect
}

/** RN `ConnectionsNewRouteScreen` state, plus the values it derives each render. */
data class PairingRouteUiState(
    val intent: ConnectHubIntent = ConnectHubIntent.HUB,
    val copy: PairingScreenCopy = pairingScreenCopy(ConnectHubIntent.HUB),
    val pairingReady: Boolean = false,
    /** False when the build has no pairing host ([PairingHost.NotAttached]). */
    val hostAttached: Boolean = true,
    val hasAccount: Boolean = false,
    val networkOffline: Boolean = false,
    val hostInput: String = "",
    val codeInput: String = "",
    val penLinkInput: String = "",
    val lastEditedManualField: ManualField = ManualField.HUB,
    val isSubmitting: Boolean = false,
    val pairingConnectionError: String? = null,
    val completionError: String? = null,
    val hubError: String? = null,
    val diagnosis: PairingDiagnosis? = null,
    val advancedExpanded: Boolean = false,
    val scanComplete: Boolean = true,
    val pastingClipboard: Boolean = false,
    val incomingPenLink: IncomingPenLinkState? = null,
    val confirmedPenMachine: String? = null,
    val penView: PenPairingView? = null,
    val penError: String? = null,
    val penIdentityState: PenIdentityState = PenIdentityState.IDLE,
    val penCodeInput: String = "",
    val lastPairingCode: String? = null,
    val networkPathNotice: String? = null,
    val penMachines: List<PenMachine> = emptyList(),
    val pendingPenNodeIds: List<String> = emptyList(),
    val penMachinesLoading: Boolean = false,
    val penMachinesError: String? = null,
    val penRetryingIdentity: Boolean = false,
    val notificationStatus: NotificationStatus = NotificationStatus.CHECKING,
    val dialog: PairingDialog? = null,
) {
    val selectingHub: Boolean get() = intent == ConnectHubIntent.HUB || intent == ConnectHubIntent.CHANGE_HUB

    val penPairingActive: Boolean
        get() = penView is PenPairingView.Dialling || penView == PenPairingView.Requesting ||
            penView is PenPairingView.Code || penView is PenPairingView.Checking

    private val pairedMachineRemoved: Boolean
        get() = (penView as? PenPairingView.Paired)?.let { paired ->
            penMachines.any { it.nodeId == paired.machineNodeId && it.refusedAtEpochMs != null }
        } ?: false

    /** RN `pendingPenNodeId`. */
    val pendingPenNodeId: String?
        get() = (penView as? PenPairingView.PendingUnresolved)?.nodeId ?: pendingPenNodeIds.firstOrNull()

    /** RN `displayedPenView` (ConnectionsNewRouteScreen.tsx:211-212). */
    val displayedPenView: PenPairingView?
        get() = (if (pairedMachineRemoved) null else penView)
            ?: pendingPenNodeId?.takeIf { penError == null }?.let { PenPairingView.PendingUnresolved(it) }

    val connectDisabled: Boolean get() = isSubmitting || penPairingActive || !pairingReady || hostInput.isBlank()

    /** The account card's buttons (RN `MobileAccountSignInCard disabled`), also off without a pairing host. */
    val accountActionsDisabled: Boolean get() = isSubmitting || penPairingActive || !hostAttached

    val penLinkSubmitDisabled: Boolean get() = isSubmitting || penPairingActive || !pairingReady || penLinkInput.isBlank()

    val errorMessage: String? get() = completionError ?: pairingConnectionError ?: hubError

    val effectiveNetworkNotice: String?
        get() = if (networkOffline) "This phone is offline. Reconnect to Wi-Fi or cellular to finish pairing." else networkPathNotice

    /** RN `headerSubmitsPen`: the header check submits the field edited last. */
    val headerSubmitsPen: Boolean
        get() = (lastEditedManualField == ManualField.PEN && penLinkInput.isNotBlank()) ||
            (hostInput.isBlank() && penLinkInput.isNotBlank())

    val headerActionDisabled: Boolean get() = if (headerSubmitsPen) penLinkSubmitDisabled else connectDisabled

    /** The paired machines list without the ones still pending (ConnectionsNewRouteScreen.tsx:945). */
    val listedPenMachines: List<PenMachine> get() = penMachines.filterNot { it.nodeId in pendingPenNodeIds }

    /** The Pen card's Done: RN hides it while a hub pairing still identifies the machine. */
    val penDoneAvailable: Boolean get() = !(selectingHub && penIdentityState == PenIdentityState.IDENTIFYING)

    /** RN `onResume` exists only for a pending, unresolved attempt. */
    val penResumeAvailable: Boolean
        get() = pendingPenNodeId != null && displayedPenView is PenPairingView.PendingUnresolved
}
