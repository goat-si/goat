package si.goat.mobile.features.pairing.pairing

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Host calls of the RN pairing and connection pages. Every call has a default that fails as not attached, so a
 * build without the live client (lane M3-INT) shows the honest failure instead of demo data. Each call names
 * the RN call site it stands for.
 */
interface PairingHost {
    /** RN `useRemoteConnections` + `useStoredHubEnvironment` + `networkStatusValueAtom` (ConnectionsNewRouteScreen.tsx:84-110). */
    val connections: StateFlow<PairingConnectionsSnapshot> get() = NOT_LOADED

    /** RN `mobileCloudSession` snapshot (MobileAccountSignInCard.tsx:153). */
    val accountSession: StateFlow<AccountSessionSnapshot> get() = SIGNED_OUT

    // A scanned or pasted hub link

    /** RN `onConnectPress(pairingUrl, routeFor, preferRoute)` (ConnectionsNewRouteScreen.tsx:712-716). */
    suspend fun connectHub(pairingUrl: String, routeFor: String?, preferRoute: Boolean): HubConnectResult =
        HubConnectResult.Failed(NOT_ATTACHED, diagnosis = null)

    /** RN `savedHub.rememberHubEnvironment` (penHubPairing.ts:58). */
    suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String): CoreActionResult = unavailable()

    /** RN `hubDependentsNotice` (confirmHubRemoval.ts:12-18): null when removing the hub takes nothing else along. */
    suspend fun hubDependentsNotice(environmentId: String, hubLabel: String): String? = null

    /** RN `controller.removeEnvironment` (finishHubPairing, connectHubIntent.ts:71). */
    suspend fun removeEnvironment(environmentId: String): CoreActionResult = unavailable()

    // Pen pairing (createMobilePenPairing, connection/penPairing.ts)

    /**
     * Runs one Pen pairing: `pair(payload)` or `resume(nodeId)`, reporting every view through [onView] while it
     * runs (ConnectionsNewRouteScreen.tsx:405-423). Cancelling the calling coroutine does not cancel the
     * pairing; [cancelPenPairing] does, as RN's `cancelActivePairing`.
     */
    suspend fun runPenPairing(request: PenPairingRequest, onView: (PenPairingView) -> Unit): PenPairingOutcome =
        PenPairingOutcome.Failed(NOT_ATTACHED)

    /**
     * The same for a code whose origin matters. [scanned] is true only for a code that the camera read. [confirmNewKeys] is asked with
     * the computer's name before a confirmed computer gets other keys.
     */
    suspend fun runPenPairing(
        request: PenPairingRequest, scanned: Boolean, confirmNewKeys: suspend (machine: String) -> Boolean, onView: (PenPairingView) -> Unit,
    ): PenPairingOutcome = runPenPairing(request, onView)

    /** RN `penController.identified()` after a paired view (ConnectionsNewRouteScreen.tsx:446-452). */
    suspend fun awaitPenIdentity(): PenIdentityOutcome = PenIdentityOutcome.PENDING

    /** RN `cancelActivePairing({ discardPending })`. */
    suspend fun cancelPenPairing(discardPending: Boolean) = Unit

    /** RN `controller.discardPending(nodeId)` (ConnectionsNewRouteScreen.tsx:514-518). */
    suspend fun discardPendingPen(nodeId: String?) = Unit

    /** RN `verifyPenRoute` (penHubPairing.ts:15-45): null when the QR is for the machine [routeFor] names, else the error copy. */
    suspend fun verifyPenRoute(routeFor: String, payload: String?, resumeNodeId: String?): String? = NOT_ATTACHED

    /** RN `IncomingPenLinkCard` inspection: the invite's first direct address or node id, null when it does not decode. */
    suspend fun inspectPenInvite(payload: String): String? = null

    /** RN `usePairedPenMachines` list (usePairingLifecycleGuards.ts). */
    suspend fun listPenMachines(): CoreValueResult<PenMachinesSnapshot> = CoreValueResult.Failure(NOT_ATTACHED, isUnavailable = true)

    /** RN `handleRetryPenIdentity` → `recoverMachineIdentities`. */
    suspend fun recoverPenIdentities(): CoreActionResult = unavailable()

    // Saved environments (ConnectionsRouteScreen, ConnectionEnvironmentRow, PullRequestRoutingSettings)

    suspend fun reconnectEnvironment(environmentId: String): CoreActionResult = unavailable()

    suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean): CoreActionResult = unavailable()

    suspend fun updateEnvironment(environmentId: String, label: String, url: String): CoreActionResult = unavailable()

    suspend fun setPullRequestRouting(environmentId: String, routing: PullRequestRouting): CoreActionResult = unavailable()

    // GOAT account (MobileAccountSignInCard)

    /** "Continue with Google": the client opens the system browser and finishes the sign-in itself. */
    suspend fun beginAccountSignIn(): CoreActionResult = unavailable()

    /** "Continue signing in" for an attempt the browser left (MobileAccountSignInCard.tsx:427-430). */
    suspend fun continueAccountSignIn(): CoreActionResult = unavailable()

    /** "Cancel" of a browser attempt or of a pending approval. */
    suspend fun cancelAccountSignIn(): CoreActionResult = unavailable()

    /** "Connect" on an account machine. */
    suspend fun connectAccountMachine(nodeId: String): CoreActionResult = unavailable()

    suspend fun signOutAccount(): CoreActionResult = unavailable()

    companion object {
        const val NOT_ATTACHED = "Pairing is not attached to this build."

        /** The not-attached host: every call fails, the catalog never loads. */
        val NotAttached: PairingHost = object : PairingHost {}

        private val NOT_LOADED: StateFlow<PairingConnectionsSnapshot> =
            MutableStateFlow(PairingConnectionsSnapshot(attached = false, loaded = false)).asStateFlow()
        private val SIGNED_OUT: StateFlow<AccountSessionSnapshot> =
            MutableStateFlow(AccountSessionSnapshot()).asStateFlow()

        private fun unavailable(): CoreActionResult = CoreActionResult.Unavailable(NOT_ATTACHED)
    }
}
