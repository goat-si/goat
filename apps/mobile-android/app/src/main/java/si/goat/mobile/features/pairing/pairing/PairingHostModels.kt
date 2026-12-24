package si.goat.mobile.features.pairing.pairing

/**
 * Models of the RN pairing and connection pages (apps/mobile/src/features/connection). Each type names the RN
 * type it mirrors; the live client fills them from the shared core.
 */

/** RN `ConnectHubIntent` (connectHubIntent.ts:4). */
enum class ConnectHubIntent(val wire: String) {
    HUB("hub"),
    CHANGE_HUB("change-hub"),
    ADD_SERVER("add-server"),
    ADD_ROUTE("add-route"),
}

/** RN `PairingView` (packages/pen-protocol/src/client/pairingFlow.ts:98) with `machineNodeId` (penPairing.ts:21). */
sealed interface PenPairingView {
    data class Dialling(val replacing: Boolean) : PenPairingView
    data object Requesting : PenPairingView
    data class Code(val code: String) : PenPairingView
    data class Checking(val untilEpochMs: Long) : PenPairingView
    data class Paired(val deviceId: String?, val machineNodeId: String? = null) : PenPairingView
    data class Refused(val reason: String) : PenPairingView
    data class NotPaired(val reason: String) : PenPairingView
    data object NotConfirmed : PenPairingView
    data object ConnectOnce : PenPairingView
    data class PendingUnresolved(val nodeId: String) : PenPairingView
    data object Discarded : PenPairingView

    /** Belonged to an attempt the person discarded or replaced; never shown. */
    data object Superseded : PenPairingView

    /** A replacement waits for the new key's first session (pairingFlow.ts §6.2). */
    data object ReplacementPending : PenPairingView
}

/** RN `PenIdentityState` (PairingViewCard.tsx:13). */
enum class PenIdentityState { IDLE, IDENTIFYING, COMPLETED, PENDING, REFUSED }

/** The outcome of `penController.identified()` (ConnectionsNewRouteScreen.tsx:446-452). */
enum class PenIdentityOutcome { COMPLETED, PENDING, REFUSED }

/** RN `NotificationStatus` (lib/useNotificationPermissionStatus.ts:10). */
enum class NotificationStatus { CHECKING, ENABLED, UNDETERMINED, DISABLED, UNSUPPORTED }

/** RN `PenMachine` (connection/penMachines.ts:8), the fields the pairing page reads. */
data class PenMachine(
    val nodeId: String,
    val label: String? = null,
    val environmentId: String? = null,
    /** The relays from the machine's pairing QR; empty when it pairs over Tailscale or the same network only. */
    val relays: List<String> = emptyList(),
    val direct: List<String> = emptyList(),
    val pairedAtEpochMs: Long = 0L,
    /** Set when the host refused this phone on an identity read: no longer listed. */
    val refusedAtEpochMs: Long? = null,
)

/** Paired Pen machines plus the node ids whose pairing has not resolved (usePairedPenMachines). */
data class PenMachinesSnapshot(
    val machines: List<PenMachine>,
    val pendingNodeIds: List<String> = emptyList(),
)

/** What a Pen pairing run starts from: a scanned or pasted payload, or a saved attempt to resume. */
sealed interface PenPairingRequest {
    data class Payload(val payload: String) : PenPairingRequest
    data class Resume(val nodeId: String) : PenPairingRequest
}

/** How a Pen pairing run ended (`pair` / `resume` resolving, or throwing). */
sealed interface PenPairingOutcome {
    /** The final view, or null when the run ended with nothing to show (ConnectionsNewRouteScreen.tsx:424-430). */
    data class Finished(val view: PenPairingView?) : PenPairingOutcome

    /** The run threw; [message] is already the RN `formatPenPairingError` copy. */
    data class Failed(val message: String, val diagnosis: PairingDiagnosis? = null) : PenPairingOutcome
}

/** RN `PairingDiagnosticStepId` (@goat2/client-runtime/connection). */
enum class PairingDiagnosticStepId { NETWORK, HUB, TOKEN }

enum class PairingDiagnosticStepState { PASSED, FAILED, UNCHECKED }

data class PairingDiagnosticStep(val id: PairingDiagnosticStepId, val state: PairingDiagnosticStepState)

/** RN `PairingDiagnosis` (`diagnosePairingFailure`). */
data class PairingDiagnosis(
    val steps: List<PairingDiagnosticStep>,
    val failedStep: PairingDiagnosticStepId?,
    val offline: Boolean,
    val tailnet: Boolean,
)

/** The result of RN `onConnectPress` for an address-and-code (GOAT 1 hub) pairing URL. */
sealed interface HubConnectResult {
    data class Connected(val environmentId: String) : HubConnectResult

    /** RN `handleConnectFailure`: the message under the scan card and the diagnosis steps. */
    data class Failed(val message: String, val diagnosis: PairingDiagnosis?) : HubConnectResult

    /** RN shows the "Client not supported" dialog with [message] (ConnectionsNewRouteScreen.tsx:697-704). */
    data class Unsupported(val message: String) : HubConnectResult
}

/** RN `RemoteClientConnectionState`, the phase behind the status pill and dot (connectionTone.ts). */
enum class ConnectionPhase { AVAILABLE, OFFLINE, CONNECTING, RECONNECTING, CONNECTED, UNSUPPORTED, ERROR }

/** RN `PullRequestRoutingPermission` (PullRequestRoutingSettings.tsx:31-50). */
enum class PullRequestRouting(val wire: String) { OFF("off"), READ("read"), READ_WRITE("read-write") }

/** RN `EnvironmentMachineKind` and its spoken label (components/EnvironmentMachineSymbol.tsx). */
enum class EnvironmentMachineKind(val label: String) {
    SERVER("Server"),
    CLOUD("Cloud VM"),
    LINUX("Linux/WSL"),
    DESKTOP("Desktop"),
    LAPTOP("Laptop"),
    MAC_MINI("Mini PC"),
    MAC_STUDIO("Workstation"),
}

/** RN `ConnectionHopResult` (packages/goat2-client/runtime/connection/diagnosis.ts). */
enum class ConnectionHopResult { OK, FAILED, UNCHECKED }

data class ConnectionDiagnosisHop(val label: String, val result: ConnectionHopResult)

/** RN `ConnectionDiagnosis` (`presentConnectionDiagnosis`), shown on a failing environment row. */
data class ConnectionDiagnosis(
    val headline: String,
    val hops: List<ConnectionDiagnosisHop>,
    val steps: List<String>,
    val facts: List<kotlin.Pair<String, String>>,
    val moreInfoUrl: String?,
    /** RN `connectionDiagnosisText(hostLabel, diagnosis)` for "Copy diagnostics". */
    val copyText: String,
)

/** RN `ConnectedEnvironmentSummary`, the fields the connection pages read. */
data class SavedEnvironment(
    val environmentId: String,
    val label: String,
    val displayUrl: String,
    val isEnabled: Boolean = true,
    val isRelayManaged: Boolean = false,
    /**
     * The row's status line: RN `connectionStatusLabel` with the offline snapshot age appended
     * (`"<status> · <age>"`), or the GOAT Connect "coming soon" line; computed by the live client.
     */
    val statusText: String,
    val phase: ConnectionPhase = ConnectionPhase.AVAILABLE,
    /** RN `environment.connectionError !== null`: the status line is a failure. */
    val connectionFailed: Boolean = false,
    val connectionErrorTraceId: String? = null,
    /** RN `hostFreezeNotice`: "<title>. <description>" after an event-loop stall, else null. */
    val freezeNotice: String? = null,
    /** RN `canRetry` (`hasSavedBearerRoute`): an unsupported row may still be switched on. */
    val canRetry: Boolean = false,
    val machineKind: EnvironmentMachineKind = EnvironmentMachineKind.SERVER,
    /** RN `useConnectionDiagnosis`: null while connected, off or not failed. */
    val diagnosis: ConnectionDiagnosis? = null,
    /** RN `connectionState.attempt` for "Retrying · attempt N". */
    val retryAttempt: Int = 0,
    /** RN `pullRequestRoutingConnectionKey(entry) !== null`. */
    val pullRequestRoutingConfigurable: Boolean = true,
    val pullRequestRouting: PullRequestRouting = PullRequestRouting.OFF,
)

/** What the pairing page reads from the environment catalog and the saved hub (useRemoteConnections, useStoredHubEnvironment). */
data class PairingConnectionsSnapshot(
    /** False for the not-attached host: the build has no pairing, so every pairing control stays disabled. */
    val attached: Boolean = true,
    /** RN `pairingReady`: the saved hub and the catalog are loaded. */
    val loaded: Boolean,
    /** The local (saved) environments, RN `splitEnvironmentSections(...).localEnvironments`. */
    val environments: List<SavedEnvironment> = emptyList(),
    val storedHubId: String? = null,
    /** RN `savedHub.error`. */
    val hubError: String? = null,
    val networkOffline: Boolean = false,
    /** RN `hasAccount`: GOAT Connect is on and a relay session is saved. */
    val hasAccount: Boolean = false,
)

/** RN `MobileCloudSessionSnapshot.status` (features/cloud/mobileCloudSession.ts:70). */
enum class AccountSessionStatus { SIGNED_OUT, SIGNING_IN, AWAITING_APPROVAL, SIGNED_IN }

/** RN `roomState`. */
enum class AccountRoomState { DISCONNECTED, CONNECTING, CONNECTED, PAUSED, ERROR }

/** RN `MobileCloudMachineEntry`. */
data class AccountMachine(
    val nodeId: String,
    val name: String,
    val online: Boolean,
    val revoked: Boolean = false,
)

/** RN `MobileCloudPendingApproval`. */
data class AccountPendingApproval(val requestId: String, val nodeId: String, val machineName: String, val code: String)

/** The browser sign-in attempt (MobileAccountSignInCard.tsx `browserFlowRef` / `pausedFlow`). */
enum class AccountBrowserFlow { NONE, OPEN, PAUSED }

/** RN `MobileCloudSessionSnapshot` plus the card's browser flow and busy machine. */
data class AccountSessionSnapshot(
    val status: AccountSessionStatus = AccountSessionStatus.SIGNED_OUT,
    /** RN `snap.account?.accountId`: set while an account is known (signed in or awaiting approval). */
    val accountId: String? = null,
    val email: String? = null,
    val machines: List<AccountMachine> = emptyList(),
    val roomState: AccountRoomState = AccountRoomState.DISCONNECTED,
    val pendingApproval: AccountPendingApproval? = null,
    val browserFlow: AccountBrowserFlow = AccountBrowserFlow.NONE,
    val busyMachineId: String? = null,
    val error: String? = null,
)
